//! A tiny order-preserving XML tree on top of quick-xml.
//!
//! The reader turns a file into [`Elem`]s, the writer edits or builds them and serialises
//! with a stable attribute order. Keeping unknown attributes and elements as plain data is
//! what makes upsert lossless and lets unknown content round-trip through `extras`.

use quick_xml::events::attributes::Attribute;
use quick_xml::events::{BytesDecl, BytesEnd, BytesRef, BytesStart, BytesText, Event};
use quick_xml::name::QName;
use quick_xml::{Reader, Writer, XmlVersion};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// An XML element.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct Elem {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XNode>,
}

/// A child of an [`Elem`]. Whitespace-only text is dropped on parse.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum XNode {
    Elem(Elem),
    Text(String),
    Comment(String),
}

impl Elem {
    pub fn new(name: &str) -> Elem {
        Elem {
            name: name.to_string(),
            ..Elem::default()
        }
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Sets an attribute, keeping its position if it exists, appending otherwise.
    pub fn set_attr(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value,
            None => self.attrs.push((key.to_string(), value)),
        }
    }

    pub fn with_attr(mut self, key: &str, value: impl Into<String>) -> Elem {
        self.attrs.push((key.to_string(), value.into()));
        self
    }

    pub fn elems(&self) -> impl Iterator<Item = &Elem> {
        self.children.iter().filter_map(|c| match c {
            XNode::Elem(e) => Some(e),
            _ => None,
        })
    }

    pub fn first(&self, name: &str) -> Option<&Elem> {
        self.elems().find(|e| e.name == name)
    }

    pub fn first_mut(&mut self, name: &str) -> Option<&mut Elem> {
        self.children.iter_mut().find_map(|c| match c {
            XNode::Elem(e) if e.name == name => Some(e),
            _ => None,
        })
    }

    pub fn push(&mut self, e: Elem) {
        self.children.push(XNode::Elem(e));
    }

    /// Removes every child element called `name`.
    pub fn remove_all(&mut self, name: &str) {
        self.children
            .retain(|c| !matches!(c, XNode::Elem(e) if e.name == name));
    }
}

/// Deepest element nesting accepted.
const MAX_DEPTH: usize = 256;

/// Parses a document and returns its root element. `Err` carries a message with the byte
/// offset of the problem.
pub(crate) fn parse(text: &str) -> Result<Elem, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut stack: Vec<Elem> = Vec::new();
    let mut root: Option<Elem> = None;
    loop {
        let ev = reader
            .read_event()
            .map_err(|e| format!("{e} (at byte {})", reader.error_position()))?;
        match ev {
            Event::Start(s) => {
                // Real exports are a few levels deep; absurd nesting would overflow the stack
                // when the tree is dropped or walked.
                if stack.len() >= MAX_DEPTH {
                    return Err("elements nested too deeply".into());
                }
                stack.push(elem_from_start(&s)?);
            }
            Event::Empty(s) => {
                let e = elem_from_start(&s)?;
                close(e, &mut stack, &mut root)?;
            }
            Event::End(_) => {
                let e = stack.pop().ok_or("unbalanced end tag")?;
                close(e, &mut stack, &mut root)?;
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    push_text(top, &t.into_inner());
                }
            }
            Event::CData(c) => {
                if let Some(top) = stack.last_mut() {
                    push_text(top, &c.into_inner());
                }
            }
            Event::GeneralRef(r) => {
                if let Some(top) = stack.last_mut() {
                    push_text(top, &resolve_ref(&r)?);
                }
            }
            Event::Comment(c) => {
                if let Some(top) = stack.last_mut() {
                    top.children
                        .push(XNode::Comment(c.into_inner().into_owned()));
                }
            }
            Event::Eof => break,
            Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {}
        }
    }
    if !stack.is_empty() {
        return Err("unexpected end of file inside an element".to_string());
    }
    root.ok_or_else(|| "no root element".to_string())
}

fn close(e: Elem, stack: &mut [Elem], root: &mut Option<Elem>) -> Result<(), String> {
    match stack.last_mut() {
        Some(parent) => parent.push(e),
        None => {
            if root.is_some() {
                return Err("more than one root element".to_string());
            }
            *root = Some(e);
        }
    }
    Ok(())
}

/// Appends text, merging with a preceding text node (entity references split text events).
fn push_text(e: &mut Elem, s: &str) {
    if let Some(XNode::Text(t)) = e.children.last_mut() {
        t.push_str(s);
    } else if !s.trim().is_empty() {
        e.children.push(XNode::Text(s.to_string()));
    }
}

fn resolve_ref(r: &BytesRef<'_>) -> Result<String, String> {
    if let Some(c) = r.resolve_char_ref().map_err(|e| e.to_string())? {
        return Ok(c.to_string());
    }
    match &**r {
        "lt" => Ok("<".into()),
        "gt" => Ok(">".into()),
        "amp" => Ok("&".into()),
        "apos" => Ok("'".into()),
        "quot" => Ok("\"".into()),
        other => Err(format!("unknown entity &{other};")),
    }
}

fn elem_from_start(s: &BytesStart<'_>) -> Result<Elem, String> {
    let mut e = Elem::new(s.name().0);
    for a in s.attributes() {
        let a = a.map_err(|err| err.to_string())?;
        let key = a.key.0.to_string();
        let value = a
            .normalized_value(XmlVersion::Explicit1_0)
            .map_err(|err| err.to_string())?;
        e.attrs.push((key, value.into_owned()));
    }
    Ok(e)
}

/// Serialises `root` with an XML declaration and two-space indentation.
pub(crate) fn serialize(root: &Elem) -> Result<Vec<u8>, std::io::Error> {
    let mut w = Writer::new_with_indent(Vec::new(), b' ', 2);
    w.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
    write_elem(&mut w, root)?;
    let mut out = w.into_inner();
    out.push(b'\n');
    Ok(out)
}

fn write_elem(w: &mut Writer<Vec<u8>>, e: &Elem) -> std::io::Result<()> {
    let mut start = BytesStart::new(e.name.as_str());
    let escaped: Vec<String> = e.attrs.iter().map(|(_, v)| escape_attr(v)).collect();
    for ((k, _), v) in e.attrs.iter().zip(&escaped) {
        start.push_attribute(Attribute {
            key: QName(k.as_str()),
            value: Cow::Borrowed(v.as_str()),
        });
    }
    if e.children.is_empty() {
        return w.write_event(Event::Empty(start));
    }
    w.write_event(Event::Start(start))?;
    for c in &e.children {
        match c {
            XNode::Elem(child) => write_elem(w, child)?,
            XNode::Text(t) => w.write_event(Event::Text(BytesText::new(&clean(t))))?,
            XNode::Comment(t) => {
                w.write_event(Event::Comment(BytesText::from_escaped(t.as_str())))?
            }
        }
    }
    w.write_event(Event::End(BytesEnd::new(e.name.as_str())))
}

/// Drops characters XML 1.0 cannot represent at all.
fn clean(s: &str) -> Cow<'_, str> {
    if s.chars().all(is_xml_char) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.chars().filter(|c| is_xml_char(*c)).collect())
    }
}

fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// Escapes an attribute value; whitespace controls become character references so that a
/// conforming parser (which normalises them to spaces otherwise) reads them back.
fn escape_attr(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars().filter(|c| is_xml_char(*c)) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_serialize_round_trip() {
        let src = "<?xml version=\"1.0\"?><a x=\"1 &amp; 2\"><!-- c --><b y=\"&#10;q\"/><c>t &lt; u</c></a>";
        let a = parse(src).unwrap();
        assert_eq!(a.attr("x"), Some("1 & 2"));
        assert_eq!(a.first("b").unwrap().attr("y"), Some("\nq"));
        let bytes = serialize(&a).unwrap();
        let again = parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
        assert_eq!(a, again);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(text.contains("&#10;q"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("<a><b></a>").is_err());
        assert!(parse("").is_err());
        assert!(parse("<a/><b/>").is_err());
    }
}

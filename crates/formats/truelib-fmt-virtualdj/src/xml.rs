//! A tiny order-preserving XML DOM, enough to edit `database.xml` and `.vdjfolder` files in
//! place without losing unknown elements or attributes.
//!
//! Whitespace-only text between elements is dropped on parse and regenerated (one-space
//! indent, like VirtualDJ) on output. Text inside leaf elements is kept verbatim.

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde::{Deserialize, Serialize};

/// A node inside an [`Element`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum XNode {
    /// A child element.
    Element(Element),
    /// Character data (unescaped).
    Text(String),
    /// A comment (without the `<!--`/`-->` delimiters).
    Comment(String),
}

/// An XML element with ordered attributes and children.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Element {
    /// Tag name.
    pub name: String,
    /// Attributes in document order (values unescaped).
    pub attrs: Vec<(String, String)>,
    /// Children in document order.
    pub children: Vec<XNode>,
}

/// A parsed document: comments before the root, plus the root element.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// Comments before the root element.
    pub prolog: Vec<String>,
    /// The root element.
    pub root: Element,
}

impl Element {
    /// An empty element.
    pub fn new(name: impl Into<String>) -> Element {
        Element {
            name: name.into(),
            ..Element::default()
        }
    }

    /// Value of attribute `key`.
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Sets (or appends) attribute `key`.
    pub fn set_attr(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value,
            None => self.attrs.push((key.to_string(), value)),
        }
    }

    /// Builder form of [`Element::set_attr`].
    pub fn with_attr(mut self, key: &str, value: impl Into<String>) -> Element {
        self.set_attr(key, value);
        self
    }

    /// Child elements in order.
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|c| match c {
            XNode::Element(e) => Some(e),
            _ => None,
        })
    }

    /// First child element called `name`.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|e| e.name == name)
    }

    /// All direct text, concatenated.
    pub fn text(&self) -> String {
        self.children
            .iter()
            .filter_map(|c| match c {
                XNode::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Replaces all children with one text node (none when `text` is empty).
    pub fn set_text(&mut self, text: &str) {
        self.children.clear();
        if !text.is_empty() {
            self.children.push(XNode::Text(text.to_string()));
        }
    }

    fn has_element_child(&self) -> bool {
        self.children.iter().any(|c| matches!(c, XNode::Element(_)))
    }
}

/// Decodes the bytes of an XML file: strips a UTF-8 BOM; falls back to Latin-1 for invalid
/// UTF-8 (very old VirtualDJ versions).
pub fn decode_bytes(bytes: &[u8]) -> String {
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| char::from(c)).collect(),
    }
}

fn start_to_element(e: &BytesStart<'_>) -> Element {
    let mut el = Element::new(e.name().as_ref().to_string());
    for a in e.attributes().with_checks(false).flatten() {
        let key = a.key.as_ref().to_string();
        let value = match a.normalized_value(XmlVersion::Implicit1_0) {
            Ok(v) => v.into_owned(),
            Err(_) => a.value.to_string(),
        };
        el.set_attr(&key, value);
    }
    el
}

fn push_text(stack: &mut [Element], text: &str) {
    if let Some(top) = stack.last_mut() {
        if let Some(XNode::Text(t)) = top.children.last_mut() {
            t.push_str(text);
        } else {
            top.children.push(XNode::Text(text.to_string()));
        }
    }
}

fn finish(mut el: Element) -> Element {
    if el.has_element_child() {
        el.children
            .retain(|c| !matches!(c, XNode::Text(t) if t.trim().is_empty()));
    }
    el
}

/// Deepest element nesting accepted.
const MAX_DEPTH: usize = 256;

/// Parses a document. Returns the document plus warnings; a truncated or corrupt file yields
/// everything read up to the problem (open elements are closed) and a warning. `Err` only if
/// there is no root element at all.
pub fn parse(text: &str) -> Result<(Document, Vec<String>), String> {
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Element> = Vec::new();
    let mut prolog = Vec::new();
    let mut root: Option<Element> = None;
    let mut warnings = Vec::new();
    loop {
        let ev = match reader.read_event() {
            Ok(ev) => ev,
            Err(e) => {
                warnings.push(format!(
                    "XML error at byte {}: {e}; the rest of the file was ignored",
                    reader.error_position()
                ));
                break;
            }
        };
        match ev {
            Event::Start(e) => {
                // Absurd nesting would overflow the stack when the tree is dropped or walked.
                if stack.len() >= MAX_DEPTH {
                    warnings.push(format!(
                        "XML nested deeper than {MAX_DEPTH} levels; the rest of the file was ignored"
                    ));
                    break;
                }
                stack.push(start_to_element(&e));
            }
            Event::Empty(e) => {
                let el = start_to_element(&e);
                match stack.last_mut() {
                    Some(top) => top.children.push(XNode::Element(el)),
                    None if root.is_none() => root = Some(el),
                    None => {}
                }
            }
            Event::End(_) => {
                if let Some(el) = stack.pop() {
                    let el = finish(el);
                    match stack.last_mut() {
                        Some(top) => top.children.push(XNode::Element(el)),
                        None if root.is_none() => root = Some(el),
                        None => {}
                    }
                }
            }
            Event::Text(t) => {
                push_text(&mut stack, &t.xml_content(XmlVersion::Implicit1_0));
            }
            Event::CData(c) => {
                push_text(&mut stack, &c.xml_content(XmlVersion::Implicit1_0));
            }
            Event::GeneralRef(r) => {
                let s = match r.resolve_char_ref() {
                    Ok(Some(c)) => c.to_string(),
                    _ => {
                        let name: String = (*r).to_string();
                        match name.as_str() {
                            "amp" => "&".into(),
                            "lt" => "<".into(),
                            "gt" => ">".into(),
                            "quot" => "\"".into(),
                            "apos" => "'".into(),
                            other => format!("&{other};"),
                        }
                    }
                };
                push_text(&mut stack, &s);
            }
            Event::Comment(c) => {
                let s: String = (*c).to_string();
                match stack.last_mut() {
                    Some(top) => top.children.push(XNode::Comment(s)),
                    None if root.is_none() => prolog.push(s),
                    None => {}
                }
            }
            Event::Eof => break,
            Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {}
        }
    }
    if !stack.is_empty() {
        warnings.push("file is truncated (unclosed elements); closed automatically".to_string());
        while let Some(el) = stack.pop() {
            let el = finish(el);
            match stack.last_mut() {
                Some(top) => top.children.push(XNode::Element(el)),
                None => root = Some(el),
            }
        }
    }
    match root {
        Some(root) => Ok((Document { prolog, root }, warnings)),
        None => Err("no root element found".to_string()),
    }
}

/// Drops characters XML 1.0 cannot represent.
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
        })
        .collect()
}

fn escape_attr(out: &mut String, s: &str) {
    for c in clean(s).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
}

fn escape_text(out: &mut String, s: &str) {
    for c in clean(s).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}

fn write_element(out: &mut String, el: &Element, depth: usize) {
    let indent = " ".repeat(depth);
    out.push_str(&indent);
    out.push('<');
    out.push_str(&el.name);
    for (k, v) in &el.attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        escape_attr(out, v);
        out.push('"');
    }
    if el.children.is_empty() {
        out.push_str(" />\n");
        return;
    }
    let only_text = el.children.iter().all(|c| matches!(c, XNode::Text(_)));
    if only_text {
        out.push('>');
        escape_text(out, &el.text());
        out.push_str("</");
        out.push_str(&el.name);
        out.push_str(">\n");
        return;
    }
    out.push_str(">\n");
    for c in &el.children {
        match c {
            XNode::Element(e) => write_element(out, e, depth + 1),
            XNode::Text(t) => {
                out.push_str(&indent);
                out.push(' ');
                escape_text(out, t);
                out.push('\n');
            }
            XNode::Comment(t) => {
                out.push_str(&indent);
                out.push_str(" <!--");
                out.push_str(&t.replace("--", "- -"));
                out.push_str("-->\n");
            }
        }
    }
    out.push_str(&indent);
    out.push_str("</");
    out.push_str(&el.name);
    out.push_str(">\n");
}

/// Serializes a document (UTF-8, `\n` line ends, one-space indent).
pub fn to_string(doc: &Document) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    for c in &doc.prolog {
        out.push_str("<!--");
        out.push_str(&c.replace("--", "- -"));
        out.push_str("-->\n");
    }
    write_element(&mut out, &doc.root, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_entities_and_unknown_content() {
        let src = "<?xml version=\"1.0\"?>\n<!-- c -->\n<R a=\"1&amp;2\">\n <X k=\"&lt;&quot;\" />\n <T>a &amp; b\n</T>\n <E/>\n</R>";
        let (doc, w) = parse(src).unwrap();
        assert!(w.is_empty());
        assert_eq!(doc.prolog, vec![" c ".to_string()]);
        assert_eq!(doc.root.attr("a"), Some("1&2"));
        assert_eq!(doc.root.child("T").unwrap().text(), "a & b\n");
        let out = to_string(&doc);
        let (again, _) = parse(&out).unwrap();
        assert_eq!(again, doc);
        assert_eq!(to_string(&again), out);
    }

    #[test]
    fn truncated_file_is_recovered_with_a_warning() {
        let (doc, w) = parse("<R><A x=\"1\" /><B>").unwrap();
        assert_eq!(doc.root.elements().count(), 2);
        assert!(!w.is_empty());
        assert!(parse("not xml").is_err());
    }

    #[test]
    fn control_characters_are_dropped_and_newlines_kept_in_attrs() {
        let mut e = Element::new("R");
        e.set_attr("a", "x\u{1}y\nz");
        let doc = Document {
            prolog: vec![],
            root: e,
        };
        let (back, _) = parse(&to_string(&doc)).unwrap();
        assert_eq!(back.root.attr("a"), Some("xy\nz"));
    }
}

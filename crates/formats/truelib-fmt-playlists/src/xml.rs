//! A tiny XML DOM on top of quick-xml, plus escaping for the writers. Used by XSPF and the
//! iTunes plist reader. Namespaces are ignored (local names only); attributes are not kept.

use quick_xml::events::Event;
use quick_xml::Reader;

/// Maximum element nesting accepted (guards the recursive consumers).
const MAX_DEPTH: usize = 64;

/// An element: local name and children.
#[derive(Debug, Clone, Default)]
pub(crate) struct Element {
    pub name: String,
    pub children: Vec<Child>,
}

#[derive(Debug, Clone)]
pub(crate) enum Child {
    Element(Element),
    Text(String),
}

impl Element {
    /// Concatenated direct text of the element, not trimmed.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for c in &self.children {
            if let Child::Text(t) = c {
                s.push_str(t);
            }
        }
        s
    }

    /// Child elements.
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|c| match c {
            Child::Element(e) => Some(e),
            Child::Text(_) => None,
        })
    }
}

/// Parses a document and returns its root element.
pub(crate) fn parse(bytes: &[u8]) -> Result<Element, String> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    loop {
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| format!("{e} (at byte {})", reader.buffer_position()))?;
        match ev {
            Event::Start(e) => {
                if stack.len() >= MAX_DEPTH {
                    return Err("XML nested too deeply".into());
                }
                stack.push(Element {
                    name: local_name(e.local_name().as_ref()),
                    children: Vec::new(),
                });
            }
            Event::Empty(e) => {
                let el = Element {
                    name: local_name(e.local_name().as_ref()),
                    children: Vec::new(),
                };
                close(&mut stack, &mut root, el);
            }
            Event::End(_) => {
                let el = stack.pop().ok_or("unbalanced end tag")?;
                close(&mut stack, &mut root, el);
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    push_text(top, &t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(top) = stack.last_mut() {
                    push_text(top, &t.into_inner());
                }
            }
            Event::GeneralRef(r) => {
                let text = match r.resolve_char_ref().map_err(|e| e.to_string())? {
                    Some(c) => c.to_string(),
                    None => match &*r {
                        "lt" => "<".into(),
                        "gt" => ">".into(),
                        "amp" => "&".into(),
                        "quot" => "\"".into(),
                        "apos" => "'".into(),
                        other => format!("&{other};"),
                    },
                };
                if let Some(top) = stack.last_mut() {
                    push_text(top, &text);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if !stack.is_empty() {
        return Err("unexpected end of file (unclosed element)".into());
    }
    root.ok_or_else(|| "no root element".to_string())
}

fn local_name(raw: &str) -> String {
    raw.to_string()
}

fn push_text(el: &mut Element, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Child::Text(last)) = el.children.last_mut() {
        last.push_str(text);
    } else {
        el.children.push(Child::Text(text.to_string()));
    }
}

fn close(stack: &mut [Element], root: &mut Option<Element>, el: Element) {
    match stack.last_mut() {
        Some(parent) => parent.children.push(Child::Element(el)),
        None => {
            if root.is_none() {
                *root = Some(el);
            }
        }
    }
}

/// Escapes text for element content: `& < >`, and drops characters XML 1.0 cannot carry.
pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if is_xml_char(c) => out.push(c),
            _ => {}
        }
    }
    out
}

fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r')
        || ('\u{20}'..='\u{D7FF}').contains(&c)
        || ('\u{E000}'..='\u{FFFD}').contains(&c)
        || ('\u{10000}'..='\u{10FFFF}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_entities_cdata_and_namespaces() {
        let root = parse(
            "\u{FEFF}<?xml version=\"1.0\"?><!DOCTYPE x><a:r xmlns:a=\"u\"><t> x &amp; &#38; &lt;y&gt; </t>\
             <c><![CDATA[<raw>]]></c><e/></a:r>"
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(root.name, "r");
        let kids: Vec<_> = root.elements().collect();
        assert_eq!(kids[0].text(), " x & & <y> ");
        assert_eq!(kids[1].text(), "<raw>");
        assert_eq!(kids[2].name, "e");
    }

    #[test]
    fn rejects_broken_documents() {
        assert!(parse(b"<a><b></a>").is_err());
        assert!(parse(b"<a>").is_err());
        assert!(parse(b"").is_err());
    }

    #[test]
    fn escape_drops_invalid_chars() {
        assert_eq!(escape("a&b<c>\u{1}d"), "a&amp;b&lt;c&gt;d");
    }
}

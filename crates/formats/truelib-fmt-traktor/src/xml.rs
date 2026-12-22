//! A tiny order-preserving XML tree, just enough for NML.
//!
//! NML is plain UTF-8 XML without namespaces or DTDs. A tree that keeps attribute and child
//! order lets the writer modify a collection in place and leave every attribute and element it
//! does not understand exactly as Traktor wrote it. Whitespace-only text between elements is
//! dropped (the writer re-indents); other text and comments are kept.
//!
//! The parser is tolerant: a truncated file is closed implicitly and flagged
//! ([`Document::truncated`]), an end tag that matches no open element is ignored.

/// A node inside an element.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum XNode {
    /// A child element.
    Element(Element),
    /// Non-blank text.
    Text(String),
    /// A comment (without the delimiters).
    Comment(String),
}

/// An XML element.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XNode>,
}

impl Element {
    pub fn new(name: &str) -> Element {
        Element {
            name: name.to_string(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn with_attr(mut self, key: &str, value: impl Into<String>) -> Element {
        self.set_attr(key, value);
        self
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Replaces the value in place (keeping the attribute's position) or appends it.
    pub fn set_attr(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value,
            None => self.attrs.push((key.to_string(), value)),
        }
    }

    /// Child elements in order.
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|c| match c {
            XNode::Element(e) => Some(e),
            _ => None,
        })
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|e| e.name == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Element> {
        self.children.iter_mut().find_map(|c| match c {
            XNode::Element(e) if e.name == name => Some(e),
            _ => None,
        })
    }

    pub fn push(&mut self, e: Element) {
        self.children.push(XNode::Element(e));
    }

    /// Removes every child element called `name` for which `pred` holds.
    pub fn remove_elements(&mut self, name: &str, mut pred: impl FnMut(&Element) -> bool) {
        self.children.retain(|c| match c {
            XNode::Element(e) => !(e.name == name && pred(e)),
            _ => true,
        });
    }
}

/// A parsed document.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Document {
    /// Comments before the root element.
    pub prolog_comments: Vec<String>,
    pub root: Element,
    /// The input ended inside an element.
    pub truncated: bool,
}

const MAX_DEPTH: usize = 256;

struct P<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> P<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }

    fn starts(&self, pat: &str) -> bool {
        self.rest().starts_with(pat)
    }

    fn skip_ws(&mut self) {
        let r = self.rest();
        self.i += r.len() - r.trim_start().len();
    }

    /// Advances past `pat`; the position is left at the end of input when `pat` is missing.
    fn skip_past(&mut self, pat: &str) -> Option<&'a str> {
        let r = self.rest();
        match r.find(pat) {
            Some(p) => {
                self.i += p + pat.len();
                Some(&r[..p])
            }
            None => {
                self.i = self.s.len();
                None
            }
        }
    }

    fn name(&mut self) -> String {
        let r = self.rest();
        let end = r
            .find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/' | '<' | '"' | '\''))
            .unwrap_or(r.len());
        self.i += end;
        r[..end].to_string()
    }
}

/// Parses a whole document.
pub(crate) fn parse(text: &str) -> Result<Document, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut p = P { s: text, i: 0 };
    let mut prolog_comments = Vec::new();
    loop {
        p.skip_ws();
        if p.starts("<?") {
            p.skip_past("?>");
        } else if p.starts("<!--") {
            p.i += 4;
            let c = p.skip_past("-->").unwrap_or("");
            prolog_comments.push(c.to_string());
        } else if p.starts("<!") {
            p.skip_past(">");
        } else if p.starts("<") {
            break;
        } else if p.rest().is_empty() {
            return Err("no root element".into());
        } else {
            return Err("text before the root element".into());
        }
    }
    let (root, truncated) = parse_tree(&mut p)?;
    Ok(Document {
        prolog_comments,
        root,
        truncated,
    })
}

/// Parses a single element (a fragment kept in `extras`).
pub(crate) fn parse_element(text: &str) -> Result<Element, String> {
    parse(text).map(|d| d.root)
}

fn parse_tree(p: &mut P<'_>) -> Result<(Element, bool), String> {
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    while root.is_none() {
        if p.rest().is_empty() {
            // Truncated: close everything that is open.
            let mut cur = stack.pop().ok_or("no root element")?;
            while let Some(mut parent) = stack.pop() {
                parent.push(cur);
                cur = parent;
            }
            return Ok((cur, true));
        }
        if p.starts("</") {
            p.i += 2;
            let name = p.name();
            p.skip_past(">");
            if let Some(pos) = stack.iter().rposition(|e| e.name == name) {
                // Closes `name` and, implicitly, anything left open inside it.
                while stack.len() > pos {
                    let done = stack.pop().ok_or("unbalanced tags")?;
                    match stack.last_mut() {
                        Some(parent) => parent.push(done),
                        None => root = Some(done),
                    }
                }
            }
        } else if p.starts("<!--") {
            p.i += 4;
            let c = p.skip_past("-->").unwrap_or("").to_string();
            if let Some(top) = stack.last_mut() {
                top.children.push(XNode::Comment(c));
            }
        } else if p.starts("<![CDATA[") {
            p.i += 9;
            let c = p.skip_past("]]>").unwrap_or("").to_string();
            if let Some(top) = stack.last_mut() {
                if !c.trim().is_empty() {
                    top.children.push(XNode::Text(c));
                }
            }
        } else if p.starts("<?") || p.starts("<!") {
            p.skip_past(">");
        } else if p.starts("<") {
            p.i += 1;
            let name = p.name();
            if name.is_empty() {
                return Err(format!("malformed tag at byte {}", p.i));
            }
            let mut el = Element::new(&name);
            let self_closing = parse_attrs(p, &mut el)?;
            if self_closing {
                match stack.last_mut() {
                    Some(parent) => parent.push(el),
                    None => root = Some(el),
                }
            } else {
                if stack.len() >= MAX_DEPTH {
                    return Err("elements nested too deeply".into());
                }
                stack.push(el);
            }
        } else {
            let r = p.rest();
            let end = r.find('<').unwrap_or(r.len());
            let raw = &r[..end];
            p.i += end;
            if !raw.trim().is_empty() {
                if let Some(top) = stack.last_mut() {
                    top.children.push(XNode::Text(unescape(raw)));
                }
            }
        }
    }
    let root = root.ok_or("no root element")?;
    Ok((root, false))
}

/// Parses attributes up to and including `>` or `/>`. Returns whether the tag self-closes.
fn parse_attrs(p: &mut P<'_>, el: &mut Element) -> Result<bool, String> {
    loop {
        p.skip_ws();
        if p.rest().is_empty() {
            // Truncated inside a tag: keep what we have.
            return Ok(true);
        }
        if p.starts("/>") {
            p.i += 2;
            return Ok(true);
        }
        if p.starts(">") {
            p.i += 1;
            return Ok(false);
        }
        let key = p.name();
        if key.is_empty() {
            return Err(format!("malformed attribute at byte {}", p.i));
        }
        p.skip_ws();
        if !p.starts("=") {
            // A valueless attribute is not XML; keep it empty rather than failing.
            el.set_attr(&key, "");
            continue;
        }
        p.i += 1;
        p.skip_ws();
        let quote = match p.rest().chars().next() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err(format!("attribute {key} has no quoted value")),
        };
        p.i += 1;
        let r = p.rest();
        let Some(end) = r.find(quote) else {
            p.i = p.s.len();
            return Ok(true);
        };
        let value = unescape(&r[..end]);
        p.i += end + 1;
        el.set_attr(&key, value);
    }
}

fn unescape(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let decoded = rest.find(';').filter(|&e| e <= 10).and_then(|e| {
            let ent = &rest[1..e];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => ent.strip_prefix('#').and_then(|n| {
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(code)
                }),
            };
            ch.map(|c| (c, e + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Characters XML 1.0 forbids are dropped.
fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

fn escape_into(out: &mut String, s: &str, attr: bool) {
    for c in s.chars().filter(|&c| xml_char(c)) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\n' if attr => out.push_str("&#10;"),
            '\r' if attr => out.push_str("&#13;"),
            '\t' if attr => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
}

fn write_el(out: &mut String, e: &Element) {
    out.push('<');
    out.push_str(&e.name);
    for (k, v) in &e.attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        escape_into(out, v, true);
        out.push('"');
    }
    out.push('>');
    for c in &e.children {
        match c {
            XNode::Element(child) => {
                write_el(out, child);
                out.push('\n');
            }
            XNode::Text(t) => escape_into(out, t, false),
            XNode::Comment(t) => {
                out.push_str("<!--");
                out.push_str(&t.replace("--", "- -"));
                out.push_str("-->");
            }
        }
    }
    out.push_str("</");
    out.push_str(&e.name);
    out.push('>');
}

/// One element as a string (no declaration, no trailing newline).
pub(crate) fn write_element(e: &Element) -> String {
    let mut s = String::new();
    write_el(&mut s, e);
    s
}

/// A document in Traktor's layout: declaration, root, `<X></X>` for empty elements, a newline
/// after every child element.
pub(crate) fn write_document(doc: &Document) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\" ?>\n");
    for c in &doc.prolog_comments {
        s.push_str("<!--");
        s.push_str(&c.replace("--", "- -"));
        s.push_str("-->\n");
    }
    write_el(&mut s, &doc.root);
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_escapes_and_order() {
        let src = "<?xml version=\"1.0\"?><!-- hi --><A z=\"1\" b='x &amp; &lt;y&gt; &#233; &#xE9; \"q\"'><B/><C k=\"v\">t &amp; u</C></A>";
        let d = parse(src).unwrap();
        assert_eq!(d.prolog_comments, vec![" hi ".to_string()]);
        assert_eq!(d.root.attrs[0].0, "z");
        assert_eq!(d.root.attr("b"), Some("x & <y> é é \"q\""));
        let out = write_document(&d);
        let d2 = parse(&out).unwrap();
        assert_eq!(d2.root, d.root);
        assert!(out.contains("<B></B>"));
    }

    #[test]
    fn truncated_input_is_closed() {
        let d = parse("<A><B x=\"1\"><C y=\"2\"></C><D z=\"3").unwrap();
        assert!(d.truncated);
        let b = d.root.child("B").unwrap();
        assert!(b.child("C").is_some());
    }

    #[test]
    fn stray_end_tags_and_garbage() {
        let d = parse("<A></X><B></B></A>").unwrap();
        assert!(d.root.child("B").is_some());
        assert!(parse("").is_err());
        assert!(parse("just text").is_err());
        assert!(parse("<A b=c></A>").is_err());
    }

    #[test]
    fn control_chars_and_whitespace_attrs() {
        let e = Element::new("A").with_attr("k", "a\nb\u{1}c");
        let s = write_element(&e);
        assert_eq!(s, "<A k=\"a&#10;bc\"></A>");
        assert_eq!(parse_element(&s).unwrap().attr("k"), Some("a\nbc"));
    }

    #[test]
    fn deep_nesting_is_rejected() {
        let s = "<a>".repeat(1000);
        assert!(parse(&s).is_err());
    }
}

//! A minimal Apple XML property list model: parse (via the XML DOM), serialise in Apple's
//! tab-indented layout, and convert to/from JSON for `extras`.

use serde_json::{Map, Number, Value as Json};

use crate::xml::{self, Element};

/// A property list value. Dictionaries keep their key order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Dict(Vec<(String, Value)>),
    Array(Vec<Value>),
    String(String),
    Integer(i64),
    Real(f64),
    Bool(bool),
    /// ISO 8601 text, e.g. `2026-12-08T06:00:00Z`.
    Date(String),
    /// Base64 text.
    Data(String),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Integer(i) => Some(*i),
            Value::Real(r) if r.is_finite() => Some(*r as i64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }
}

/// Looks up a key of a dictionary body.
pub(crate) fn get<'a>(dict: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    dict.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Sets (replaces or appends) a key.
pub(crate) fn set(dict: &mut Vec<(String, Value)>, key: &str, value: Value) {
    match dict.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value,
        None => dict.push((key.to_string(), value)),
    }
}

/// Parses a plist document (root must be `<plist>` with one value).
pub(crate) fn parse(bytes: &[u8]) -> Result<Value, String> {
    let root = xml::parse(bytes)?;
    if root.name != "plist" {
        return Err(format!("root element is <{}>, expected <plist>", root.name));
    }
    let first = root
        .elements()
        .next()
        .ok_or_else(|| "empty <plist>".to_string())?;
    value(first)
}

fn value(el: &Element) -> Result<Value, String> {
    Ok(match el.name.as_str() {
        "dict" => {
            let mut out = Vec::new();
            let mut key: Option<String> = None;
            for c in el.elements() {
                if c.name == "key" {
                    key = Some(c.text());
                } else {
                    let k = key
                        .take()
                        .ok_or_else(|| format!("<{}> without a <key> in a <dict>", c.name))?;
                    out.push((k, value(c)?));
                }
            }
            Value::Dict(out)
        }
        "array" => Value::Array(el.elements().map(value).collect::<Result<_, _>>()?),
        "string" => Value::String(el.text()),
        "integer" => {
            let t = el.text();
            let t = t.trim();
            match t.parse::<i64>() {
                Ok(i) => Value::Integer(i),
                Err(_) => Value::Real(t.parse::<f64>().map_err(|_| format!("bad integer {t:?}"))?),
            }
        }
        "real" => {
            let t = el.text();
            Value::Real(
                t.trim()
                    .parse::<f64>()
                    .map_err(|_| format!("bad real {t:?}"))?,
            )
        }
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "date" => Value::Date(el.text().trim().to_string()),
        "data" => Value::Data(el.text().split_whitespace().collect()),
        other => return Err(format!("unknown plist element <{other}>")),
    })
}

/// Serialises a value as a complete plist document (Apple's tab-indented layout).
pub(crate) fn to_xml(root: &Value) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n",
    );
    write_value(&mut s, root, 0);
    s.push_str("</plist>\n");
    s
}

fn indent(s: &mut String, depth: usize) {
    for _ in 0..depth {
        s.push('\t');
    }
}

fn write_value(s: &mut String, v: &Value, depth: usize) {
    indent(s, depth);
    match v {
        Value::Dict(d) => {
            s.push_str("<dict>\n");
            for (k, v) in d {
                indent(s, depth + 1);
                s.push_str(&format!("<key>{}</key>", xml::escape(k)));
                write_inline(s, v, depth + 1);
            }
            indent(s, depth);
            s.push_str("</dict>\n");
        }
        Value::Array(a) => {
            s.push_str("<array>\n");
            for v in a {
                write_value(s, v, depth + 1);
            }
            indent(s, depth);
            s.push_str("</array>\n");
        }
        scalar => {
            s.push_str(&scalar_xml(scalar));
            s.push('\n');
        }
    }
}

/// A dict value after its `<key>` (scalars on the same line, containers on the next).
fn write_inline(s: &mut String, v: &Value, depth: usize) {
    match v {
        Value::Dict(_) | Value::Array(_) => {
            s.push('\n');
            write_value(s, v, depth);
        }
        scalar => {
            s.push_str(&scalar_xml(scalar));
            s.push('\n');
        }
    }
}

fn scalar_xml(v: &Value) -> String {
    match v {
        Value::String(t) => format!("<string>{}</string>", xml::escape(t)),
        Value::Integer(i) => format!("<integer>{i}</integer>"),
        Value::Real(r) if r.is_finite() => format!("<real>{r}</real>"),
        Value::Real(_) => "<real>0</real>".to_string(),
        Value::Bool(true) => "<true/>".to_string(),
        Value::Bool(false) => "<false/>".to_string(),
        Value::Date(d) => format!("<date>{}</date>", xml::escape(d)),
        Value::Data(d) => format!("<data>{}</data>", xml::escape(d)),
        Value::Dict(_) | Value::Array(_) => String::new(),
    }
}

/// Plist value to JSON (dates and data are tagged objects `{"$date": ..}` / `{"$data": ..}`).
pub(crate) fn to_json(v: &Value) -> Json {
    match v {
        Value::Dict(d) => {
            let mut m = Map::new();
            for (k, v) in d {
                m.insert(k.clone(), to_json(v));
            }
            Json::Object(m)
        }
        Value::Array(a) => Json::Array(a.iter().map(to_json).collect()),
        Value::String(s) => Json::String(s.clone()),
        Value::Integer(i) => Json::from(*i),
        Value::Real(r) => Number::from_f64(*r).map_or(Json::Null, Json::Number),
        Value::Bool(b) => Json::Bool(*b),
        Value::Date(d) => tagged("$date", d),
        Value::Data(d) => tagged("$data", d),
    }
}

fn tagged(tag: &str, text: &str) -> Json {
    let mut m = Map::new();
    m.insert(tag.to_string(), Json::String(text.to_string()));
    Json::Object(m)
}

/// JSON back to a plist value (inverse of [`to_json`]; `null` becomes an empty string).
pub(crate) fn from_json(j: &Json) -> Value {
    match j {
        Json::Object(m) if m.len() == 1 => {
            if let Some(Json::String(d)) = m.get("$date") {
                return Value::Date(d.clone());
            }
            if let Some(Json::String(d)) = m.get("$data") {
                return Value::Data(d.clone());
            }
            Value::Dict(vec![(
                m.keys().next().cloned().unwrap_or_default(),
                from_json(m.values().next().unwrap_or(&Json::Null)),
            )])
        }
        Json::Object(m) => Value::Dict(m.iter().map(|(k, v)| (k.clone(), from_json(v))).collect()),
        Json::Array(a) => Value::Array(a.iter().map(from_json).collect()),
        Json::String(s) => Value::String(s.clone()),
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Real(n.as_f64().unwrap_or(0.0)),
        },
        Json::Null => Value::String(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_write_round_trip() {
        let doc = Value::Dict(vec![
            ("Name".into(), Value::String("a & <b>".into())),
            ("N".into(), Value::Integer(-3)),
            ("R".into(), Value::Real(1.5)),
            ("T".into(), Value::Bool(true)),
            ("D".into(), Value::Date("2026-12-08T06:00:00Z".into())),
            ("B".into(), Value::Data("AAEC".into())),
            (
                "L".into(),
                Value::Array(vec![
                    Value::Dict(vec![("x".into(), Value::Integer(1))]),
                    Value::Array(vec![]),
                ]),
            ),
            ("E".into(), Value::Dict(vec![])),
        ]);
        let xml = to_xml(&doc);
        assert_eq!(parse(xml.as_bytes()).unwrap(), doc, "{xml}");
        // JSON objects are key-sorted, so only the content survives the detour, not the order.
        assert_eq!(to_json(&from_json(&to_json(&doc))), to_json(&doc));
    }

    #[test]
    fn rejects_malformed() {
        assert!(parse(b"<plist><dict><string>x</string></dict></plist>").is_err());
        assert!(parse(b"<plist><weird/></plist>").is_err());
        assert!(parse(b"<notplist/>").is_err());
    }
}

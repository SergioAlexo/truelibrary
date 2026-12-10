//! Codec for TSAF, the binary object archive djay Pro (5.x, "djay Pro AI") uses for the
//! `data` blobs of its YapDatabase `MediaLibrary.db`.
//!
//! Clean-room implementation written for TrueLibrary from the format description in
//! `docs/formats/djay.md`. The facts come from public write-ups: the module documentation
//! of `djay-pro-autohotcue` (MIT, which validated this layout byte-for-byte on a real
//! library) and `djay-connect`'s `docs/FORMAT.md` (MIT). No code was copied.
//!
//! # Layout
//!
//! ```text
//! header (20 bytes, little-endian):
//!   "TSAF" | u16 version_a | u16 version_b | u64 container_count | u32 string_count
//! body: one value (normally an object)
//! ```
//!
//! Multi-byte payloads are aligned to their natural size (2, 4 or 8) **relative to the
//! start of the blob**, padded with zero bytes. Strings are interned: the first occurrence
//! is written inline (`0x08`, NUL-terminated UTF-8) and appended to a table, later ones as
//! a one-byte back-reference (`0x05 idx`). An object is `0x2B`, a class-name string token,
//! then `value [name]` pairs (the value comes **first**; the name is optional, a field is
//! anonymous when the next token is not a string), terminated by `0x00`.
//!
//! `container_count` counts objects, arrays/sets, data and `0x30` doubles, in the order they
//! *finish* (children before parent). Tag `0x02 idx` refers back to such a container by
//! that index. This codec keeps the raw index ([`Value::Ref`]); a writer that edits a record
//! must recompute it (see the T23 brief: a stale index crashed djay in a public report).

use std::fmt;

/// Blob magic.
pub const MAGIC: &[u8; 4] = b"TSAF";

/// Tag byte constants.
pub mod tag {
    /// End of object.
    pub const END: u8 = 0x00;
    /// Back-reference to an earlier container (u8 index).
    pub const CONTAINER_REF: u8 = 0x02;
    /// Back-reference to an earlier string (u8 index into the intern table).
    pub const STRING_REF: u8 = 0x05;
    /// Inline NUL-terminated UTF-8 string.
    pub const STRING: u8 = 0x08;
    /// Array (mutable variant).
    pub const ARRAY_A: u8 = 0x0A;
    /// Array (immutable variant).
    pub const ARRAY_B: u8 = 0x0B;
    /// Array (third variant, seen for queue item UUIDs).
    pub const ARRAY_C: u8 = 0x0C;
    /// `true`.
    pub const TRUE: u8 = 0x0D;
    /// `false`.
    pub const FALSE: u8 = 0x0E;
    /// Integer, u8 payload.
    pub const INT8: u8 = 0x0F;
    /// Integer, u16 payload (2-aligned).
    pub const INT16: u8 = 0x10;
    /// Integer, u32 payload (4-aligned).
    pub const INT32: u8 = 0x11;
    /// float32 (4-aligned).
    pub const F32: u8 = 0x13;
    /// float64 reported by one Windows write-up (unverified; treated as 8-aligned, not a
    /// container).
    pub const F64_ALT: u8 = 0x14;
    /// Data: u32 length (4-aligned), bytes, zero padding to 4.
    pub const DATA: u8 = 0x15;
    /// Ordered set (u32 count, 4-aligned).
    pub const ORDERED_SET: u8 = 0x19;
    /// Set (u32 count, 4-aligned).
    pub const SET: u8 = 0x1A;
    /// URL: string token followed by `0x00`.
    pub const URL: u8 = 0x21;
    /// Object begin.
    pub const OBJECT: u8 = 0x2B;
    /// Integer 1 without payload.
    pub const ONE: u8 = 0x2D;
    /// Integer 0 without payload.
    pub const ZERO: u8 = 0x2E;
    /// float64 (8-aligned), used for NSDate (CFAbsoluteTime seconds). Counts as a container.
    pub const F64: u8 = 0x30;
}

fn is_array_tag(t: u8) -> bool {
    matches!(
        t,
        tag::ARRAY_A | tag::ARRAY_B | tag::ARRAY_C | tag::ORDERED_SET | tag::SET
    )
}

/// A decoded TSAF value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// An object: class name plus ordered `(name, value)` fields.
    Object(Object),
    /// An array or set; `tag` is the original tag byte (see [`tag`]).
    Array {
        /// Original tag byte.
        tag: u8,
        /// Items in stored order.
        items: Vec<Value>,
    },
    /// A string.
    Str(String),
    /// An integer; `tag` is [`tag::INT8`], [`tag::INT16`] or [`tag::INT32`].
    Int {
        /// Original tag byte (payload width).
        tag: u8,
        /// Value.
        value: u32,
    },
    /// Payload-less integer: [`tag::ONE`] (1) or [`tag::ZERO`] (0).
    Marker(u8),
    /// float32.
    F32(f32),
    /// float64; `tag` is [`tag::F64`] (date/double) or [`tag::F64_ALT`].
    F64 {
        /// Original tag byte.
        tag: u8,
        /// Value.
        value: f64,
    },
    /// Boolean.
    Bool(bool),
    /// Raw data.
    Data(Vec<u8>),
    /// URL string.
    Url(String),
    /// Back-reference to the container with this index (finish order).
    Ref(u8),
}

/// A TSAF object.
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    /// Class name (`ADCMediaItemUserData`, `ADCCuePoint`, ...).
    pub class: String,
    /// Fields in stored order; `None` names are anonymous fields.
    pub fields: Vec<(Option<String>, Value)>,
}

impl Object {
    /// A new empty object.
    pub fn new(class: impl Into<String>) -> Object {
        Object {
            class: class.into(),
            fields: Vec::new(),
        }
    }

    /// Builder: appends a named field.
    pub fn with(mut self, name: impl Into<String>, value: Value) -> Object {
        self.fields.push((Some(name.into()), value));
        self
    }

    /// The first field with this name.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.fields
            .iter()
            .find(|(n, _)| n.as_deref() == Some(name))
            .map(|(_, v)| v)
    }
}

impl Value {
    /// Numeric view of ints, markers, floats and bools.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int { value, .. } => Some(f64::from(*value)),
            Value::Marker(t) => Some(if *t == tag::ONE { 1.0 } else { 0.0 }),
            Value::F32(v) => Some(f64::from(*v)),
            Value::F64 { value, .. } => Some(*value),
            Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    /// Integer view of ints and markers.
    pub fn as_int(&self) -> Option<u32> {
        match self {
            Value::Int { value, .. } => Some(*value),
            Value::Marker(t) => Some(u32::from(*t == tag::ONE)),
            _ => None,
        }
    }

    /// String view of strings and URLs.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Url(s) => Some(s),
            _ => None,
        }
    }

    /// Object view.
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// Items of an array or set.
    pub fn as_items(&self) -> Option<&[Value]> {
        match self {
            Value::Array { items, .. } => Some(items),
            _ => None,
        }
    }

    /// Smallest integer encoding for `v` (the encoding djay uses, per public reports).
    pub fn int(v: u32) -> Value {
        match v {
            0 => Value::Marker(tag::ZERO),
            1 => Value::Marker(tag::ONE),
            2..=0xFF => Value::Int {
                tag: tag::INT8,
                value: v,
            },
            0x100..=0xFFFF => Value::Int {
                tag: tag::INT16,
                value: v,
            },
            _ => Value::Int {
                tag: tag::INT32,
                value: v,
            },
        }
    }

    /// An array with the mutable-array tag.
    pub fn array(items: Vec<Value>) -> Value {
        Value::Array {
            tag: tag::ARRAY_A,
            items,
        }
    }

    /// A string value.
    pub fn str(s: impl Into<String>) -> Value {
        Value::Str(s.into())
    }

    fn counts_as_container(&self) -> bool {
        matches!(
            self,
            Value::Object(_)
                | Value::Array { .. }
                | Value::Data(_)
                | Value::F64 { tag: tag::F64, .. }
        )
    }
}

/// A parsed blob.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// The two header version numbers (observed: 3, 3).
    pub version: (u16, u16),
    /// Root value.
    pub root: Value,
}

/// A TSAF decoding or encoding error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsafError {
    /// Byte offset where the problem was detected.
    pub offset: usize,
    /// What went wrong.
    pub msg: String,
}

impl fmt::Display for TsafError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TSAF error at byte {}: {}", self.offset, self.msg)
    }
}

impl std::error::Error for TsafError {}

/// True if `buf` starts with the TSAF magic.
pub fn is_tsaf(buf: &[u8]) -> bool {
    buf.starts_with(MAGIC)
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    strings: Vec<String>,
    containers: usize,
    depth: usize,
}

const MAX_DEPTH: usize = 256;

impl<'a> Reader<'a> {
    fn err<T>(&self, msg: impl Into<String>) -> Result<T, TsafError> {
        Err(TsafError {
            offset: self.pos,
            msg: msg.into(),
        })
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], TsafError> {
        match self.buf.get(self.pos..self.pos + n) {
            Some(s) => {
                self.pos += n;
                Ok(s)
            }
            None => self.err(format!("unexpected end of data reading {n} bytes")),
        }
    }

    fn u8(&mut self) -> Result<u8, TsafError> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], TsafError> {
        let s = self.take(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(s);
        Ok(a)
    }

    fn align(&mut self, n: usize) -> Result<(), TsafError> {
        while !self.pos.is_multiple_of(n) {
            if self.u8()? != 0 {
                self.pos -= 1;
                return self.err("non-zero padding byte");
            }
        }
        Ok(())
    }

    fn cstr(&mut self) -> Result<String, TsafError> {
        let rest = &self.buf[self.pos.min(self.buf.len())..];
        let Some(end) = rest.iter().position(|&b| b == 0) else {
            return self.err("unterminated string");
        };
        let s = match std::str::from_utf8(&rest[..end]) {
            Ok(s) => s.to_owned(),
            Err(_) => return self.err("string is not valid UTF-8"),
        };
        self.pos += end + 1;
        self.strings.push(s.clone());
        Ok(s)
    }

    fn string_ref(&mut self) -> Result<String, TsafError> {
        let idx = usize::from(self.u8()?);
        match self.strings.get(idx) {
            Some(s) => Ok(s.clone()),
            None => self.err(format!("string back-reference {idx} out of range")),
        }
    }

    fn string_token(&mut self) -> Result<String, TsafError> {
        match self.u8()? {
            tag::STRING => self.cstr(),
            tag::STRING_REF => self.string_ref(),
            t => {
                self.pos -= 1;
                self.err(format!("expected string token, found tag {t:#04x}"))
            }
        }
    }

    fn value(&mut self, t: u8) -> Result<Value, TsafError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.err("nesting too deep");
        }
        let v = self.value_inner(t)?;
        self.depth -= 1;
        if v.counts_as_container() {
            self.containers += 1;
        }
        Ok(v)
    }

    fn value_inner(&mut self, t: u8) -> Result<Value, TsafError> {
        Ok(match t {
            tag::OBJECT => {
                let mut obj = Object::new(self.string_token()?);
                loop {
                    let vt = self.u8()?;
                    if vt == tag::END {
                        break;
                    }
                    let val = self.value(vt)?;
                    let name = match self.buf.get(self.pos) {
                        Some(&tag::STRING) | Some(&tag::STRING_REF) => Some(self.string_token()?),
                        _ => None,
                    };
                    obj.fields.push((name, val));
                }
                Value::Object(obj)
            }
            t if is_array_tag(t) => {
                self.align(4)?;
                let n = u32::from_le_bytes(self.array()?) as usize;
                if n > self.buf.len() {
                    return self.err(format!("implausible item count {n}"));
                }
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    let it = self.u8()?;
                    items.push(self.value(it)?);
                }
                Value::Array { tag: t, items }
            }
            tag::CONTAINER_REF => {
                let idx = self.u8()?;
                if usize::from(idx) >= self.containers {
                    return self.err(format!("container back-reference {idx} not yet defined"));
                }
                Value::Ref(idx)
            }
            tag::STRING => Value::Str(self.cstr()?),
            tag::STRING_REF => Value::Str(self.string_ref()?),
            tag::F32 => {
                self.align(4)?;
                Value::F32(f32::from_le_bytes(self.array()?))
            }
            tag::F64 | tag::F64_ALT => {
                self.align(8)?;
                Value::F64 {
                    tag: t,
                    value: f64::from_le_bytes(self.array()?),
                }
            }
            tag::INT8 => Value::Int {
                tag: t,
                value: u32::from(self.u8()?),
            },
            tag::INT16 => {
                self.align(2)?;
                Value::Int {
                    tag: t,
                    value: u32::from(u16::from_le_bytes(self.array()?)),
                }
            }
            tag::INT32 => {
                self.align(4)?;
                Value::Int {
                    tag: t,
                    value: u32::from_le_bytes(self.array()?),
                }
            }
            tag::DATA => {
                self.align(4)?;
                let n = u32::from_le_bytes(self.array()?) as usize;
                let d = self.take(n)?.to_vec();
                self.align(4)?;
                Value::Data(d)
            }
            tag::URL => {
                let s = self.string_token()?;
                if self.u8()? != tag::END {
                    return self.err("URL missing terminator");
                }
                Value::Url(s)
            }
            tag::TRUE => Value::Bool(true),
            tag::FALSE => Value::Bool(false),
            tag::ONE | tag::ZERO => Value::Marker(t),
            other => {
                self.pos -= 1;
                return self.err(format!("unknown tag {other:#04x}"));
            }
        })
    }
}

/// Parses a TSAF blob. Strict: trailing bytes or header counts that do not match the body
/// are errors (a mismatch means this codec does not understand the blob).
pub fn parse(buf: &[u8]) -> Result<Document, TsafError> {
    if !is_tsaf(buf) {
        return Err(TsafError {
            offset: 0,
            msg: "bad magic (not a TSAF blob)".into(),
        });
    }
    let mut r = Reader {
        buf,
        pos: 4,
        strings: Vec::new(),
        containers: 0,
        depth: 0,
    };
    let va = u16::from_le_bytes(r.array()?);
    let vb = u16::from_le_bytes(r.array()?);
    let n_containers = u64::from_le_bytes(r.array()?);
    let n_strings = u32::from_le_bytes(r.array()?);
    let t = r.u8()?;
    let root = r.value(t)?;
    if r.pos != buf.len() {
        return r.err(format!("{} trailing bytes", buf.len() - r.pos));
    }
    if r.strings.len() as u64 != u64::from(n_strings) {
        return r.err(format!(
            "string count mismatch: header {n_strings}, body {}",
            r.strings.len()
        ));
    }
    if r.containers as u64 != n_containers {
        return r.err(format!(
            "container count mismatch: header {n_containers}, body {}",
            r.containers
        ));
    }
    Ok(Document {
        version: (va, vb),
        root,
    })
}

struct Writer {
    out: Vec<u8>,
    strings: Vec<String>,
    containers: usize,
}

impl Writer {
    fn err<T>(&self, msg: impl Into<String>) -> Result<T, TsafError> {
        Err(TsafError {
            offset: self.out.len(),
            msg: msg.into(),
        })
    }

    fn align(&mut self, n: usize) {
        while !self.out.len().is_multiple_of(n) {
            self.out.push(0);
        }
    }

    fn string_token(&mut self, s: &str) -> Result<(), TsafError> {
        if s.as_bytes().contains(&0) {
            return self.err("string contains NUL");
        }
        match self.strings.iter().position(|x| x == s) {
            Some(idx) => {
                let Ok(idx) = u8::try_from(idx) else {
                    return self.err(format!("string back-reference {idx} exceeds u8"));
                };
                self.out.extend([tag::STRING_REF, idx]);
            }
            None => {
                self.strings.push(s.to_owned());
                self.out.push(tag::STRING);
                self.out.extend_from_slice(s.as_bytes());
                self.out.push(0);
            }
        }
        Ok(())
    }

    fn value(&mut self, v: &Value) -> Result<(), TsafError> {
        match v {
            Value::Object(o) => {
                self.out.push(tag::OBJECT);
                self.string_token(&o.class)?;
                for (name, val) in &o.fields {
                    self.value(val)?;
                    if let Some(n) = name {
                        self.string_token(n)?;
                    }
                }
                self.out.push(tag::END);
            }
            Value::Array { tag: t, items } => {
                if !is_array_tag(*t) {
                    return self.err(format!("{t:#04x} is not an array tag"));
                }
                self.out.push(*t);
                self.align(4);
                let Ok(n) = u32::try_from(items.len()) else {
                    return self.err("too many items");
                };
                self.out.extend(n.to_le_bytes());
                for it in items {
                    self.value(it)?;
                }
            }
            Value::Str(s) => self.string_token(s)?,
            Value::Int { tag: t, value } => match *t {
                tag::INT8 => {
                    let Ok(b) = u8::try_from(*value) else {
                        return self.err("INT8 value out of range");
                    };
                    self.out.extend([tag::INT8, b]);
                }
                tag::INT16 => {
                    let Ok(h) = u16::try_from(*value) else {
                        return self.err("INT16 value out of range");
                    };
                    self.out.push(tag::INT16);
                    self.align(2);
                    self.out.extend(h.to_le_bytes());
                }
                tag::INT32 => {
                    self.out.push(tag::INT32);
                    self.align(4);
                    self.out.extend(value.to_le_bytes());
                }
                other => return self.err(format!("{other:#04x} is not an integer tag")),
            },
            Value::Marker(t) => {
                if *t != tag::ONE && *t != tag::ZERO {
                    return self.err(format!("{t:#04x} is not a marker tag"));
                }
                self.out.push(*t);
            }
            Value::F32(f) => {
                self.out.push(tag::F32);
                self.align(4);
                self.out.extend(f.to_le_bytes());
            }
            Value::F64 { tag: t, value } => {
                if *t != tag::F64 && *t != tag::F64_ALT {
                    return self.err(format!("{t:#04x} is not a float64 tag"));
                }
                self.out.push(*t);
                self.align(8);
                self.out.extend(value.to_le_bytes());
            }
            Value::Bool(b) => self.out.push(if *b { tag::TRUE } else { tag::FALSE }),
            Value::Data(d) => {
                self.out.push(tag::DATA);
                self.align(4);
                let Ok(n) = u32::try_from(d.len()) else {
                    return self.err("data too long");
                };
                self.out.extend(n.to_le_bytes());
                self.out.extend_from_slice(d);
                self.align(4);
            }
            Value::Url(s) => {
                self.out.push(tag::URL);
                self.string_token(s)?;
                self.out.push(tag::END);
            }
            Value::Ref(idx) => {
                if usize::from(*idx) >= self.containers {
                    return self.err(format!("container back-reference {idx} not yet written"));
                }
                self.out.extend([tag::CONTAINER_REF, *idx]);
            }
        }
        if v.counts_as_container() {
            self.containers += 1;
        }
        Ok(())
    }
}

/// Serializes a document. `serialize(&parse(b)?)? == b` for every blob this codec parses
/// (byte-exact), provided djay interns strings first-occurrence-wise as reported.
pub fn serialize(doc: &Document) -> Result<Vec<u8>, TsafError> {
    let mut w = Writer {
        out: Vec::with_capacity(256),
        strings: Vec::new(),
        containers: 0,
    };
    w.out.extend_from_slice(MAGIC);
    w.out.extend(doc.version.0.to_le_bytes());
    w.out.extend(doc.version.1.to_le_bytes());
    w.out.extend([0u8; 12]);
    w.value(&doc.root)?;
    let containers = (w.containers as u64).to_le_bytes();
    w.out[8..16].copy_from_slice(&containers);
    let Ok(n_strings) = u32::try_from(w.strings.len()) else {
        return w.err("too many strings");
    };
    w.out[16..20].copy_from_slice(&n_strings.to_le_bytes());
    Ok(w.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(time: f32, end: f32, number: u32, comment: Option<&str>) -> Value {
        let mut o = Object::new("ADCCuePoint")
            .with("time", Value::F32(time))
            .with("endTime", Value::F32(end));
        if let Some(c) = comment {
            o = o.with("comment", Value::str(c));
        }
        Value::Object(o.with("number", Value::int(number)))
    }

    #[test]
    fn hand_built_header_and_alignment() {
        // Object with one f32 field: 20-byte header, then 0x2B 0x08 "C" 0x00 (20..24), F32 tag
        // at 24, 3 pad bytes, payload aligned to 28.
        let doc = Document {
            version: (3, 3),
            root: Value::Object(Object::new("C").with("t", Value::F32(1.5))),
        };
        let b = serialize(&doc).unwrap();
        assert_eq!(&b[0..4], b"TSAF");
        assert_eq!(&b[4..8], &[3, 0, 3, 0]);
        assert_eq!(u64::from_le_bytes(b[8..16].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(b[16..20].try_into().unwrap()), 2);
        assert_eq!(&b[20..24], &[0x2B, 0x08, b'C', 0]);
        assert_eq!(b[24], 0x13);
        assert_eq!(&b[25..28], &[0, 0, 0]);
        assert_eq!(&b[28..32], &1.5f32.to_le_bytes());
        assert_eq!(&b[32..], &[0x08, b't', 0, 0x00]);
        assert_eq!(parse(&b).unwrap(), doc);
    }

    #[test]
    fn user_data_record_round_trips_with_interning_and_refs() {
        let fp = Object::new("ADCAudioAlignmentFingerprint")
            .with("timestampIdentifierData", Value::Data(vec![0x78, 0x9c, 1]))
            .with("version", Value::Marker(tag::ZERO));
        let root = Object::new("ADCMediaItemUserData")
            .with("uuid", Value::str("abc"))
            .with(
                "cuePoints",
                Value::array(vec![
                    cue(1.0, -1.0, 1, Some("Intro")),
                    cue(30.25, 45.0, 2, None),
                ]),
            )
            .with("timestampIdentifier", Value::Object(fp))
            .with("playCount", Value::int(7))
            // Ref to the fingerprint: containers finish as cue0, cue1, array, data, fp => 4
            .with("timestampIdentifier", Value::Ref(4));
        let doc = Document {
            version: (3, 3),
            root: Value::Object(root),
        };
        let b = serialize(&doc).unwrap();
        let back = parse(&b).unwrap();
        assert_eq!(back, doc);
        assert_eq!(serialize(&back).unwrap(), b);
        // "ADCCuePoint", "time", "endTime", "number" are interned once.
        let s = String::from_utf8_lossy(&b);
        assert_eq!(s.matches("ADCCuePoint").count(), 1);
        assert_eq!(s.matches("endTime").count(), 1);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(b"bplist00").is_err());
        assert!(parse(b"TSAF").is_err());
        let mut b = serialize(&Document {
            version: (3, 3),
            root: Value::str("x"),
        })
        .unwrap();
        b.push(0);
        assert!(parse(&b).unwrap_err().msg.contains("trailing"));
        b.pop();
        b[16] = 9; // wrong string count
        assert!(parse(&b).unwrap_err().msg.contains("string count"));
    }

    #[test]
    fn unknown_tag_is_an_error_not_a_panic() {
        let mut b = serialize(&Document {
            version: (3, 3),
            root: Value::Bool(true),
        })
        .unwrap();
        b[20] = 0x7F;
        let e = parse(&b).unwrap_err();
        assert_eq!(e.offset, 20);
    }

    #[test]
    fn dangling_ref_rejected_both_ways() {
        let doc = Document {
            version: (3, 3),
            root: Value::array(vec![Value::Ref(0)]),
        };
        assert!(serialize(&doc).is_err());
    }
}

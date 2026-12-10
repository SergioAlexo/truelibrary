//! Property test: any well-formed TSAF value tree serializes, parses back to the same tree,
//! and re-serializes to the same bytes.

use proptest::prelude::*;
use truelib_fmt_djay::tsaf::{self, tag, Document, Object, Value};

fn arb_name() -> impl Strategy<Value = String> {
    // Small alphabet so interning (string back-references) is exercised a lot.
    prop::sample::select(vec![
        "uuid",
        "time",
        "endTime",
        "number",
        "comment",
        "cuePoints",
        "bpm",
        "é名",
        "",
    ])
    .prop_map(str::to_owned)
}

fn arb_leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        arb_name().prop_map(Value::Str),
        any::<u32>().prop_map(Value::int),
        any::<u8>().prop_map(|v| Value::Int {
            tag: tag::INT8,
            value: u32::from(v)
        }),
        any::<u16>().prop_map(|v| Value::Int {
            tag: tag::INT16,
            value: u32::from(v)
        }),
        (-1.0e6f32..1.0e6).prop_map(Value::F32),
        (-1.0e9f64..1.0e9).prop_map(|v| Value::F64 {
            tag: tag::F64,
            value: v
        }),
        any::<bool>().prop_map(Value::Bool),
        prop::collection::vec(any::<u8>(), 0..9).prop_map(Value::Data),
        arb_name().prop_map(|s| Value::Url(format!("file:///{s}"))),
    ]
}

fn arb_value() -> impl Strategy<Value = Value> {
    arb_leaf().prop_recursive(4, 48, 6, |inner| {
        prop_oneof![
            (
                prop::sample::select(vec![tag::ARRAY_A, tag::ARRAY_B, tag::SET]),
                prop::collection::vec(inner.clone(), 0..5)
            )
                .prop_map(|(t, items)| Value::Array { tag: t, items }),
            (
                arb_name(),
                // Names are always present: an anonymous field followed by a string value is
                // ambiguous in TSAF itself.
                prop::collection::vec((arb_name(), inner), 0..5)
            )
                .prop_map(|(class, fields)| Value::Object(Object {
                    class: format!("ADC{class}"),
                    fields: fields.into_iter().map(|(n, v)| (Some(n), v)).collect(),
                })),
        ]
    })
}

proptest! {
    #[test]
    fn serialize_parse_serialize_is_identity(root in arb_value()) {
        let doc = Document { version: (3, 3), root };
        let bytes = tsaf::serialize(&doc).expect("serialize");
        let back = tsaf::parse(&bytes).expect("parse");
        prop_assert_eq!(&back, &doc);
        prop_assert_eq!(tsaf::serialize(&back).expect("reserialize"), bytes);
    }

    #[test]
    fn parser_never_panics_on_mutations(root in arb_value(), idx in any::<prop::sample::Index>(), byte in any::<u8>()) {
        let mut bytes = tsaf::serialize(&Document { version: (3, 3), root }).expect("serialize");
        let i = idx.index(bytes.len());
        bytes[i] = byte;
        let _ = tsaf::parse(&bytes);
        bytes.truncate(i);
        let _ = tsaf::parse(&bytes);
    }
}

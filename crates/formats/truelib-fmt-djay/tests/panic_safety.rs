//! Panic-safety smoke test (T28): the TSAF parser must return an error for any input, never
//! panic, hang or allocate without bound. (`tsaf_roundtrip.rs` also mutates valid trees.)

use proptest::prelude::*;
use truelib_fmt_djay::tsaf::{self, Document, Object, Value};

fn header() -> Vec<u8> {
    let doc = Document {
        version: (3, 3),
        root: Value::Object(Object::new("ADCPlain").with("n", Value::int(1))),
    };
    tsaf::serialize(&doc).expect("serialize")
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 500, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn random_bytes_after_a_valid_header_never_panic(
        tail in proptest::collection::vec(any::<u8>(), 0..400),
        keep in 0usize..24,
    ) {
        let mut b = header();
        b.truncate(keep.min(b.len()));
        b.extend(tail);
        let _ = tsaf::is_tsaf(&b);
        let _ = tsaf::parse(&b);
    }

    #[test]
    fn pure_random_bytes_never_panic(b in proptest::collection::vec(any::<u8>(), 0..400)) {
        let _ = tsaf::parse(&b);
    }
}

//! Property test: any library, fitted to rekordbox XML's capabilities, survives a write and
//! a read.

mod common;

use std::collections::HashSet;

use common::{read, write, xml_format};
use proptest::prelude::*;
use truelib_core::model::arb::arb_library;
use truelib_core::test_support::library_diffs_under;
use truelib_core::WriteMode;
use truelib_transform::{fit, satisfies, FitPolicy};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn fitted_library_round_trips(lib in arb_library(5)) {
        let paths: HashSet<_> = lib.tracks.iter().map(|t| t.location.path.clone()).collect();
        prop_assume!(paths.len() == lib.tracks.len());
        let fmt = xml_format();
        let caps = fmt.capabilities();
        let (fitted, _losses) = fit(&lib, caps, &FitPolicy::default());
        prop_assert!(satisfies(&fitted, caps));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.xml");
        let report = write(&fitted, &path, WriteMode::Create);
        // A fitted library needs no further compromises (apart from timing notes).
        let real: Vec<_> = report
            .losses
            .iter()
            .filter(|l| !matches!(&l.kind, truelib_core::LossKind::FieldUnsupported(f) if f == "timing"))
            .collect();
        prop_assert!(real.is_empty(), "unexpected losses: {real:?}");

        let back = read(&path);
        let diffs = library_diffs_under(caps, &fitted, &back);
        prop_assert!(diffs.is_empty(), "{}", diffs.join("\n"));

        // Writing the read-back library again yields the same bytes.
        let path2 = dir.path().join("p2.xml");
        write(&back, &path2, WriteMode::Create);
        prop_assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(&path2).unwrap());
    }
}

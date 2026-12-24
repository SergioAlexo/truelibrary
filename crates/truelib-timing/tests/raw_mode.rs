//! Raw mode switches the built-in table to Gapless. Own test binary: the switch is
//! process-wide.

use truelib_model::{Codec, FormatId};
use truelib_timing::{RawTimingGuard, TimingTable};

#[test]
fn guard_forces_gapless_on_builtin_only() {
    let custom = TimingTable::from_toml_str(
        "[[entry]]\nformat = \"traktor\"\ncodec = \"mp3\"\nframe = { OffsetMs = 5.0 }\n",
    )
    .expect("parses");
    let before = custom.lookup(&FormatId::TRAKTOR, &Codec::Mp3, true);
    {
        let _g = RawTimingGuard::new();
        assert_eq!(
            TimingTable::builtin().lookup(&FormatId::TRAKTOR, &Codec::Mp3, true),
            truelib_timing::TimingFrame::Gapless
        );
        // Explicit tables are untouched.
        assert_eq!(custom.lookup(&FormatId::TRAKTOR, &Codec::Mp3, true), before);
    }
    assert_eq!(custom.lookup(&FormatId::TRAKTOR, &Codec::Mp3, true), before);
}

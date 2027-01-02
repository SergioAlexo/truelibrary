use proptest::prelude::*;
use truelib_fmt_serato::geob::*;
use truelib_model::Rgb;

mod common;

#[test]
fn markers2_round_trip_every_entry_type() {
    let m = common::sample_markers2();
    let bytes = m.encode();
    assert_eq!(&bytes[..2], &[1, 1]);
    assert_eq!(Markers2::decode(&bytes).unwrap(), m);
}

#[test]
fn markers2_empty() {
    let m = Markers2::default();
    assert_eq!(Markers2::decode(&m.encode()).unwrap(), m);
    // Only the header.
    let mut raw = vec![1u8, 1];
    raw.extend_from_slice(encode_serato_base64(&[1, 1, 0]).as_bytes());
    assert_eq!(Markers2::decode(&raw).unwrap().entries.len(), 0);
}

fn geob_from_raw(raw: &[u8], transform: impl Fn(String) -> String) -> Vec<u8> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
    let mut out = vec![1u8, 1];
    out.extend_from_slice(transform(b64).as_bytes());
    out
}

#[test]
fn markers2_base64_quirks() {
    let m = common::sample_markers2();
    // Reference: the raw decoded stream for every padding remainder.
    for extra in 0..4usize {
        let mut m2 = m.clone();
        m2.entries.push(Marker2Entry::Unknown {
            name: "PAD".into(),
            data: vec![7; extra],
        });
        let enc = m2.encode();
        let raw = decode_serato_base64(&enc[2..]).unwrap();
        // Standard padding.
        assert_eq!(
            Markers2::decode(&geob_from_raw(&raw, |s| s)).unwrap(),
            m2,
            "padded {extra}"
        );
        // No padding.
        assert_eq!(
            Markers2::decode(&geob_from_raw(&raw, |s| s
                .trim_end_matches('=')
                .to_string()))
            .unwrap(),
            m2,
            "unpadded {extra}"
        );
        // Line breaks every 8 chars, CRLF, trailing NULs.
        let wrapped = geob_from_raw(&raw, |s| {
            s.as_bytes()
                .chunks(8)
                .map(|c| String::from_utf8_lossy(c).into_owned())
                .collect::<Vec<_>>()
                .join("\r\n")
                + "\0\0\0"
        });
        assert_eq!(Markers2::decode(&wrapped).unwrap(), m2, "wrapped {extra}");
    }
}

#[test]
fn markers2_serato_cut_padding_quirk() {
    // Serato drops the trailing "A==": a length of 4n+1 characters is completed with "A".
    let mut raw = vec![1u8, 1];
    raw.extend_from_slice(b"COLOR\0\0\0\0\x04\0\x01\x02\x03");
    raw.push(0); // terminator
                 // 2 + 5+1+4+4 + 1 = 17 bytes -> 24 base64 chars with padding "=" (17 % 3 = 2).
    let full = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(&raw)
    };
    assert!(full.ends_with('='));
    // Craft a 4n+1 case: append a zero byte so the text ends in "A==", then cut it.
    let mut raw2 = raw.clone();
    raw2.extend_from_slice(&[0, 0, 0]); // 20 bytes: 28 chars, 20 % 3 == 2 -> "="
    let mut raw3 = raw.clone();
    raw3.push(0); // 18 bytes: no padding at all
    for r in [&raw2, &raw3] {
        let m = Markers2::decode(&geob_from_raw(r, |s| s)).unwrap();
        assert_eq!(m.entries, vec![Marker2Entry::Color(Rgb(1, 2, 3))]);
    }
    // 4n+1 characters: strip "A==" from a stream whose last byte is 0.
    let mut raw4 = raw.clone();
    raw4.extend_from_slice(&[0, 0]); // 19 bytes -> ends "AA==" -> hmm use cut
    let text = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(&raw4)
    };
    let cut = text.trim_end_matches('=');
    let cut = &cut[..cut.len() - 1]; // 4n+1 -> drop one more char
    assert_eq!(cut.len() % 4, 1, "{cut}");
    let mut g = vec![1u8, 1];
    g.extend_from_slice(cut.as_bytes());
    let m = Markers2::decode(&g).unwrap();
    assert_eq!(m.entries, vec![Marker2Entry::Color(Rgb(1, 2, 3))]);
}

#[test]
fn markers2_errors() {
    assert!(Markers2::decode(&[]).is_err());
    assert!(Markers2::decode(&[2, 1, b'A', b'A']).is_err());
    assert!(Markers2::decode(b"\x01\x01!!!!").is_err());
    // Entry whose length overruns the data.
    let mut raw = vec![1u8, 1];
    raw.extend_from_slice(b"CUE\0\0\0\x10\0\x01");
    assert!(Markers2::decode(&geob_from_raw(&raw, |s| s)).is_err());
}

#[test]
fn short_cue_payloads_become_unknown_entries() {
    let mut raw = vec![1u8, 1];
    raw.extend_from_slice(b"CUE\0\0\0\0\x03abc");
    raw.push(0);
    let m = Markers2::decode(&geob_from_raw(&raw, |s| s)).unwrap();
    assert!(matches!(&m.entries[0], Marker2Entry::Unknown { name, .. } if name == "CUE"));
}

#[test]
fn beatgrid_round_trip_and_errors() {
    let g = common::sample_beatgrid();
    assert_eq!(BeatGridTag::decode(&g.encode()).unwrap(), g);
    let empty = BeatGridTag {
        segments: vec![],
        terminal: None,
        footer: 0,
    };
    assert_eq!(BeatGridTag::decode(&empty.encode()).unwrap(), empty);
    let only_terminal = BeatGridTag {
        segments: vec![],
        terminal: Some((0.25, 128.0)),
        footer: 0,
    };
    assert_eq!(
        BeatGridTag::decode(&only_terminal.encode()).unwrap(),
        only_terminal
    );
    assert!(BeatGridTag::decode(&[]).is_err());
    assert!(BeatGridTag::decode(&[1, 1, 0, 0, 0, 0]).is_err());
    assert!(BeatGridTag::decode(&[1, 0, 0, 0, 0, 9, 0, 0]).is_err());
    // Missing footer is tolerated.
    let mut b = g.encode();
    b.pop();
    assert_eq!(BeatGridTag::decode(&b).unwrap().terminal, g.terminal);
}

#[test]
fn autotags_round_trip_and_errors() {
    let a = common::sample_autotags();
    assert_eq!(Autotags::decode(&a.encode()).unwrap(), a);
    assert_eq!(a.encode(), b"\x01\x01120.00\x001.234\0-2.500\0".to_vec());
    assert!(Autotags::decode(&[1, 1, b'x', 0]).is_err());
    assert!(Autotags::decode(&[]).is_err());
}

#[test]
fn legacy_markers_round_trip() {
    let m = LegacyMarkers {
        entries: vec![
            LegacyEntry {
                start_ms: Some(1500),
                end_ms: None,
                color: Rgb(0xCC, 0, 0),
                kind: 1,
                locked: false,
            },
            LegacyEntry {
                start_ms: None,
                end_ms: None,
                color: Rgb(0, 0, 0),
                kind: 0,
                locked: false,
            },
            LegacyEntry {
                start_ms: Some(8000),
                end_ms: Some(12_000),
                color: Rgb(0x27, 0xAA, 0xE1),
                kind: 3,
                locked: true,
            },
        ],
        track_color: Some(Rgb(1, 2, 3)),
    };
    assert_eq!(LegacyMarkers::decode(&m.encode()).unwrap(), m);
    assert!(LegacyMarkers::decode(&[2, 5, 0, 0, 0, 3]).is_err());
    assert!(LegacyMarkers::decode(&[]).is_err());
}

#[test]
fn serato32() {
    for v in [0u32, 1, 127, 128, 16_384, 1_000_000, (1 << 28) - 1] {
        assert_eq!(serato32_decode(serato32_encode(v)), v);
    }
}

#[test]
fn container_wrapping() {
    let data = vec![1u8, 1, b'x', 0, 9];
    let w = wrap_container("Serato Markers2", &data);
    assert!(w.starts_with(b"application/octet-stream\0\0Serato Markers2\0"));
    assert_eq!(unwrap_container(&w), data);
    // Unwrapped input passes through.
    assert_eq!(unwrap_container(&data), data);
}

fn arb_name() -> impl Strategy<Value = String> {
    "[^\0]{0,20}"
}

fn arb_rgb() -> impl Strategy<Value = Rgb> {
    (any::<u8>(), any::<u8>(), any::<u8>()).prop_map(|(r, g, b)| Rgb(r, g, b))
}

fn arb_entry() -> impl Strategy<Value = Marker2Entry> {
    prop_oneof![
        (any::<u8>(), any::<u32>(), arb_rgb(), arb_name()).prop_map(
            |(index, pos_ms, color, name)| {
                Marker2Entry::Cue {
                    index,
                    pos_ms,
                    color,
                    name,
                }
            }
        ),
        (
            any::<u8>(),
            any::<u32>(),
            any::<u32>(),
            arb_rgb(),
            any::<bool>(),
            arb_name()
        )
            .prop_map(|(index, start_ms, end_ms, color, locked, name)| {
                Marker2Entry::Loop {
                    index,
                    start_ms,
                    end_ms,
                    color,
                    locked,
                    name,
                }
            }),
        arb_rgb().prop_map(Marker2Entry::Color),
        any::<bool>().prop_map(Marker2Entry::BpmLock),
        ("[A-Z]{3,6}", proptest::collection::vec(any::<u8>(), 5..12))
            .prop_filter(
                "must not collide with a known entry name",
                |(n, _)| !matches!(n.as_str(), "CUE" | "LOOP" | "COLOR" | "BPMLOCK")
            )
            .prop_map(|(name, data)| Marker2Entry::Unknown { name, data }),
    ]
}

proptest! {
    #[test]
    fn markers2_proptest(entries in proptest::collection::vec(arb_entry(), 0..12)) {
        let m = Markers2 { entries };
        prop_assert_eq!(Markers2::decode(&m.encode()).unwrap(), m);
    }

    #[test]
    fn beatgrid_proptest(
        segs in proptest::collection::vec((0.0f32..1000.0, 0u32..64), 0..10),
        term in proptest::option::of((0.0f32..1000.0, 20.0f32..300.0)),
        footer in any::<u8>(),
    ) {
        let g = BeatGridTag {
            segments: segs.into_iter().map(|(pos_secs, beats_to_next)| GridSegment { pos_secs, beats_to_next }).collect(),
            terminal: term,
            footer,
        };
        // A grid with no terminal marker cannot tell its last segment apart on decode.
        prop_assume!(g.terminal.is_some() || g.segments.is_empty());
        prop_assert_eq!(BeatGridTag::decode(&g.encode()).unwrap(), g);
    }

    #[test]
    fn serato_base64_round_trip(data in proptest::collection::vec(any::<u8>(), 0..200)) {
        let text = encode_serato_base64(&data);
        prop_assert_eq!(decode_serato_base64(text.as_bytes()).unwrap(), data);
    }
}

// ------------------------------------------------------------------ T20: exact encoders

/// Hand-assembled `Markers2` / `BeatGrid` / `Autotags` payloads (the layouts documented in
/// docs/formats/serato.md), compared byte for byte with the encoders and re-decoded.
#[test]
fn encoders_produce_the_documented_bytes() {
    use base64::engine::general_purpose::STANDARD_NO_PAD;
    use base64::Engine;

    let mut cue = vec![0u8, 2];
    cue.extend(1500u32.to_be_bytes());
    cue.push(0);
    cue.extend([0xCC, 0, 0]);
    cue.extend([0, 0]);
    cue.extend(b"Intro\0");
    let mut lp = vec![0u8, 1];
    lp.extend(8000u32.to_be_bytes());
    lp.extend(12_000u32.to_be_bytes());
    lp.extend([0xFF; 4]);
    lp.extend([0, 0x27, 0xAA, 0xE1]);
    lp.push(0);
    lp.push(1);
    lp.extend(b"L\0");
    let mut raw = vec![1u8, 1];
    for (name, payload) in [
        ("CUE", cue),
        ("LOOP", lp),
        ("COLOR", vec![0, 1, 2, 3]),
        ("BPMLOCK", vec![1]),
    ] {
        raw.extend(name.as_bytes());
        raw.push(0);
        raw.extend((payload.len() as u32).to_be_bytes());
        raw.extend(payload);
    }
    raw.push(0);
    let flat = STANDARD_NO_PAD.encode(&raw);
    let wrapped: Vec<String> = flat
        .as_bytes()
        .chunks(72)
        .map(|c| String::from_utf8(c.to_vec()).unwrap())
        .collect();
    let mut expected = vec![1u8, 1];
    expected.extend(wrapped.join("\n").as_bytes());
    assert!(wrapped.len() > 1, "payload must be long enough to wrap");
    assert!(wrapped[..wrapped.len() - 1].iter().all(|l| l.len() == 72));
    // Serato pads short tags to 470 bytes.
    expected.resize(470, 0);

    let m = Markers2 {
        entries: vec![
            Marker2Entry::Cue {
                index: 2,
                pos_ms: 1500,
                color: Rgb(0xCC, 0, 0),
                name: "Intro".into(),
            },
            Marker2Entry::Loop {
                index: 1,
                start_ms: 8000,
                end_ms: 12_000,
                color: Rgb(0x27, 0xAA, 0xE1),
                locked: true,
                name: "L".into(),
            },
            Marker2Entry::Color(Rgb(1, 2, 3)),
            Marker2Entry::BpmLock(true),
        ],
    };
    assert_eq!(m.encode(), expected);
    assert_eq!(Markers2::decode(&expected).unwrap(), m);
    assert_eq!(Markers2::decode(&expected).unwrap().encode(), expected);

    // BeatGrid: constant grid = count 1, terminal marker, footer.
    let mut g = vec![1u8, 0, 0, 0, 0, 1];
    g.extend(1.0f32.to_be_bytes());
    g.extend(128.0f32.to_be_bytes());
    g.push(0);
    let tag = BeatGridTag {
        segments: vec![],
        terminal: Some((1.0, 128.0)),
        footer: 0,
    };
    assert_eq!(tag.encode(), g);
    assert_eq!(BeatGridTag::decode(&g).unwrap().encode(), g);
    // Variable: non-terminal markers carry their beat counts.
    let mut v = vec![1u8, 0, 0, 0, 0, 2];
    v.extend(0.5f32.to_be_bytes());
    v.extend(8u32.to_be_bytes());
    v.extend(4.5f32.to_be_bytes());
    v.extend(150.0f32.to_be_bytes());
    v.push(0);
    let tag = BeatGridTag {
        segments: vec![GridSegment {
            pos_secs: 0.5,
            beats_to_next: 8,
        }],
        terminal: Some((4.5, 150.0)),
        footer: 0,
    };
    assert_eq!(tag.encode(), v);
    assert_eq!(BeatGridTag::decode(&v).unwrap(), tag);

    // Autotags: three NUL-terminated ASCII numbers (2 / 3 / 3 decimals).
    assert_eq!(
        Autotags {
            bpm: 120.0,
            auto_gain: 1.234,
            gain_db: -2.5
        }
        .encode(),
        b"\x01\x01120.00\x001.234\x00-2.500\x00".to_vec()
    );
}

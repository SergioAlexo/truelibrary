//! Panic-safety smoke tests (T28): the binary parsers (`export.pdb`, ANLZ `.DAT`/`.EXT`) and
//! the smart-list XML parser must return an error or a best-effort result for any input,
//! never panic, hang or allocate without bound.

use proptest::prelude::*;

use crate::db::anlz::{self, BeatEntry, CueEntry};
use crate::db::smart;
use crate::usb::anlz as usb_anlz;
use crate::usb::pdb;

fn mutated(seeds: Vec<Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
    let n = seeds.len();
    prop_oneof![
        1 => proptest::collection::vec(any::<u8>(), 0..600),
        4 => (
            0..n,
            proptest::collection::vec((any::<usize>(), any::<u8>(), 0u8..4), 0..8),
            proptest::option::of(any::<usize>()),
            proptest::collection::vec(any::<u8>(), 0..16),
        )
            .prop_map(move |(i, ops, cut, tail)| {
                let mut b = seeds[i].clone();
                for (pos, val, kind) in ops {
                    if b.is_empty() {
                        break;
                    }
                    let p = if kind == 3 {
                        b.len() - 1 - pos % b.len().min(512)
                    } else {
                        pos % b.len().min(4096)
                    };
                    let end = (p + 4).min(b.len());
                    match kind {
                        0 => b[p] = val,
                        1 | 3 => b[p..end].fill(0xFF),
                        _ => b[p..end].fill(0),
                    }
                }
                if let Some(c) = cut {
                    b.truncate(c % (b.len() + 1));
                }
                b.extend(tail);
                b
            }),
    ]
}

fn dat_seed() -> Vec<u8> {
    let beats = [
        BeatEntry {
            beat: 1,
            tempo: 12000,
            time_ms: 1000,
        },
        BeatEntry {
            beat: 2,
            tempo: 12000,
            time_ms: 1500,
        },
    ];
    let cues = [
        CueEntry {
            hot_cue: 1,
            is_loop: false,
            start_ms: 1000,
            end_ms: None,
        },
        CueEntry {
            hot_cue: 0,
            is_loop: true,
            start_ms: 9000,
            end_ms: Some(11000),
        },
    ];
    anlz::build(&beats, &cues)
}

/// A `.EXT` file with one `PCO2` section holding one `PCP2` entry that carries a comment.
fn ext_seed() -> Vec<u8> {
    fn put32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_be_bytes());
    }
    let comment: Vec<u8> = "Drop"
        .encode_utf16()
        .flat_map(|u| u.to_be_bytes())
        .collect();
    let mut e = Vec::new();
    e.extend_from_slice(b"PCP2");
    put32(&mut e, 0x10);
    put32(&mut e, (0x2c + comment.len() + 4) as u32);
    put32(&mut e, 1); // hot cue A
    put32(&mut e, 1); // 0x10: type
    put32(&mut e, 1500); // 0x14: start
    put32(&mut e, u32::MAX); // 0x18: end
    put32(&mut e, 0); // 0x1c
    put32(&mut e, 0); // 0x20
    put32(&mut e, 0); // 0x24
    put32(&mut e, comment.len() as u32); // 0x28
    e.extend_from_slice(&comment);
    e.extend_from_slice(&[3, 10, 20, 30]);
    let mut sec = Vec::new();
    sec.extend_from_slice(b"PCO2");
    put32(&mut sec, 0x14);
    put32(&mut sec, (0x14 + e.len()) as u32);
    put32(&mut sec, 1);
    sec.extend_from_slice(&1u16.to_be_bytes());
    sec.extend_from_slice(&[0, 0]);
    sec.extend_from_slice(&e);
    let mut f = Vec::new();
    f.extend_from_slice(b"PMAI");
    put32(&mut f, 0x1c);
    put32(&mut f, (0x1c + sec.len()) as u32);
    f.extend_from_slice(&[0; 0x10]);
    f.extend_from_slice(&sec);
    f
}

/// A tiny xorshift generator: deterministic page filling without generating 40 KiB of
/// values through proptest.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// A structurally plausible `export.pdb`: valid header, one data page per table, 16 rows per
/// page whose bytes are random except for the row subtype.
fn fake_pdb(seed: u64, rows_per_page: u16, corrupt_header: bool) -> Vec<u8> {
    const PAGE: usize = 4096;
    let mut rng = Rng(seed | 1);
    let tables = 9u32;
    let mut f = vec![0u8; PAGE * (1 + tables as usize)];
    f[0x04..0x08].copy_from_slice(&(PAGE as u32).to_le_bytes());
    f[0x08..0x0c].copy_from_slice(&tables.to_le_bytes());
    for t in 0..tables {
        let o = 0x1c + 16 * t as usize;
        f[o..o + 4].copy_from_slice(&t.to_le_bytes());
        f[o + 8..o + 12].copy_from_slice(&(1 + t).to_le_bytes());
        f[o + 12..o + 16].copy_from_slice(&(1 + t).to_le_bytes());
        let p = (1 + t as usize) * PAGE;
        let page = &mut f[p..p + PAGE];
        for b in page.iter_mut() {
            *b = rng.next() as u8;
        }
        page[0x08..0x0c].copy_from_slice(&t.to_le_bytes());
        page[0x0c..0x10].copy_from_slice(&(1 + t).to_le_bytes()); // next = itself
        page[0x1b] &= !0x40;
        page[0x18..0x1a].copy_from_slice(&rows_per_page.to_le_bytes());
        // Presence bits all set, offsets spread over the heap.
        for g in 0..=(rows_per_page as usize / 16) {
            let base = PAGE - g * 36;
            if base < 40 {
                break;
            }
            page[base - 4..base - 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
            for r in 0..16 {
                let off = ((rng.next() % 3000) as u16) & !1;
                page[base - 6 - 2 * r..base - 4 - 2 * r].copy_from_slice(&off.to_le_bytes());
                if let Some(row) =
                    page.get_mut(0x28 + usize::from(off)..0x28 + usize::from(off) + 2)
                {
                    let sub = [0x24u16, 0x60, 0x64, 0x80, 0x84][(rng.next() % 5) as usize];
                    row.copy_from_slice(&sub.to_le_bytes());
                }
            }
        }
    }
    if corrupt_header {
        let n = f.len().min(0x1c + 16 * 9);
        for b in &mut f[8..n] {
            if rng.next().is_multiple_of(5) {
                *b = rng.next() as u8;
            }
        }
    }
    f
}

#[test]
fn fake_pdb_reaches_the_row_decoders() {
    let parsed = pdb::parse(&fake_pdb(7, 16, false)).expect("valid header");
    assert!(
        parsed.tracks.len() + parsed.skipped_rows > 0,
        "the generator must produce rows that reach track_row"
    );
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 300, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn anlz_dat_and_ext_never_panic(bytes in mutated(vec![dat_seed(), ext_seed()])) {
        let _ = anlz::parse(&bytes);
        let _ = usb_anlz::parse_pco2(&bytes);
        let _ = usb_anlz::active_loop_starts(&bytes);
    }

    #[test]
    fn export_pdb_never_panics(seed in any::<u64>(), rows in 0u16..40, corrupt in any::<bool>()) {
        let pdb_bytes = fake_pdb(seed, rows, corrupt);
        let _ = pdb::parse(&pdb_bytes);
    }

    #[test]
    fn short_or_truncated_pdb_never_panics(seed in any::<u64>(), cut in 0usize..45_056) {
        let mut b = fake_pdb(seed, 16, false);
        b.truncate(cut);
        let _ = pdb::parse(&b);
    }

    #[test]
    fn smart_list_xml_never_panics(s in "\\PC{0,200}", cut in 0usize..400) {
        let _ = smart::parse(&s);
        let valid = r#"<NODE Id="1" LogicalOperator="1" AutomaticUpdate="0"><CONDITION PropertyName="bpm" Operator="3" ValueUnit="" ValueLeft="120" ValueRight=""/></NODE>"#;
        let mut end = cut.min(valid.len());
        while !valid.is_char_boundary(end) {
            end -= 1;
        }
        if let Ok(list) = smart::parse(&valid[..end]) {
            let _ = smart::to_rule_set(&list);
        }
    }
}

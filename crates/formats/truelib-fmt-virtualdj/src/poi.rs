//! `<Poi>` elements: beat grid anchors, hot/memory cues, saved loops and automix points.
//!
//! Units (see `docs/formats/virtualdj.md`): `Pos` and `Size` are seconds, `Num` is 1-based
//! (`Num="1"` is hot cue slot 0), a cue without a positive `Num` is a memory cue, and the
//! automix points `fadeStart`/`fadeEnd` together are an `Outro` section.

use std::collections::BTreeSet;

use truelib_model::{BeatGrid, Cue, CueKind, GridMarker, Ms, Rgb};

use crate::conv::{fmt_color, fmt_f64, fmt_secs, parse_color, pf, TimeMap};
use crate::xml::{Element, XNode};

/// Highest hot cue number accepted (`Num` 1..=128).
pub const MAX_HOT: u8 = 128;

/// What [`parse_pois`] found in a `<Song>`.
#[derive(Debug, Default)]
pub struct Pois {
    /// Cues, loops and outro sections (unsorted).
    pub cues: Vec<Cue>,
    /// Beat grid, if any anchor had a usable tempo.
    pub grid: Option<BeatGrid>,
    /// Indices into `song.children` of the `Poi` elements that became cues.
    pub cue_idx: Vec<usize>,
    /// Indices of the `Poi` elements that became grid markers.
    pub grid_idx: Vec<usize>,
    /// Problems worth reporting.
    pub warnings: Vec<String>,
}

fn type_of(poi: &Element) -> String {
    poi.attr("Type").unwrap_or("").trim().to_ascii_lowercase()
}

/// Reads every `Poi` child of `song`. `scan_bpm` is the track's BPM (from `Scan/@Bpm`), used
/// for grid anchors without their own `Bpm`.
pub fn parse_pois(song: &Element, tm: &TimeMap, scan_bpm: Option<f64>) -> Pois {
    let mut out = Pois::default();
    let mut used_slots = BTreeSet::new();
    let mut markers: Vec<(f64, GridMarker, usize)> = Vec::new();
    let mut fade: [Option<(f64, usize)>; 2] = [None, None];
    for (i, c) in song.children.iter().enumerate() {
        let XNode::Element(poi) = c else { continue };
        if poi.name != "Poi" {
            continue;
        }
        let Some(pos) = poi.attr("Pos").and_then(pf).filter(|p| *p >= 0.0) else {
            continue;
        };
        match type_of(poi).as_str() {
            "beatgrid" => {
                let bpm = poi
                    .attr("Bpm")
                    .and_then(pf)
                    .filter(|b| *b > 0.0)
                    .map(|spb| 60.0 / spb)
                    .or(scan_bpm);
                if let Some(bpm) = bpm.filter(|b| b.is_finite() && *b > 0.0) {
                    markers.push((pos, GridMarker::new(tm.canon(pos), bpm, 1), i));
                }
            }
            "automix" => match poi.attr("Point") {
                Some("fadeStart") if fade[0].is_none() => fade[0] = Some((pos, i)),
                Some("fadeEnd") if fade[1].is_none() => fade[1] = Some((pos, i)),
                _ => {}
            },
            "" | "cue" | "loop" => {
                let size = poi.attr("Size").and_then(pf);
                let is_loop = type_of(poi) == "loop" || (size.is_some() && type_of(poi).is_empty());
                let mut cue = Cue::new(CueKind::Cue, tm.canon(pos));
                if is_loop {
                    match size.filter(|s| *s > 0.0) {
                        Some(s) => {
                            cue.kind = CueKind::Loop;
                            cue.end = Some(tm.canon(pos + s));
                        }
                        None => continue,
                    }
                }
                cue.name = poi
                    .attr("Name")
                    .filter(|n| !n.is_empty())
                    .map(str::to_string);
                cue.color = poi.attr("Color").and_then(parse_color);
                if let Some(num) = poi
                    .attr("Num")
                    .and_then(pf)
                    .filter(|n| n.fract() == 0.0 && *n >= 1.0)
                {
                    let slot = num - 1.0;
                    if slot < f64::from(MAX_HOT) && used_slots.insert(slot as u8) {
                        cue.slot = Some(slot as u8);
                    } else {
                        out.warnings.push(format!(
                            "cue Num {num} at {pos}s is duplicated or above {MAX_HOT}; read as memory cue"
                        ));
                    }
                }
                out.cues.push(cue);
                out.cue_idx.push(i);
            }
            _ => {}
        }
    }
    if let (Some((s, si)), Some((e, ei))) = (fade[0], fade[1]) {
        if e > s {
            let mut cue = Cue::new(CueKind::Outro, tm.canon(s));
            cue.end = Some(tm.canon(e));
            out.cues.push(cue);
            out.cue_idx.extend([si, ei]);
        }
    }
    markers.sort_by(|a, b| a.0.total_cmp(&b.0));
    markers.dedup_by(|b, a| (b.0 - a.0).abs() < 0.0005);
    if !markers.is_empty() {
        out.grid_idx = markers.iter().map(|m| m.2).collect();
        out.grid = Some(BeatGrid {
            markers: markers.into_iter().map(|m| m.1).collect(),
        });
    }
    out
}

fn sort_key(c: &Cue) -> (bool, Option<u8>, f64) {
    (c.slot.is_none(), c.slot, c.start.0)
}

/// Cues of the kinds VirtualDJ stores, ordered hot cues by slot, then memory cues by start.
pub fn storable_sorted(cues: &[Cue]) -> Vec<&Cue> {
    let mut v: Vec<&Cue> = cues
        .iter()
        .filter(|c| matches!(c.kind, CueKind::Cue | CueKind::Loop | CueKind::Outro))
        .filter(|c| c.kind != CueKind::Loop || c.end.is_some())
        .filter(|c| c.kind != CueKind::Outro || c.end.is_some())
        .collect();
    v.sort_by(|a, b| {
        let (x, y) = (sort_key(a), sort_key(b));
        (x.0, x.1).cmp(&(y.0, y.1)).then(x.2.total_cmp(&y.2))
    });
    v
}

fn near(a: Ms, b: Ms) -> bool {
    a.approx_eq(b, 0.5)
}

/// True if both cue lists hold the same storable cues (names, colours, slots, positions).
pub fn cues_match(a: &[Cue], b: &[Cue]) -> bool {
    let (a, b) = (storable_sorted(a), storable_sorted(b));
    a.len() == b.len()
        && a.iter().zip(&b).all(|(x, y)| {
            x.kind == y.kind
                && near(x.start, y.start)
                && match (x.end, y.end) {
                    (Some(p), Some(q)) => near(p, q),
                    (None, None) => true,
                    _ => false,
                }
                && x.slot == y.slot
                && x.name == y.name
                && x.color == y.color
        })
}

/// True if two grids have the same markers (1 ms, 0.001 BPM).
pub fn grids_match(a: &BeatGrid, b: &BeatGrid) -> bool {
    a.markers.len() == b.markers.len()
        && a.markers.iter().zip(&b.markers).all(|(x, y)| {
            x.pos.approx_eq(y.pos, 1.0)
                && (x.bpm - y.bpm).abs() <= 0.001
                && x.beat_in_bar == y.beat_in_bar
        })
}

fn poi(pos: f64) -> Element {
    Element::new("Poi").with_attr("Pos", fmt_secs(pos))
}

/// `Poi` elements for the storable cues in `cues`.
pub fn cue_elements(cues: &[&Cue], tm: &TimeMap) -> Vec<Element> {
    let mut out = Vec::new();
    for c in cues {
        let start = tm.native_secs(c.start);
        if c.kind == CueKind::Outro {
            let end = tm.native_secs(c.end.unwrap_or(c.start));
            out.push(
                poi(start)
                    .with_attr("Type", "automix")
                    .with_attr("Point", "fadeStart"),
            );
            out.push(
                poi(end)
                    .with_attr("Type", "automix")
                    .with_attr("Point", "fadeEnd"),
            );
            continue;
        }
        let mut e = Element::new("Poi");
        if let Some(n) = c.name.as_deref().filter(|n| !n.is_empty()) {
            e.set_attr("Name", n);
        }
        e.set_attr("Pos", fmt_secs(start));
        if c.kind == CueKind::Loop {
            let end = tm.native_secs(c.end.unwrap_or(c.start));
            e.set_attr("Size", fmt_secs((end - start).max(0.0)));
        }
        if let Some(s) = c.slot {
            e.set_attr("Num", (u32::from(s) + 1).to_string());
        }
        if let Some(col) = c.color {
            e.set_attr("Color", fmt_color(Rgb(col.0, col.1, col.2)));
        }
        e.set_attr(
            "Type",
            if c.kind == CueKind::Loop {
                "loop"
            } else {
                "cue"
            },
        );
        out.push(e);
    }
    out
}

/// `Poi` beatgrid elements for a constant grid (one anchor). The anchor carries its own
/// `Bpm` (seconds per beat) only when `scan_bpm` is missing or differs.
pub fn grid_elements(marker: &GridMarker, tm: &TimeMap, scan_bpm: Option<f64>) -> Vec<Element> {
    let mut e = poi(tm.native_secs(marker.pos)).with_attr("Type", "beatgrid");
    let same = scan_bpm.is_some_and(|b| (b - marker.bpm).abs() <= 1e-4);
    if !same {
        e.set_attr("Bpm", fmt_f64(60.0 / marker.bpm));
    }
    vec![e]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use truelib_timing::ProbeCache;

    fn tm() -> TimeMap {
        TimeMap::new(&ProbeCache::new(), Path::new("/nonexistent/x.wav"))
    }

    fn song(pois: Vec<Element>) -> Element {
        let mut s = Element::new("Song");
        s.children = pois.into_iter().map(XNode::Element).collect();
        s
    }

    #[test]
    fn parses_cues_loops_grid_and_fade_pair() {
        let s = song(vec![
            Element::new("Poi")
                .with_attr("Pos", "0.5")
                .with_attr("Type", "beatgrid"),
            Element::new("Poi")
                .with_attr("Pos", "1.0")
                .with_attr("Num", "2")
                .with_attr("Name", "A")
                .with_attr("Type", "cue"),
            Element::new("Poi").with_attr("Pos", "2.0"),
            Element::new("Poi")
                .with_attr("Pos", "3.0")
                .with_attr("Size", "2.0")
                .with_attr("Num", "2"),
            Element::new("Poi")
                .with_attr("Pos", "10")
                .with_attr("Type", "automix")
                .with_attr("Point", "fadeStart"),
            Element::new("Poi")
                .with_attr("Pos", "12")
                .with_attr("Type", "automix")
                .with_attr("Point", "fadeEnd"),
            Element::new("Poi")
                .with_attr("Pos", "5")
                .with_attr("Type", "remix"),
        ]);
        let p = parse_pois(&s, &tm(), Some(120.0));
        assert_eq!(p.cues.len(), 4);
        assert_eq!(p.cues[0].slot, Some(1));
        assert_eq!(p.cues[1].slot, None);
        // duplicate Num 2 becomes a memory loop
        assert_eq!(p.cues[2].kind, CueKind::Loop);
        assert_eq!(p.cues[2].slot, None);
        assert_eq!(p.cues[2].end, Some(Ms(5000.0)));
        assert_eq!(p.cues[3].kind, CueKind::Outro);
        assert_eq!(p.cue_idx.len(), 5);
        assert_eq!(p.grid.unwrap().markers[0].bpm, 120.0);
        assert_eq!(p.warnings.len(), 1);
    }

    #[test]
    fn writes_what_it_reads() {
        let mut c = Cue::new(CueKind::Loop, Ms(1500.0));
        c.end = Some(Ms(3500.0));
        c.slot = Some(4);
        c.name = Some("L".into());
        c.color = Some(Rgb(1, 2, 3));
        let els = cue_elements(&[&c], &tm());
        let p = parse_pois(&song(els), &tm(), None);
        assert!(cues_match(&p.cues, &[c]));
    }
}

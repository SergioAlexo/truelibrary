//! Maps one `otrk` (plus the tags inside its audio file) to a model [`Track`].

use std::path::Path;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use truelib_core::TimingFrame;
use truelib_model::{
    BeatGrid, Codec, Cue, CueKind, FormatId, GridMarker, Key, Ms, Rgb, Track, TrackColor,
};
use truelib_timing::{to_canonical, AudioProbe, ProbeCache};

use crate::db::DbTrack;
use crate::dbwrite::codec_from_type;
use crate::geob::{Autotags, BeatGridTag, LegacyMarkers, Marker2Entry, Markers2};
use crate::palette::displayed_track_color;
use crate::tags::{read_raw_tags, RawTags};

/// Extras key: `otrk` fields without a model field, `[{"tag","b64"}]`.
pub const X_UNMAPPED: &str = "serato.otrk_unmapped";
/// Extras key: `Markers2` entries this crate does not interpret, `[{"name","b64"}]`.
pub const X_M2_UNKNOWN: &str = "serato.markers2_unknown";
/// Extras key: `Autotags` values `{bpm, auto_gain, gain_db}`.
pub const X_AUTOTAGS: &str = "serato.autotags";
/// Extras key: BPM lock flag from `Markers2`.
pub const X_BPMLOCK: &str = "serato.bpmlock";
/// Extras key: the `Markers2` track colour when it differs from the database colour.
pub const X_M2_COLOR: &str = "serato.markers2_color";
/// Extras key: set when cues came from the legacy `Markers_` tag.
pub const X_LEGACY: &str = "serato.cues_from_legacy_markers";

/// How one track's positions map to the canonical timeline.
pub struct TimeMap {
    frame: TimingFrame,
    probe: Option<Arc<AudioProbe>>,
}

impl TimeMap {
    /// Resolves the frame for `path`; positions pass through unchanged when the file is
    /// missing or cannot be probed (`ok()` says which).
    pub fn new(cache: &ProbeCache, path: &Path) -> TimeMap {
        if !path.is_file() {
            return TimeMap {
                frame: TimingFrame::Gapless,
                probe: None,
            };
        }
        let r = cache.resolve(&FormatId::SERATO, path);
        let probe = r.warning.is_none().then_some(r.probe);
        TimeMap {
            frame: r.frame,
            probe,
        }
    }

    /// `true` if positions are really converted.
    pub fn ok(&self) -> bool {
        self.probe.is_some()
    }

    /// Native milliseconds to canonical.
    pub fn canon_ms(&self, ms: f64) -> Ms {
        match &self.probe {
            Some(p) => to_canonical(ms, &self.frame, p),
            None => Ms(ms),
        }
    }
}

fn s(v: &str) -> Option<String> {
    // Kept as stored, so that what was written reads back the same; blank text is no value.
    (!v.trim().is_empty()).then(|| v.to_string())
}

/// Stores `v` in `slot`; `Some(())` marks the field as consumed.
fn put<T>(slot: &mut T, v: T) -> Option<()> {
    *slot = v;
    Some(())
}

fn leading_number(t: &str) -> Option<f64> {
    let end = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    t[..end].parse::<f64>().ok().filter(|v| v.is_finite())
}

/// `"05:30.12"` / `"1:05:30"` to milliseconds.
pub fn parse_length_ms(t: &str) -> Option<f64> {
    let mut secs = 0.0;
    for part in t.trim().split(':') {
        secs = secs * 60.0 + part.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
    }
    (secs > 0.0).then_some(secs * 1000.0)
}

fn unmapped_json(fields: &[(String, Vec<u8>)]) -> Value {
    Value::Array(
        fields
            .iter()
            .map(|(t, d)| json!({"tag": t, "b64": STANDARD.encode(d)}))
            .collect(),
    )
}

/// Builds the track from the database fields (no audio access).
pub fn track_from_db(t: &DbTrack, path: std::path::PathBuf) -> Track {
    let mut tr = Track::default();
    tr.location.path = path;
    tr.location.original = t.path.clone();
    let mut unmapped: Vec<(String, Vec<u8>)> = Vec::new();
    for (tag, data) in &t.fields {
        let f = crate::tlv::Field {
            tag: [
                tag.as_bytes()[0],
                tag.as_bytes()[1],
                tag.as_bytes()[2],
                tag.as_bytes()[3],
            ],
            data,
        };
        // `Some(())` = consumed by a model field.
        let used: Option<()> = match tag.as_str() {
            "pfil" => Some(()),
            "tsng" => put(&mut tr.tags.title, s(&f.text())),
            "tart" => put(&mut tr.tags.artist, s(&f.text())),
            "talb" => put(&mut tr.tags.album, s(&f.text())),
            "tgen" => put(&mut tr.tags.genre, s(&f.text())),
            "tcom" => put(&mut tr.tags.comment, s(&f.text())),
            "tlbl" => put(&mut tr.tags.label, s(&f.text())),
            "tgrp" => put(&mut tr.tags.grouping, s(&f.text())),
            "tcmp" => put(&mut tr.tags.composer, s(&f.text())),
            "ttyr" => leading_number(f.text().trim())
                .filter(|y| *y >= 1.0)
                .map(|y| tr.tags.year = Some(y as i32)),
            "tbpm" => leading_number(&f.text())
                .filter(|b| *b > 0.0)
                .map(|b| tr.bpm = Some(b)),
            "tkey" => Key::parse(f.text().trim()).ok().map(|k| tr.key = Some(k)),
            "tlen" => parse_length_ms(&f.text()).map(|ms| tr.file.duration_ms = Some(Ms(ms))),
            "tbit" => leading_number(&f.text()).map(|b| tr.file.bitrate = Some(b as u32)),
            "tsmp" => leading_number(&f.text()).map(|v| {
                // "44.1k" / "44100"
                let hz = if v < 1000.0 { v * 1000.0 } else { v };
                tr.file.sample_rate = Some(hz.round() as u32);
            }),
            "ttyp" => s(&f.text()).map(|e| tr.file.codec = Some(codec_from_type(&e))),
            "uadd" => f
                .u32()
                .and_then(|v| chrono::DateTime::from_timestamp(i64::from(v), 0))
                .map(|d| tr.date_added = Some(d)),
            "ulbl" => f.u32().and_then(|v| {
                // 0 and 0xFFFFFFFF both mean "no colour".
                (v != 0 && v != u32::MAX).then(|| {
                    tr.color = Some(TrackColor {
                        rgb: displayed_track_color(Rgb::from_u32(v)),
                        name: None,
                    });
                })
            }),
            _ => None,
        };
        if used.is_none() {
            unmapped.push((tag.clone(), data.clone()));
        }
    }
    if tr.file.codec.is_none() {
        if let Some(ext) = tr.location.path.extension().and_then(|e| e.to_str()) {
            tr.file.codec = Some(Codec::from_extension(ext));
        }
    }
    // `tadd` is the text form of `uadd`; keep it only when `uadd` is absent.
    if tr.date_added.is_none() {
        if let Some((_, d)) = unmapped.iter().find(|(t, _)| t == "tadd") {
            let txt = crate::tlv::decode_utf16be(d);
            if let Some(dt) = txt
                .trim()
                .parse::<i64>()
                .ok()
                .and_then(|v| chrono::DateTime::from_timestamp(v, 0))
            {
                tr.date_added = Some(dt);
            }
        }
    }
    if !unmapped.is_empty() {
        tr.extras
            .insert(X_UNMAPPED.into(), unmapped_json(&unmapped));
    }
    tr
}

/// Reads the audio file's Serato tags into `tr` (cues, grid, colour, BPM fallback).
/// Warnings are appended to `warnings`.
pub fn apply_audio_tags(tr: &mut Track, cache: &ProbeCache, warnings: &mut Vec<String>) {
    let path = tr.location.path.clone();
    if !path.is_file() {
        return;
    }
    let raw = match read_raw_tags(&path) {
        Ok(r) => r,
        Err(e) => {
            warnings.push(format!("{}: cannot read tags: {e}", path.display()));
            return;
        }
    };
    if raw.is_empty() {
        return;
    }
    let tm = TimeMap::new(cache, &path);
    if !tm.ok() {
        warnings.push(format!(
            "{}: audio could not be probed; tag positions used as stored",
            path.display()
        ));
    }
    apply_raw(tr, &raw, &tm, &path, warnings);
}

/// Applies already-extracted payloads (also used by tests).
pub fn apply_raw(tr: &mut Track, raw: &RawTags, tm: &TimeMap, path: &Path, w: &mut Vec<String>) {
    let name = path.display();
    let mut got_cues = false;
    if let Some(d) = &raw.markers2 {
        match Markers2::decode(d) {
            Ok(m) => {
                got_cues = true;
                apply_markers2(tr, &m, tm);
            }
            Err(e) => w.push(format!("{name}: Markers2: {e}")),
        }
    }
    if !got_cues {
        if let Some(d) = &raw.markers_legacy {
            match LegacyMarkers::decode(d) {
                Ok(m) => {
                    apply_legacy(tr, &m, tm);
                    w.push(format!(
                        "{name}: cues read from the legacy Markers_ tag (best effort)"
                    ));
                }
                Err(e) => w.push(format!("{name}: Markers_: {e}")),
            }
        }
    }
    if let Some(d) = &raw.beatgrid {
        match BeatGridTag::decode(d) {
            Ok(g) => {
                let (grid, warn) = grid_from_tag(&g, tm);
                tr.grid = grid;
                if let Some(m) = warn {
                    w.push(format!("{name}: BeatGrid: {m}"));
                }
            }
            Err(e) => w.push(format!("{name}: BeatGrid: {e}")),
        }
    }
    if let Some(d) = &raw.autotags {
        match Autotags::decode(d) {
            Ok(a) => {
                if tr.bpm.is_none() && a.bpm > 0.0 {
                    tr.bpm = Some(a.bpm);
                }
                tr.extras.insert(
                    X_AUTOTAGS.into(),
                    json!({"bpm": a.bpm, "auto_gain": a.auto_gain, "gain_db": a.gain_db}),
                );
            }
            Err(e) => w.push(format!("{name}: Autotags: {e}")),
        }
    }
    if tr.bpm.is_none() {
        // A grid without a database BPM: use its first tempo.
        tr.bpm = tr
            .grid
            .as_ref()
            .and_then(|g| g.markers.first())
            .map(|m| m.bpm);
    }
}

fn opt_name(n: &str) -> Option<String> {
    s(n)
}

fn apply_markers2(tr: &mut Track, m: &Markers2, tm: &TimeMap) {
    let mut unknown: Vec<(String, Vec<u8>)> = Vec::new();
    for e in &m.entries {
        match e {
            Marker2Entry::Cue {
                index,
                pos_ms,
                color,
                name,
            } => {
                let mut c = Cue::new(CueKind::Cue, tm.canon_ms(f64::from(*pos_ms)));
                c.slot = Some(*index);
                c.color = Some(*color);
                c.name = opt_name(name);
                tr.cues.push(c);
            }
            Marker2Entry::Loop {
                index,
                start_ms,
                end_ms,
                color,
                locked,
                name,
            } => {
                let mut c = Cue::new(CueKind::Loop, tm.canon_ms(f64::from(*start_ms)));
                c.end = Some(tm.canon_ms(f64::from(*end_ms)));
                c.slot = Some(*index);
                c.color = Some(*color);
                c.locked = *locked;
                c.name = opt_name(name);
                tr.cues.push(c);
            }
            Marker2Entry::Color(c) => {
                let shown = displayed_track_color(*c);
                match &tr.color {
                    None => {
                        tr.color = Some(TrackColor {
                            rgb: shown,
                            name: None,
                        })
                    }
                    Some(db) if db.rgb != shown => {
                        tr.extras
                            .insert(X_M2_COLOR.into(), Value::String(c.to_hex()));
                    }
                    Some(_) => {}
                }
            }
            Marker2Entry::BpmLock(b) => {
                tr.extras.insert(X_BPMLOCK.into(), Value::Bool(*b));
            }
            Marker2Entry::Unknown { name, data } => unknown.push((name.clone(), data.clone())),
        }
    }
    if !unknown.is_empty() {
        tr.extras.insert(
            X_M2_UNKNOWN.into(),
            Value::Array(
                unknown
                    .iter()
                    .map(|(n, d)| json!({"name": n, "b64": STANDARD.encode(d)}))
                    .collect(),
            ),
        );
    }
}

fn apply_legacy(tr: &mut Track, m: &LegacyMarkers, tm: &TimeMap) {
    for (i, e) in m.entries.iter().enumerate() {
        let Some(start) = e.start_ms else { continue };
        let slot = u8::try_from(i).ok();
        match (e.kind, e.end_ms) {
            (3, Some(end)) => {
                let mut c = Cue::new(CueKind::Loop, tm.canon_ms(f64::from(start)));
                c.end = Some(tm.canon_ms(f64::from(end)));
                c.slot = slot;
                c.color = Some(e.color);
                c.locked = e.locked;
                tr.cues.push(c);
            }
            (1, _) => {
                let mut c = Cue::new(CueKind::Cue, tm.canon_ms(f64::from(start)));
                c.slot = slot;
                c.color = Some(e.color);
                tr.cues.push(c);
            }
            _ => {}
        }
    }
    if tr.color.is_none() {
        if let Some(c) = m.track_color {
            tr.color = Some(TrackColor {
                rgb: displayed_track_color(c),
                name: None,
            });
        }
    }
    tr.extras.insert(X_LEGACY.into(), Value::Bool(true));
}

/// Beat grid tag to model grid. The second value is a warning if markers were skipped.
pub fn grid_from_tag(g: &BeatGridTag, tm: &TimeMap) -> (Option<BeatGrid>, Option<String>) {
    let mut markers: Vec<GridMarker> = Vec::new();
    let mut skipped = 0usize;
    let mut phase = 0u64;
    let n = g.segments.len();
    for (i, seg) in g.segments.iter().enumerate() {
        let next_pos = g
            .segments
            .get(i + 1)
            .map(|s| s.pos_secs)
            .or(g.terminal.map(|t| t.0));
        let pos = f64::from(seg.pos_secs);
        let bpm = next_pos.and_then(|np| {
            let dt = f64::from(np) - pos;
            (dt > 0.0 && seg.beats_to_next > 0).then(|| 60.0 * f64::from(seg.beats_to_next) / dt)
        });
        match bpm.filter(|b| b.is_finite() && *b > 0.0) {
            Some(bpm) => markers.push(GridMarker::new(
                tm.canon_ms(pos * 1000.0),
                bpm,
                (phase % 4) as u8 + 1,
            )),
            None => skipped += 1,
        }
        phase += u64::from(seg.beats_to_next);
        let _ = n;
    }
    if let Some((pos, bpm)) = g.terminal {
        if bpm.is_finite() && bpm > 0.0 {
            markers.push(GridMarker::new(
                tm.canon_ms(f64::from(pos) * 1000.0),
                f64::from(bpm),
                (phase % 4) as u8 + 1,
            ));
        } else {
            skipped += 1;
        }
    }
    // Strictly increasing positions are a model invariant.
    let before = markers.len();
    let mut last = f64::NEG_INFINITY;
    markers.retain(|m| {
        let keep = m.pos.0 > last;
        if keep {
            last = m.pos.0;
        }
        keep
    });
    skipped += before - markers.len();
    let warn = (skipped > 0).then(|| format!("{skipped} unusable grid marker(s) skipped"));
    if markers.is_empty() {
        (None, warn)
    } else {
        (Some(BeatGrid { markers }), warn)
    }
}

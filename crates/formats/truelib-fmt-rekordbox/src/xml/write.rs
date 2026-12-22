//! rekordbox XML writer: [`Library`] to XML (fresh file or upsert into an existing one).

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;
use truelib_core::model::{Codec, Cue, CueKind, Library, Node, Track, TrackId};
use truelib_core::{
    io::atomic_write, CuePolicy, Location, LossKind, TruelibError, WriteMode, WriteOptions,
    WriteReport,
};
use truelib_paths::{rekordbox, CanonicalPath};
use truelib_timing::{from_canonical, ProbeCache};

use super::dom::{self, Elem, XNode};
use super::read::{from_value, keys, Timing, ID, NODE_ATTRS, TRACK_ATTRS};
use crate::common::{
    fmt_decimal, key_to_tonality, kind_for_codec, stars_to_rating, HOT_CUE_COLORS, TRACK_COLORS,
};

/// Highest hot cue slot rekordbox XML can hold (`H`).
const MAX_SLOT: u8 = 7;

/// The file a [`Location`] designates (`rekordbox.xml` inside a directory).
pub(crate) fn target_path(loc: &Location) -> PathBuf {
    if loc.path.is_dir() {
        loc.path.join("rekordbox.xml")
    } else {
        loc.path.clone()
    }
}

/// What the writer needs to know about one model track.
struct Prepared<'a> {
    track: &'a Track,
    location: String,
    timing: Timing,
}

struct Writer<'a> {
    lib: &'a Library,
    opts: &'a WriteOptions,
    report: WriteReport,
}

pub(crate) fn write_library(
    lib: &Library,
    loc: &Location,
    opts: &WriteOptions,
) -> Result<WriteReport, TruelibError> {
    let path = target_path(loc);
    let mut w = Writer {
        lib,
        opts,
        report: WriteReport::default(),
    };
    let existing = match opts.mode {
        WriteMode::Create => None,
        WriteMode::Upsert | WriteMode::Replace if path.is_file() => {
            let bytes = std::fs::read(&path)?;
            let text = String::from_utf8_lossy(&bytes);
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let root = dom::parse(text).map_err(|msg| TruelibError::Parse {
                format: ID,
                file: Some(path.clone()),
                line: None,
                msg,
            })?;
            if root.name != "DJ_PLAYLISTS" {
                return Err(TruelibError::Parse {
                    format: ID,
                    file: Some(path.clone()),
                    line: None,
                    msg: format!("root element is <{}>, expected <DJ_PLAYLISTS>", root.name),
                });
            }
            let version = root.attr("Version").unwrap_or("");
            if !version.starts_with("1.") {
                return Err(TruelibError::UnsupportedVersion {
                    format: ID,
                    found: version.to_string(),
                    supported: "1.x (1.0.0)".to_string(),
                });
            }
            Some(root)
        }
        _ => None,
    };
    let root = w.build(existing);
    if !opts.dry_run {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let bytes = dom::serialize(&root)?;
        atomic_write(&path, bytes)?;
        w.report.files_written.push(path.clone());
    }
    w.report.notes.push(
        "Import in rekordbox: Preferences > Advanced > Database > rekordbox xml > Imported \
         Library, pick this file, then open the 'rekordbox xml' node in the browser tree and \
         import the tracks or playlists you want."
            .to_string(),
    );
    Ok(w.report)
}

/// Hands out unique numeric TrackIDs.
#[derive(Default)]
struct IdAlloc {
    max: u64,
    used: std::collections::HashSet<String>,
}

impl IdAlloc {
    fn note_max(&mut self, id: &str) {
        if let Ok(n) = id.parse::<u64>() {
            self.max = self.max.max(n);
        }
    }

    /// Marks an id found in the existing file as taken.
    fn reserve(&mut self, id: &str) {
        self.note_max(id);
        self.used.insert(id.to_string());
    }

    /// The preferred id if it is a free positive number, otherwise a fresh one.
    fn take(&mut self, preferred: Option<&str>) -> String {
        if let Some(p) = preferred {
            if p.parse::<u64>().is_ok_and(|n| n > 0) && self.used.insert(p.to_string()) {
                return p.to_string();
            }
        }
        loop {
            self.max += 1;
            let id = self.max.to_string();
            if self.used.insert(id.clone()) {
                return id;
            }
        }
    }
}

impl<'a> Writer<'a> {
    fn build(&mut self, existing: Option<Elem>) -> Elem {
        let cache = ProbeCache::new();
        let prepared = self.prepare(&cache);
        let upsert = existing.is_some();
        let mut root =
            existing.unwrap_or_else(|| Elem::new("DJ_PLAYLISTS").with_attr("Version", "1.0.0"));
        if !upsert {
            let mut product = Elem::new("PRODUCT");
            product.set_attr("Name", "TrueLibrary");
            product.set_attr("Version", env!("CARGO_PKG_VERSION"));
            product.set_attr("Company", "TrueLibrary");
            root.push(product);
        }
        if root.first("COLLECTION").is_none() {
            root.push(Elem::new("COLLECTION"));
        }
        let ids = self.write_collection(&mut root, &prepared, upsert);
        if root.first("PLAYLISTS").is_none() {
            root.push(Elem::new("PLAYLISTS"));
        }
        self.write_playlists(&mut root, &ids, upsert);
        if !upsert {
            if let Some(Value::Array(extra)) = self.lib.extras.get(keys::ROOT_CHILDREN) {
                for e in extra.iter().filter_map(from_value) {
                    root.push(e);
                }
            }
        }
        root
    }

    /// Resolves paths and timing for every track; `None` entries are skipped tracks.
    fn prepare(&mut self, cache: &ProbeCache) -> Vec<Option<Prepared<'a>>> {
        let lib: &'a Library = self.lib;
        let mut out = Vec::with_capacity(lib.tracks.len());
        for (i, t) in lib.tracks.iter().enumerate() {
            let id = Some(TrackId(i as u32));
            let Ok(cp) = CanonicalPath::from_path(&t.location.path) else {
                self.report.push_loss(
                    id,
                    None,
                    LossKind::TrackSkipped("path is not absolute".into()),
                    format!(
                        "{}: cannot be written to rekordbox XML",
                        t.location.path.display()
                    ),
                );
                out.push(None);
                continue;
            };
            let (timing, warning) = Timing::resolve(cache, &t.location.path);
            if let Some(w) = warning {
                self.report
                    .push_loss(id, None, LossKind::FieldUnsupported("timing".into()), w);
            }
            out.push(Some(Prepared {
                track: t,
                location: rekordbox::encode(&cp),
                timing,
            }));
        }
        out
    }

    /// Writes/updates the collection; returns the TrackID string per model track.
    fn write_collection(
        &mut self,
        root: &mut Elem,
        prepared: &[Option<Prepared<'_>>],
        upsert: bool,
    ) -> Vec<Option<String>> {
        let replace = self.opts.mode == WriteMode::Replace;
        let col = root
            .first_mut("COLLECTION")
            .expect("COLLECTION was inserted by build()"); // invariant: build() adds it
                                                           // Index existing tracks by canonical location and find the highest numeric TrackID.
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut ids_alloc = IdAlloc::default();
        if upsert {
            for (pos, c) in col.children.iter().enumerate() {
                let XNode::Elem(e) = c else { continue };
                if e.name != "TRACK" {
                    continue;
                }
                if let Some(id) = e.attr("TrackID") {
                    ids_alloc.reserve(id);
                }
                if let Some(cp) = e.attr("Location").and_then(|l| rekordbox::decode(l).ok()) {
                    index.entry(cp.match_key()).or_insert(pos);
                }
            }
        } else {
            // Fresh file: honour numeric rekordbox-xml ids from the source when unique, and
            // start new ids above all of them.
            for p in prepared.iter().flatten() {
                if let Some(id) = p.track.source_ids.get(&ID) {
                    ids_alloc.note_max(id);
                }
            }
        }

        let mut ids: Vec<Option<String>> = vec![None; prepared.len()];
        let mut matched_positions: std::collections::HashSet<usize> = Default::default();
        let mut new_tracks: Vec<Elem> = Vec::new();
        for (i, p) in prepared.iter().enumerate() {
            let Some(p) = p else { continue };
            let key = CanonicalPath::from_path(&p.track.location.path)
                .map(|c| c.match_key())
                .unwrap_or_default();
            if let Some(&pos) = index.get(&key) {
                matched_positions.insert(pos);
                if let Some(XNode::Elem(e)) = col.children.get_mut(pos) {
                    let id = match e.attr("TrackID").filter(|s| !s.is_empty()) {
                        Some(id) => id.to_string(),
                        None => {
                            let id = ids_alloc.take(None);
                            e.set_attr("TrackID", id.clone());
                            id
                        }
                    };
                    self.update_track(e, p, TrackId(i as u32), false);
                    ids[i] = Some(id);
                    self.report.tracks_written += 1;
                }
                continue;
            }
            let preferred = if upsert {
                None
            } else {
                p.track.source_ids.get(&ID).map(String::as_str)
            };
            let id = ids_alloc.take(preferred);
            let mut e = Elem::new("TRACK");
            e.set_attr("TrackID", id.clone());
            self.update_track(&mut e, p, TrackId(i as u32), true);
            new_tracks.push(e);
            ids[i] = Some(id);
            self.report.tracks_written += 1;
        }
        if replace {
            let mut pos = 0usize;
            col.children.retain(|c| {
                let keep = match c {
                    XNode::Elem(e) if e.name == "TRACK" => {
                        let parsed = e
                            .attr("Location")
                            .is_some_and(|l| rekordbox::decode(l).is_ok());
                        !parsed || matched_positions.contains(&pos)
                    }
                    _ => true,
                };
                pos += 1;
                keep
            });
        }
        for e in new_tracks {
            col.push(e);
        }
        let n = col.elems().filter(|e| e.name == "TRACK").count();
        col.set_attr("Entries", n.to_string());
        // New tracks' playlist references use their fresh TrackIDs; matched ones keep theirs.
        ids
    }

    /// Fills/updates a `TRACK` element. `fresh` = created by us (defaults are written and
    /// extras children added); otherwise only fields the model has are touched.
    fn update_track(&mut self, e: &mut Elem, p: &Prepared<'_>, id: TrackId, fresh: bool) {
        let t = p.track;
        let (timing, loc) = (&p.timing, &p.location);
        let tags = &t.tags;
        let s = |o: &Option<String>| o.clone();
        let size = t
            .file
            .size
            .or_else(|| std::fs::metadata(&t.location.path).ok().map(|m| m.len()));
        let secs = t
            .file
            .duration_ms
            .or(timing.probe.duration)
            .map(|d| (d.0 / 1000.0).round().max(0.0) as u64);
        let kind = t
            .file
            .codec
            .as_ref()
            .and_then(kind_for_codec)
            .map(str::to_string)
            .or_else(|| {
                t.extras
                    .get(keys::KIND)
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                t.location
                    .path
                    .extension()
                    .and_then(|x| x.to_str())
                    .and_then(|x| kind_for_codec(&Codec::from_extension(x)))
                    .map(str::to_string)
            });
        let tonality = t.key.map(key_to_tonality).or_else(|| {
            t.extras
                .get(keys::TONALITY)
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        if let Some(c) = &t.color {
            if !TRACK_COLORS.contains(&c.rgb) {
                self.report.push_loss(
                    Some(id),
                    None,
                    LossKind::ColorApproximated,
                    format!("track colour {} is not one of rekordbox's 8 colours", c.rgb),
                );
            }
        }
        // (attribute, model value, default for fresh tracks; None = omit)
        let fields: Vec<(&str, Option<String>, Option<&str>)> = vec![
            ("Name", s(&tags.title), Some("")),
            ("Artist", s(&tags.artist), Some("")),
            ("Composer", s(&tags.composer), Some("")),
            ("Album", s(&tags.album), Some("")),
            ("Grouping", s(&tags.grouping), Some("")),
            ("Genre", s(&tags.genre), Some("")),
            ("Kind", kind, Some("")),
            ("Size", size.map(|v| v.to_string()), Some("0")),
            ("TotalTime", secs.map(|v| v.to_string()), Some("0")),
            ("DiscNumber", tags.disc_no.map(|v| v.to_string()), Some("0")),
            (
                "TrackNumber",
                tags.track_no.map(|v| v.to_string()),
                Some("0"),
            ),
            ("Year", tags.year.map(|v| v.to_string()), Some("0")),
            (
                "AverageBpm",
                t.bpm.map(|b| fmt_decimal(b, 2, 6, 4e-4)),
                Some("0.00"),
            ),
            (
                "DateAdded",
                t.date_added.map(|d| d.format("%Y-%m-%d").to_string()),
                None,
            ),
            ("BitRate", t.file.bitrate.map(|v| v.to_string()), Some("0")),
            (
                "SampleRate",
                t.file.sample_rate.map(|v| v.to_string()),
                Some("0"),
            ),
            ("Comments", s(&tags.comment), Some("")),
            ("PlayCount", t.play_count.map(|v| v.to_string()), Some("0")),
            (
                "Rating",
                t.rating.map(|r| stars_to_rating(r).to_string()),
                Some("0"),
            ),
            ("Location", Some(loc.clone()), Some("")),
            ("Remixer", s(&tags.remixer), Some("")),
            ("Tonality", tonality, Some("")),
            ("Label", s(&tags.label), Some("")),
            ("Mix", s(&tags.mix_name), Some("")),
            (
                "Colour",
                t.color
                    .as_ref()
                    .map(|c| format!("0x{:06X}", c.rgb.to_u32())),
                None,
            ),
        ];
        for (key, value, default) in fields {
            if key == "Location" && !fresh {
                continue; // matched by Location; keep the app's own spelling
            }
            match (value, fresh) {
                (Some(v), _) => e.set_attr(key, v),
                (None, true) => {
                    if let Some(d) = default {
                        e.set_attr(key, d);
                    }
                }
                (None, false) => {}
            }
        }
        debug_assert!(TRACK_ATTRS.contains(&"Location"));
        if let Some(Value::Array(attrs)) = t.extras.get(keys::ATTRS) {
            for pair in attrs {
                if let (Some(k), Some(v)) = (
                    pair.get(0).and_then(Value::as_str),
                    pair.get(1).and_then(Value::as_str),
                ) {
                    if !TRACK_ATTRS.contains(&k) && (fresh || e.attr(k).is_none()) {
                        e.set_attr(k, v);
                    }
                }
            }
        }

        // Grid.
        let policy = self.opts.cue_policy;
        let had_tempo = e.first("TEMPO").is_some();
        let keep_grid = policy == CuePolicy::FillEmpty && had_tempo && !fresh;
        if let Some(grid) = &t.grid {
            if !keep_grid && !grid.markers.is_empty() {
                e.remove_all("TEMPO");
                let metro = t
                    .extras
                    .get(keys::METRO)
                    .and_then(Value::as_str)
                    .unwrap_or("4/4");
                let mut tempos = Vec::new();
                for m in &grid.markers {
                    let pos = self.native_secs(timing, m.pos.0, id);
                    tempos.push(XNode::Elem(
                        Elem::new("TEMPO")
                            .with_attr("Inizio", format!("{pos:.3}"))
                            .with_attr("Bpm", fmt_decimal(m.bpm, 2, 6, 4e-4))
                            .with_attr("Metro", metro)
                            .with_attr("Battito", m.beat_in_bar.clamp(1, 4).to_string()),
                    ));
                }
                // TEMPO elements come first, before any marks.
                let rest = std::mem::take(&mut e.children);
                e.children = tempos;
                e.children.extend(rest);
            }
        }

        // Cues.
        if fresh || policy != CuePolicy::Skip {
            let marks = self.marks(t, timing, id);
            let known = |c: &XNode| {
                matches!(c, XNode::Elem(m) if m.name == "POSITION_MARK"
                && m.attr("Type").and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| (0..=4).contains(&v)))
            };
            match (fresh, policy) {
                (false, CuePolicy::Overwrite) | (true, _) => {
                    e.children.retain(|c| !known(c));
                    for m in marks {
                        e.push(m);
                    }
                }
                (false, CuePolicy::FillEmpty) => {
                    let mut taken = std::collections::HashSet::new();
                    let mut has_memory = false;
                    for c in &e.children {
                        if let XNode::Elem(m) = c {
                            if known(c) {
                                match m.attr("Num").and_then(|v| v.parse::<i32>().ok()) {
                                    Some(n) if n >= 0 => {
                                        taken.insert(n);
                                    }
                                    _ => has_memory = true,
                                }
                            }
                        }
                    }
                    for m in marks {
                        let num = m
                            .attr("Num")
                            .and_then(|v| v.parse::<i32>().ok())
                            .unwrap_or(-1);
                        if (num >= 0 && !taken.contains(&num)) || (num < 0 && !has_memory) {
                            e.push(m);
                        }
                    }
                }
                (false, CuePolicy::Skip) => {}
            }
        }
        if fresh {
            for key in [keys::MARKS, keys::CHILDREN] {
                if let Some(Value::Array(extra)) = t.extras.get(key) {
                    for c in extra.iter().filter_map(from_value) {
                        e.push(c);
                    }
                }
            }
        }
    }

    /// Canonical milliseconds to the stored seconds, clamping negatives.
    fn native_secs(&mut self, timing: &Timing, ms: f64, id: TrackId) -> f64 {
        let native = from_canonical(truelib_core::model::Ms(ms), &timing.frame, &timing.probe);
        if native < 0.0 {
            self.report.push_loss(
                Some(id),
                None,
                LossKind::PositionClamped,
                format!("position {ms:.1} ms is before the start of the stored timeline"),
            );
            return 0.0;
        }
        native / 1000.0
    }

    fn marks(&mut self, t: &Track, timing: &Timing, id: TrackId) -> Vec<Elem> {
        let mut cues: Vec<&Cue> = t.cues.iter().collect();
        cues.sort_by(|a, b| {
            (a.slot.is_none(), a.slot)
                .cmp(&(b.slot.is_none(), b.slot))
                .then(a.start.0.total_cmp(&b.start.0))
        });
        let mut used_slots = std::collections::HashSet::new();
        let mut out = Vec::new();
        for c in cues {
            let (ty, label) = match c.kind {
                CueKind::Cue => (0, "Cue"),
                CueKind::FadeIn => (1, "FadeIn"),
                CueKind::FadeOut => (2, "FadeOut"),
                CueKind::Load => (3, "Load"),
                CueKind::Loop => (4, "Loop"),
                CueKind::Intro => {
                    self.convert_loss(id, "Intro");
                    continue;
                }
                CueKind::Outro => {
                    self.convert_loss(id, "Outro");
                    continue;
                }
                CueKind::Jump { .. } => {
                    self.convert_loss(id, "Jump");
                    continue;
                }
            };
            if let Some(slot) = c.slot {
                if slot > MAX_SLOT || !used_slots.insert(slot) {
                    self.report.push_loss(
                        Some(id),
                        None,
                        LossKind::HotCueDropped,
                        format!("{label} in hot slot {slot} dropped: rekordbox has slots A-H, one per slot"),
                    );
                    continue;
                }
            }
            if ty == 4 && c.end.is_none_or(|e| e.0 <= c.start.0) {
                self.report.push_loss(
                    Some(id),
                    None,
                    LossKind::LoopDropped,
                    "loop without a valid end dropped",
                );
                continue;
            }
            if let Some(col) = c.color {
                if !HOT_CUE_COLORS.contains(&col) {
                    self.report.push_loss(
                        Some(id),
                        None,
                        LossKind::ColorApproximated,
                        format!("cue colour {col} is not in rekordbox's hot cue palette"),
                    );
                }
            }
            let mut m = Elem::new("POSITION_MARK")
                .with_attr("Name", c.name.clone().unwrap_or_default())
                .with_attr("Type", ty.to_string())
                .with_attr(
                    "Start",
                    format!("{:.3}", self.native_secs(timing, c.start.0, id)),
                );
            if ty == 4 {
                if let Some(end) = c.end {
                    let end = self.native_secs(timing, end.0, id);
                    m.set_attr("End", format!("{end:.3}"));
                }
            }
            m.set_attr("Num", c.slot.map_or(-1, i32::from).to_string());
            if let Some(col) = c.color {
                m.set_attr("Red", col.0.to_string());
                m.set_attr("Green", col.1.to_string());
                m.set_attr("Blue", col.2.to_string());
            }
            out.push(m);
        }
        out
    }

    fn convert_loss(&mut self, id: TrackId, label: &str) {
        self.report.push_loss(
            Some(id),
            None,
            LossKind::CueKindConverted(label.to_string()),
            format!("{label} cue dropped: rekordbox XML cannot store this cue kind"),
        );
    }

    fn write_playlists(&mut self, root: &mut Elem, ids: &[Option<String>], upsert: bool) {
        let replace = self.opts.mode == WriteMode::Replace;
        let pls = root
            .first_mut("PLAYLISTS")
            .expect("PLAYLISTS was inserted by build()"); // invariant: build() adds it
        if pls.first("NODE").is_none() {
            pls.push(
                Elem::new("NODE")
                    .with_attr("Type", "0")
                    .with_attr("Name", "ROOT")
                    .with_attr("Count", "0"),
            );
        }
        let top = pls
            .children
            .iter_mut()
            .find_map(|c| match c {
                XNode::Elem(e)
                    if e.name == "NODE"
                        && e.attr("Type").unwrap_or("0") == "0"
                        && e.attr("Name") == Some("ROOT") =>
                {
                    Some(e)
                }
                _ => None,
            })
            .expect("ROOT node exists"); // invariant: found or inserted above
        let lib = self.lib;
        self.merge_nodes(top, &lib.playlists, ids, upsert, replace, &mut Vec::new());
    }

    fn merge_nodes(
        &mut self,
        parent: &mut Elem,
        nodes: &[Node],
        ids: &[Option<String>],
        upsert: bool,
        replace: bool,
        path: &mut Vec<String>,
    ) {
        if replace {
            let keep: Vec<(&str, bool)> = nodes.iter().map(|n| (n.name(), n.is_folder())).collect();
            parent.children.retain(|c| match c {
                XNode::Elem(e) if e.name == "NODE" => {
                    let folder = e.attr("Type").unwrap_or("1") == "0";
                    let name = e.attr("Name").unwrap_or("");
                    keep.contains(&(name, folder))
                }
                _ => true,
            });
        }
        for n in nodes {
            let folder = n.is_folder();
            path.push(n.name().to_string());
            let existing = if upsert {
                parent.children.iter().position(|c| {
                    matches!(c, XNode::Elem(e) if e.name == "NODE"
                        && e.attr("Name") == Some(n.name())
                        && (e.attr("Type").unwrap_or("1") == "0") == folder)
                })
            } else {
                None
            };
            let mut elem = match existing {
                Some(pos) => match parent.children.remove(pos) {
                    XNode::Elem(e) => e,
                    _ => unreachable!("position() matched an element"), // invariant
                },
                None => {
                    let mut e = Elem::new("NODE");
                    if folder {
                        e.set_attr("Type", "0");
                        e.set_attr("Name", n.name());
                    } else {
                        e.set_attr("Name", n.name());
                        e.set_attr("Type", "1");
                    }
                    for (k, v) in node_extra_attrs(n) {
                        e.set_attr(&k, v);
                    }
                    e
                }
            };
            if let Node::Folder { children, .. } = n {
                self.merge_nodes(&mut elem, children, ids, upsert, replace, path);
                let count = elem.elems().filter(|c| c.name == "NODE").count();
                elem.set_attr("Count", count.to_string());
            } else {
                if matches!(n, Node::Smart { .. }) {
                    self.report.push_loss(
                        None,
                        Some(path.join("/")),
                        LossKind::SmartPlaylistMaterialized,
                        "rekordbox XML has no smart playlists; written as a plain playlist",
                    );
                }
                elem.remove_all("TRACK");
                elem.set_attr("KeyType", "0");
                let mut count = 0;
                for tid in n.track_ids() {
                    if let Some(Some(key)) = ids.get(tid.index()) {
                        elem.push(Elem::new("TRACK").with_attr("Key", key.clone()));
                        count += 1;
                    }
                }
                elem.set_attr("Entries", count.to_string());
                self.report.playlists_written += 1;
            }
            let at = existing.unwrap_or(parent.children.len());
            parent.children.insert(at, XNode::Elem(elem));
            path.pop();
        }
        let count = parent.elems().filter(|c| c.name == "NODE").count();
        parent.set_attr("Count", count.to_string());
    }
}

fn node_extra_attrs(n: &Node) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(Value::Array(attrs)) = n.extras().get(keys::ATTRS) {
        for pair in attrs {
            if let (Some(k), Some(v)) = (
                pair.get(0).and_then(Value::as_str),
                pair.get(1).and_then(Value::as_str),
            ) {
                if !NODE_ATTRS.contains(&k) {
                    out.push((k.to_string(), v.to_string()));
                }
            }
        }
    }
    out
}

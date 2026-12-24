//! `rekordbox-usb` writer: model to a collection XML to `baken-export` to a stick.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use truelib_core::model::{Cue, CueKind, Library, Node, Rgb, Track, TrackId};
use truelib_core::{Location, LossKind, TruelibError, WriteMode, WriteOptions, WriteReport};
use truelib_paths::{rekordbox as rb_paths, CanonicalPath};
use truelib_timing::{from_canonical, ProbeCache};

use super::read::{read_stick, ID};
use super::{is_root_like, Stick, HOT_CUE_CODES};
use crate::common::{
    key_to_tonality, kind_for_codec, stars_to_rating, TRACK_COLORS, TRACK_COLOR_NAMES,
};

/// Format options (`WriteOptions::format_options`) the writer understands.
pub mod options {
    /// `true`/`false`: write `exportLibrary.db` (OneLibrary) too. Default `true`.
    pub const ONELIBRARY: &str = "onelibrary";
    /// `true`/`false`: copy embedded cover art to the stick. Default `false`.
    pub const ARTWORK: &str = "artwork";
    /// Name shown for the stick; default is the folder name.
    pub const DEVICE_NAME: &str = "device_name";
    /// `true`: also delete audio/analysis the library no longer references. Only on a drive
    /// that is removable. Default `false`.
    pub const PRUNE: &str = "prune";
    /// `true`: allow a drive root that Windows/macOS/Linux does not report as removable
    /// (an external hard disk). The system drive is never allowed. Default `false`.
    pub const ALLOW_FIXED_DRIVE: &str = "allow_fixed_drive";
}

fn flag(opts: &WriteOptions, key: &str, default: bool) -> bool {
    match opts.format_options.get(key).map(|v| v.trim()) {
        Some("true" | "1" | "yes") => true,
        Some("false" | "0" | "no") => false,
        _ => default,
    }
}

/// The directory a location designates: the folder that holds (or will hold) `PIONEER`.
pub(crate) fn root_of(loc: &Location) -> PathBuf {
    Stick::find(loc).map_or_else(|| loc.path.clone(), |s| s.root)
}

fn other(msg: impl Into<String>) -> TruelibError {
    TruelibError::Other(format!("rekordbox-usb: {}", msg.into()))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Refuses targets that must never be written: a missing or relative path, a system
/// drive/folder, the home folder, rekordbox's own library folders, and a drive root that is
/// not removable (unless allowed).
fn check_target(root: &Path, loc: &Location, opts: &WriteOptions) -> Result<(), TruelibError> {
    if !root.is_absolute() {
        return Err(other(format!(
            "target {} must be an absolute path (name the drive or folder explicitly)",
            root.display()
        )));
    }
    if !root.is_dir() {
        return Err(other(format!(
            "target {} is not an existing directory; mount the drive or create the folder first",
            root.display()
        )));
    }
    let canon = std::fs::canonicalize(root)?;
    // System locations.
    let mut forbidden: Vec<PathBuf> = Vec::new();
    for var in [
        "SystemRoot",
        "windir",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ] {
        if let Some(v) = std::env::var_os(var) {
            forbidden.push(PathBuf::from(v));
        }
    }
    for var in ["USERPROFILE", "HOME"] {
        if let Some(v) = std::env::var_os(var) {
            forbidden.push(PathBuf::from(v));
        }
    }
    if cfg!(unix) {
        forbidden.extend(
            [
                "/", "/bin", "/boot", "/dev", "/etc", "/usr", "/var", "/sys", "/proc", "/home",
                "/root",
            ]
            .map(PathBuf::from),
        );
        if cfg!(target_os = "macos") {
            forbidden.extend(["/System", "/Library", "/Users", "/Applications"].map(PathBuf::from));
        }
    }
    if forbidden.iter().any(|f| same_dir(f, &canon)) {
        return Err(other(format!(
            "refusing to write to {}: it is a system or home folder",
            root.display()
        )));
    }
    let sys_root = std::env::var_os("SystemDrive").map(|d| {
        PathBuf::from(format!(
            "{}\\",
            d.to_string_lossy().trim_end_matches(['\\', '/'])
        ))
    });
    let at_root = canon.parent().is_none() || canon.components().count() <= 2 && cfg!(windows);
    if at_root && (cfg!(unix) || sys_root.as_deref().is_some_and(|s| same_dir(s, &canon))) {
        return Err(other(format!(
            "refusing to write to {}: it is the system drive",
            root.display()
        )));
    }
    // rekordbox's own library.
    if root.join("master.db").exists()
        || root.join("rekordbox").join("master.db").exists()
        || rb_exp::rekordbox::default_db_path()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .is_some_and(|d| same_dir(&d, root) || same_dir(&d.join("share"), root))
    {
        return Err(other(format!(
            "refusing to write to {}: it looks like rekordbox's own library folder, not a USB export",
            root.display()
        )));
    }
    // A drive root has to be removable.
    if is_root_like(loc, root)
        && !flag(opts, options::ALLOW_FIXED_DRIVE, false)
        && !rb_exp::drive::is_removable(root)
    {
        return Err(other(format!(
            "{} is not a removable drive; pass the format option {}=true if this external disk is meant, or name a folder on it",
            root.display(),
            options::ALLOW_FIXED_DRIVE
        )));
    }
    Ok(())
}

pub(crate) fn write_stick(
    lib: &Library,
    loc: &Location,
    opts: &WriteOptions,
) -> Result<WriteReport, TruelibError> {
    let root = root_of(loc);
    check_target(&root, loc, opts)?;
    let existing = Stick::find(&Location::directory(&root)).filter(|s| s.pdb_path().is_file());
    let mut report = WriteReport::default();

    if opts.mode == WriteMode::Create && existing.is_some() {
        return Err(other(format!(
            "{} already holds a rekordbox library; use mode Upsert to add to it or Replace to rebuild it",
            root.display()
        )));
    }

    // Upsert keeps what is on the stick: merge the stick's library under ours.
    let merged;
    let lib = match (&existing, opts.mode) {
        (Some(stick), WriteMode::Upsert) => {
            let on_stick = read_stick(stick, &truelib_core::ReadOptions::default())?;
            merged = merge(on_stick, lib);
            report.notes.push(format!(
                "upsert: merged with the {} tracks already on the stick",
                merged.tracks.len() - lib.tracks.len().min(merged.tracks.len())
            ));
            &merged
        }
        _ => lib,
    };

    let work = tempfile::tempdir()?;
    let built = build_xml(lib, &mut report);
    if built.exported == 0 {
        report
            .notes
            .push("nothing to export: no track is in a playlist; the stick was not touched".into());
        return Ok(report);
    }
    let xml_path = work.path().join("collection.xml");
    std::fs::write(&xml_path, &built.xml)?;
    let anlz_root = work.path().join("anlz-empty");
    std::fs::create_dir_all(&anlz_root)?;

    let prune = flag(opts, options::PRUNE, false);
    if prune && !rb_exp::drive::is_removable(&root) {
        return Err(other("prune only works on a removable drive"));
    }
    let o = baken_export::Options {
        xml: xml_path,
        device: root.clone(),
        playlists: Vec::new(),
        // Never the default roots: those are rekordbox's own analysis folders.
        anlz_roots: vec![anlz_root],
        settings_dir: None,
        no_settings: true,
        device_name: opts.format_options.get(options::DEVICE_NAME).cloned(),
        cdjsafe: false,
        generate_analysis: true,
        prune,
        onelibrary: flag(opts, options::ONELIBRARY, true),
        artwork: flag(opts, options::ARTWORK, false),
        my_tags: None,
        browse: None,
    };
    let plan = baken_export::plan(&o).map_err(|e| other(e.to_string()))?;
    for s in &plan.skipped {
        report.push_loss(
            built.track_of(&s.name),
            None,
            LossKind::TrackSkipped(s.reason.to_string()),
            format!("{}: {}", s.name, s.reason),
        );
    }
    report
        .notes
        .extend(plan.format_warnings().iter().map(|w| w.to_string()));
    if opts.dry_run {
        report.tracks_written = plan.tracks.len();
        report.playlists_written = plan.selected.len();
        report.notes.push(format!(
            "dry run: would export {} tracks and {} playlists to {}",
            plan.tracks.len(),
            plan.selected.len(),
            root.display()
        ));
        return Ok(report);
    }
    let summary = baken_export::export(&plan, &(), &rb_exp::CancelToken::new())
        .map_err(|e| other(e.to_string()))?;
    if summary.cancelled {
        return Err(TruelibError::Cancelled);
    }
    for f in &summary.failures {
        report.push_loss(
            built.track_of(&f.name),
            None,
            LossKind::TrackSkipped(f.message.clone()),
            format!("{}: {}", f.name, f.message),
        );
    }
    report.notes.extend(summary.unfinished.iter().cloned());
    if let Some(e) = &summary.onelibrary_error {
        report.notes.push(format!(
            "OneLibrary (exportLibrary.db) was not written: {e}"
        ));
    }
    report.tracks_written = plan.tracks.len() - summary.failures.len().min(plan.tracks.len());
    report.playlists_written = plan.selected.len();

    // Verify by reading the result back.
    let stick = Stick::find(&Location::directory(&root))
        .filter(|s| s.pdb_path().is_file())
        .ok_or_else(|| other("export finished but no export.pdb was found on the stick"))?;
    let back = read_stick(&stick, &truelib_core::ReadOptions::default())?;
    if back.tracks.len() < report.tracks_written {
        return Err(other(format!(
            "verification failed: wrote {} tracks, export.pdb lists {}",
            report.tracks_written,
            back.tracks.len()
        )));
    }
    report.path_map = relocation_map(lib, &back);
    report.files_written.push(stick.pdb_path());
    let ol = stick
        .root
        .join(stick.folder_name())
        .join("rekordbox")
        .join("exportLibrary.db");
    if ol.is_file() {
        report.files_written.push(ol);
    }
    report.notes.push(format!(
        "verified: export.pdb re-read, {} tracks, {} playlist nodes",
        back.tracks.len(),
        count_nodes(&back.playlists)
    ));
    report.notes.push(
        "Eject the stick in the OS before unplugging it. Check it in rekordbox's device browser \
         (Devices > the stick) and on the player before relying on it."
            .into(),
    );
    Ok(report)
}

/// Pairs every written track with the track of the same file name on the stick (the export
/// copies the audio to `Contents/...`, so its path changes by design). Equal file names are
/// matched in order.
fn relocation_map(
    written: &Library,
    on_stick: &Library,
) -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
    use std::collections::HashMap;
    let mut by_name: HashMap<&std::ffi::OsStr, Vec<&std::path::Path>> = HashMap::new();
    for t in &on_stick.tracks {
        if let Some(n) = t.location.path.file_name() {
            by_name.entry(n).or_default().push(&t.location.path);
        }
    }
    for v in by_name.values_mut() {
        v.reverse();
    }
    let mut out = Vec::new();
    for t in &written.tracks {
        let Some(n) = t.location.path.file_name() else {
            continue;
        };
        if let Some(dest) = by_name.get_mut(n).and_then(Vec::pop) {
            out.push((t.location.path.clone(), dest.to_path_buf()));
        }
    }
    out
}

fn count_nodes(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            Node::Folder { children, .. } => 1 + count_nodes(children),
            _ => 1,
        })
        .sum()
}

// ---------------------------------------------------------------------------------------
// Upsert merge

fn same_track(a: &Track, b: &Track) -> bool {
    let name = |t: &Track| {
        t.location
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
    };
    if name(a) != name(b) {
        return false;
    }
    match (a.file.size, b.file.size) {
        (Some(x), Some(y)) => x == y,
        _ => a.tags.title == b.tags.title && a.tags.artist == b.tags.artist,
    }
}

/// `base` (what is on the stick) updated with `ours`: our tracks replace matching ones,
/// our playlists replace those with the same path, everything else stays.
fn merge(base: Library, ours: &Library) -> Library {
    let mut out = Library {
        source: base.source.clone(),
        extras: base.extras.clone(),
        ..Library::default()
    };
    let mut remap_base: HashMap<TrackId, TrackId> = HashMap::new();
    let mut remap_ours: HashMap<TrackId, TrackId> = HashMap::new();
    let mut taken: HashSet<TrackId> = HashSet::new();
    for t in &base.tracks {
        let m = ours
            .tracks
            .iter()
            .find(|o| !taken.contains(&o.id) && same_track(t, o));
        let id = match m {
            Some(o) => {
                taken.insert(o.id);
                let mut n = o.clone();
                n.source_ids = t.source_ids.clone();
                let id = out.add_track(n);
                remap_ours.insert(o.id, id);
                id
            }
            None => out.add_track(t.clone()),
        };
        remap_base.insert(t.id, id);
    }
    for o in &ours.tracks {
        if !taken.contains(&o.id) {
            let id = out.add_track(o.clone());
            remap_ours.insert(o.id, id);
        }
    }
    let rewrite = |n: &Node, map: &HashMap<TrackId, TrackId>| -> Node { remap_node(n, map) };
    let mut nodes: Vec<Node> = base
        .playlists
        .iter()
        .map(|n| rewrite(n, &remap_base))
        .collect();
    let ours_nodes: Vec<Node> = ours
        .playlists
        .iter()
        .map(|n| rewrite(n, &remap_ours))
        .collect();
    merge_nodes(&mut nodes, ours_nodes);
    out.playlists = nodes;
    out
}

fn remap_node(n: &Node, map: &HashMap<TrackId, TrackId>) -> Node {
    let ids =
        |v: &[TrackId]| -> Vec<TrackId> { v.iter().filter_map(|i| map.get(i).copied()).collect() };
    match n {
        Node::Folder {
            name,
            children,
            source_ids,
            extras,
        } => Node::Folder {
            name: name.clone(),
            children: children.iter().map(|c| remap_node(c, map)).collect(),
            source_ids: source_ids.clone(),
            extras: extras.clone(),
        },
        Node::Playlist {
            name,
            entries,
            source_ids,
            extras,
        } => Node::Playlist {
            name: name.clone(),
            entries: ids(entries),
            source_ids: source_ids.clone(),
            extras: extras.clone(),
        },
        Node::Smart {
            name,
            materialized,
            source_ids,
            extras,
            ..
        } => {
            // Smart lists are materialised: the stick stores plain playlists.
            Node::Playlist {
                name: name.clone(),
                entries: ids(materialized),
                source_ids: source_ids.clone(),
                extras: extras.clone(),
            }
        }
    }
}

fn merge_nodes(into: &mut Vec<Node>, add: Vec<Node>) {
    for n in add {
        let pos = into
            .iter()
            .position(|e| e.name() == n.name() && e.is_folder() == n.is_folder());
        match (pos, n) {
            (
                Some(p),
                Node::Folder {
                    children: new_children,
                    ..
                },
            ) => {
                if let Node::Folder { children, .. } = &mut into[p] {
                    merge_nodes(children, new_children);
                }
            }
            (Some(p), other) => into[p] = other,
            (None, other) => into.push(other),
        }
    }
}

// ---------------------------------------------------------------------------------------
// collection.xml for baken

struct Built {
    xml: String,
    /// Tracks written to the XML (those in at least one playlist).
    exported: usize,
    /// XML `Name` to model id, to attribute baken's skips to tracks.
    names: HashMap<String, TrackId>,
}

impl Built {
    fn track_of(&self, name: &str) -> Option<TrackId> {
        self.names.get(name).copied()
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if (c as u32) < 0x20 => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

fn collect_used(nodes: &[Node], out: &mut HashSet<TrackId>) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => collect_used(children, out),
            Node::Playlist { entries, .. } => out.extend(entries.iter().copied()),
            Node::Smart { materialized, .. } => out.extend(materialized.iter().copied()),
        }
    }
}

/// The nearest of the sixteen menu colours' XML values (the device stores a code, so the
/// exact menu colour makes the round trip exact).
fn menu_colour(rgb: Rgb) -> Rgb {
    let d = |p: &Rgb| {
        let f = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
        f(rgb.0, p.0) + f(rgb.1, p.1) + f(rgb.2, p.2)
    };
    HOT_CUE_CODES
        .iter()
        .map(|(_, c)| *c)
        .min_by_key(d)
        .unwrap_or(rgb)
}

fn secs(
    report: &mut WriteReport,
    id: TrackId,
    ms: f64,
    frame: &truelib_core::TimingFrame,
    probe: &truelib_timing::AudioProbe,
) -> f64 {
    let native = from_canonical(truelib_core::model::Ms(ms), frame, probe);
    if native < 0.0 {
        report.push_loss(
            Some(id),
            None,
            LossKind::PositionClamped,
            format!("position {ms:.1} ms is before the start of the stored timeline"),
        );
        return 0.0;
    }
    native / 1000.0
}

fn build_xml(lib: &Library, report: &mut WriteReport) -> Built {
    let mut used = HashSet::new();
    collect_used(&lib.playlists, &mut used);
    let cache = ProbeCache::new();
    let mut xml_ids: HashMap<TrackId, usize> = HashMap::new();
    let mut names: HashMap<String, TrackId> = HashMap::new();
    let mut tracks = String::new();
    for t in &lib.tracks {
        if !used.contains(&t.id) {
            report.push_loss(
                Some(t.id),
                None,
                LossKind::TrackSkipped("not in any playlist".into()),
                format!(
                    "{}: a USB export only holds playlisted tracks; the track is in no playlist",
                    t.location.path.display()
                ),
            );
            continue;
        }
        let id = xml_ids.len() + 1;
        xml_ids.insert(t.id, id);
        names.insert(track_name(t), t.id);
        write_track(&mut tracks, id, t, &cache, report);
    }

    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<DJ_PLAYLISTS Version=\"1.0.0\">\n",
    );
    out.push_str("  <PRODUCT Name=\"TrueLibrary\" Version=\"0.1\" Company=\"\"/>\n");
    let _ = writeln!(out, "  <COLLECTION Entries=\"{}\">", xml_ids.len());
    out.push_str(&tracks);
    out.push_str("  </COLLECTION>\n  <PLAYLISTS>\n");
    let _ = writeln!(
        out,
        "    <NODE Type=\"0\" Name=\"ROOT\" Count=\"{}\">",
        lib.playlists.len()
    );
    for n in &lib.playlists {
        write_node(&mut out, n, &xml_ids, 3, report);
    }
    out.push_str("    </NODE>\n  </PLAYLISTS>\n</DJ_PLAYLISTS>\n");
    Built {
        xml: out,
        exported: xml_ids.len(),
        names,
    }
}

fn track_name(t: &Track) -> String {
    t.tags.title.clone().unwrap_or_else(|| {
        t.location
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

fn write_node(
    out: &mut String,
    n: &Node,
    ids: &HashMap<TrackId, usize>,
    depth: usize,
    report: &mut WriteReport,
) {
    let pad = "  ".repeat(depth);
    match n {
        Node::Folder { name, children, .. } => {
            let _ = writeln!(
                out,
                "{pad}<NODE Type=\"0\" Name=\"{}\" Count=\"{}\">",
                esc(name),
                children.len()
            );
            for c in children {
                write_node(out, c, ids, depth + 1, report);
            }
            let _ = writeln!(out, "{pad}</NODE>");
        }
        Node::Playlist { name, entries, .. } => {
            write_list(out, name, entries, ids, &pad, report, false)
        }
        Node::Smart {
            name, materialized, ..
        } => write_list(out, name, materialized, ids, &pad, report, true),
    }
}

fn write_list(
    out: &mut String,
    name: &str,
    entries: &[TrackId],
    ids: &HashMap<TrackId, usize>,
    pad: &str,
    report: &mut WriteReport,
    smart: bool,
) {
    if smart {
        report.push_loss(
            None,
            Some(name.to_string()),
            LossKind::SmartPlaylistMaterialized,
            "a USB export holds plain playlists only",
        );
    }
    let keys: Vec<usize> = entries.iter().filter_map(|e| ids.get(e).copied()).collect();
    let _ = writeln!(
        out,
        "{pad}<NODE Name=\"{}\" Type=\"1\" KeyType=\"0\" Entries=\"{}\">",
        esc(name),
        keys.len()
    );
    for k in keys {
        let _ = writeln!(out, "{pad}  <TRACK Key=\"{k}\"/>");
    }
    let _ = writeln!(out, "{pad}</NODE>");
}

fn write_track(
    out: &mut String,
    id: usize,
    t: &Track,
    cache: &ProbeCache,
    report: &mut WriteReport,
) {
    let (frame, probe) = if t.location.path.is_file() {
        let r = cache.resolve(&ID, &t.location.path);
        (r.frame, r.probe)
    } else {
        (
            truelib_core::TimingFrame::Gapless,
            std::sync::Arc::new(truelib_timing::AudioProbe::from_extension(&t.location.path)),
        )
    };
    let size = std::fs::metadata(&t.location.path).map_or(0, |m| m.len());
    let location = CanonicalPath::from_path(&t.location.path)
        .map(|cp| rb_paths::encode(&cp))
        .unwrap_or_else(|_| t.location.path.to_string_lossy().into_owned());
    let bpm = t
        .bpm
        .or_else(|| {
            t.grid
                .as_ref()
                .and_then(|g| g.markers.first().map(|m| m.bpm))
        })
        .unwrap_or(0.0);
    let tg = &t.tags;
    let kind = t
        .file
        .codec
        .as_ref()
        .and_then(kind_for_codec)
        .unwrap_or("MP3 File");
    let mut a = format!(
        "    <TRACK TrackID=\"{id}\" Name=\"{}\" Artist=\"{}\" Composer=\"{}\" Album=\"{}\" Grouping=\"\" Genre=\"{}\" Kind=\"{kind}\" Size=\"{size}\"",
        esc(&track_name(t)),
        esc(tg.artist.as_deref().unwrap_or("")),
        esc(tg.composer.as_deref().unwrap_or("")),
        esc(tg.album.as_deref().unwrap_or("")),
        esc(tg.genre.as_deref().unwrap_or("")),
    );
    if let Some(d) = t.file.duration_ms {
        let _ = write!(a, " TotalTime=\"{}\"", (d.0 / 1000.0).floor() as u64);
    }
    let _ = write!(
        a,
        " DiscNumber=\"{}\" TrackNumber=\"{}\" Year=\"{}\" AverageBpm=\"{bpm:.2}\" BitRate=\"{}\" SampleRate=\"{}\" PlayCount=\"{}\" Comments=\"{}\" Rating=\"{}\" Location=\"{}\" Remixer=\"{}\" Tonality=\"{}\" Label=\"{}\" Mix=\"{}\"",
        tg.disc_no.unwrap_or(0),
        tg.track_no.unwrap_or(0),
        tg.year.unwrap_or(0).max(0),
        t.file.bitrate.unwrap_or(0),
        t.file.sample_rate.unwrap_or(0),
        t.play_count.unwrap_or(0),
        esc(tg.comment.as_deref().unwrap_or("")),
        stars_to_rating(t.rating.unwrap_or(0)),
        esc(&location),
        esc(tg.remixer.as_deref().unwrap_or("")),
        esc(&t.key.map(key_to_tonality).unwrap_or_default()),
        esc(tg.label.as_deref().unwrap_or("")),
        esc(tg.mix_name.as_deref().unwrap_or("")),
    );
    if let Some(d) = t.date_added {
        let _ = write!(a, " DateAdded=\"{}\"", d.format("%Y-%m-%d"));
    }
    if let Some(c) = &t.color {
        if TRACK_COLORS.contains(&c.rgb) {
            let _ = write!(
                a,
                " Colour=\"0x{:02X}{:02X}{:02X}\"",
                c.rgb.0, c.rgb.1, c.rgb.2
            );
        } else {
            report.push_loss(
                Some(t.id),
                None,
                LossKind::ColorApproximated,
                format!(
                    "track colour {} is not one of rekordbox's eight; dropped",
                    c.rgb
                ),
            );
        }
    }
    a.push_str(">\n");
    out.push_str(&a);

    if let Some(g) = &t.grid {
        for m in &g.markers {
            let _ = writeln!(
                out,
                "      <TEMPO Inizio=\"{:.3}\" Bpm=\"{:.2}\" Metro=\"4/4\" Battito=\"{}\"/>",
                secs(report, t.id, m.pos.0, &frame, &probe),
                m.bpm,
                m.beat_in_bar.clamp(1, 4)
            );
        }
    }
    write_cues(out, t, &frame, &probe, report);
    out.push_str("    </TRACK>\n");
}

fn write_cues(
    out: &mut String,
    t: &Track,
    frame: &truelib_core::TimingFrame,
    probe: &truelib_timing::AudioProbe,
    report: &mut WriteReport,
) {
    let mut cues: Vec<&Cue> = t.cues.iter().collect();
    cues.sort_by(|a, b| {
        (a.slot.is_none(), a.slot)
            .cmp(&(b.slot.is_none(), b.slot))
            .then(a.start.0.total_cmp(&b.start.0))
    });
    let mut used_slots = HashSet::new();
    let mut active_done = false;
    for c in cues {
        let is_loop = match c.kind {
            CueKind::Cue => false,
            CueKind::Loop => true,
            other => {
                report.push_loss(
                    Some(t.id),
                    None,
                    LossKind::CueKindConverted(format!("{other:?}")),
                    "a USB export stores only cues and loops; the cue was dropped",
                );
                continue;
            }
        };
        if let Some(slot) = c.slot {
            if slot > 7 || !used_slots.insert(slot) {
                report.push_loss(
                    Some(t.id),
                    None,
                    LossKind::HotCueDropped,
                    format!(
                        "hot cue in slot {slot} dropped: players have slots A-H, one cue per slot"
                    ),
                );
                continue;
            }
        }
        if is_loop && c.end.is_none_or(|e| e.0 <= c.start.0) {
            report.push_loss(
                Some(t.id),
                None,
                LossKind::LoopDropped,
                "loop without a valid end dropped",
            );
            continue;
        }
        let start = secs(report, t.id, c.start.0, frame, probe);
        let mut name = String::new();
        let mut rgb: Option<Rgb> = None;
        match c.slot {
            Some(_) => {
                if let Some(col) = c.color {
                    let m = menu_colour(col);
                    if m != col {
                        report.push_loss(
                            Some(t.id),
                            None,
                            LossKind::ColorApproximated,
                            format!("cue colour {col} moved to the nearest menu colour {m}"),
                        );
                    }
                    rgb = Some(m);
                }
            }
            None => {
                if is_loop && c.active_loop && !active_done {
                    active_done = true;
                    name.push_str("[active] ");
                }
                if let Some(col) = c.color {
                    match TRACK_COLORS.iter().position(|x| *x == col) {
                        Some(i) => {
                            let _ = write!(name, "[{}] ", TRACK_COLOR_NAMES[i].to_ascii_lowercase());
                        }
                        None => report.push_loss(
                            Some(t.id),
                            None,
                            LossKind::ColorApproximated,
                            format!("memory cue colour {col} is not one of the eight memory colours; dropped"),
                        ),
                    }
                }
            }
        }
        name.push_str(c.name.as_deref().unwrap_or(""));
        let _ = write!(
            out,
            "      <POSITION_MARK Name=\"{}\" Type=\"{}\" Start=\"{start:.3}\"",
            esc(&name),
            if is_loop { 4 } else { 0 },
        );
        if let (true, Some(end)) = (is_loop, c.end) {
            let _ = write!(
                out,
                " End=\"{:.3}\"",
                secs(report, t.id, end.0, frame, probe)
            );
        }
        let _ = write!(out, " Num=\"{}\"", c.slot.map_or(-1, i32::from));
        if let Some(Rgb(r, g, b)) = rgb {
            let _ = write!(out, " Red=\"{r}\" Green=\"{g}\" Blue=\"{b}\"");
        }
        out.push_str("/>\n");
    }
}

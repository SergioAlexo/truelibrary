//! Human-readable rendering.

use std::fmt::Write as _;

use truelib_core::{LossKind, Registry};
use truelib_model::{Node, Track};
use truelib_pipeline::{ConvertOutcome, TargetOutcome};

use crate::commands::Summary;
use crate::out::Out;

/// Table of formats and what they can do.
pub fn formats_table(registry: &Registry, out: &Out) -> String {
    let idw = registry
        .iter()
        .map(|f| f.id().as_str().len())
        .max()
        .unwrap_or(2)
        .max(2);
    let namew = registry
        .iter()
        .map(|f| f.display_name().chars().count())
        .max()
        .unwrap_or(4)
        .max(4);
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{}",
        out.bold(&format!(
            "{:<idw$} {:<namew$} {:<5} {:<5} {}",
            "ID", "NAME", "READ", "WRITE", "MODES / NOTES"
        ))
    );
    for f in registry.iter() {
        let c = f.capabilities();
        let mut notes: Vec<String> = Vec::new();
        if c.write {
            notes.push(
                c.write_modes
                    .iter()
                    .map(|m| format!("{m:?}").to_lowercase())
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
        if c.write && crate::matrix::is_experimental_writer(f.id().as_str()) {
            notes.push("experimental write (--experimental)".into());
        }
        if c.writes_audio_files {
            notes.push("modifies audio files (--yes)".into());
        }
        if c.requires_app_closed {
            notes.push("app must be closed".into());
        }
        let yn = |b: bool| if b { "yes" } else { "-" };
        let _ = writeln!(
            s,
            "{:<idw$} {:<namew$} {:<5} {:<5} {}",
            f.id(),
            f.display_name(),
            yn(c.read),
            yn(c.write),
            notes.join("; ")
        );
    }
    s.trim_end().to_string()
}

/// The `inspect` / `validate` summary block.
pub fn summary(s: &Summary, out: &Out) -> String {
    format!(
        "{} {}\n  tracks:     {} ({} with cues, {} with beat grid)\n  cues:       {} hot, {} memory, {} loops\n  playlists:  {} ({} smart), {} folders",
        out.bold(&s.format),
        s.path.display(),
        s.tracks,
        s.tracks_with_cues,
        s.tracks_with_grid,
        s.hot_cues,
        s.memory_cues,
        s.loops,
        s.playlists,
        s.smart_playlists,
        s.folders
    )
}

/// The playlist tree with track counts.
pub fn playlist_tree(lib: &truelib_model::Library) -> String {
    fn walk(nodes: &[Node], depth: usize, s: &mut String) {
        let pad = "  ".repeat(depth + 1);
        for n in nodes {
            match n {
                Node::Folder { name, children, .. } => {
                    let _ = writeln!(s, "{pad}{name}/");
                    walk(children, depth + 1, s);
                }
                Node::Playlist { name, entries, .. } => {
                    let _ = writeln!(s, "{pad}{name} ({})", entries.len());
                }
                Node::Smart {
                    name, materialized, ..
                } => {
                    let _ = writeln!(s, "{pad}{name} (smart, {})", materialized.len());
                }
            }
        }
    }
    let mut s = String::new();
    walk(&lib.playlists, 0, &mut s);
    s
}

/// One line describing a track.
pub fn track_line(t: &Track) -> String {
    let artist = t.tags.artist.as_deref().unwrap_or("?");
    let title = t.tags.title.as_deref().unwrap_or("?");
    let bpm = t.bpm.map(|b| format!("{b:.2} BPM")).unwrap_or_default();
    format!(
        "  {artist} - {title}  {bpm}  [{} cues]  {}",
        t.cues.len(),
        t.location.path.display()
    )
}

/// Human label of a loss kind.
pub fn loss_label(k: &LossKind) -> String {
    match k {
        LossKind::HotCueDropped => "hot cue dropped".into(),
        LossKind::HotCueDemotedToMemory => "hot cue written as memory cue".into(),
        LossKind::LoopDropped => "loop dropped".into(),
        LossKind::GridSimplified => "beat grid simplified".into(),
        LossKind::ColorApproximated => "colour approximated".into(),
        LossKind::NameTruncated => "name truncated".into(),
        LossKind::SmartPlaylistMaterialized => "smart playlist written as plain playlist".into(),
        LossKind::MemoryCueDropped => "memory cue dropped".into(),
        LossKind::CueKindConverted(k) => format!("{k} cue converted"),
        LossKind::FieldUnsupported(f) => format!("field not supported: {f}"),
        LossKind::TrackSkipped(r) => format!("track skipped: {r}"),
        LossKind::PositionClamped => "position clamped".into(),
    }
}

fn target(t: &TargetOutcome, dry_run: bool, out: &Out) {
    println!("\n{}", out.bold(&format!("Target: {}", t.format)));
    print!("{}", t.plan);
    if t.losses.total == 0 {
        println!("{}", out.green("  Nothing is lost."));
    } else {
        println!(
            "  {}",
            out.yellow(&format!("Losses: {} in total", t.losses.total))
        );
        let per_kind = if out.verbose { usize::MAX } else { 3 };
        for (kind, count) in &t.losses.by_kind {
            println!("    {:>5} x {}", count, loss_label(kind));
            for ex in t
                .losses
                .examples
                .iter()
                .filter(|e| &e.kind == kind)
                .take(per_kind)
            {
                if !loss_label(kind).contains(&ex.detail) {
                    println!("            e.g. {}", ex.detail);
                }
            }
        }
    }
    for w in &t.warnings {
        out.warn(w);
    }
    for n in &t.notes {
        println!("  note: {n}");
    }
    if out.verbose {
        for tm in &t.timings {
            println!("  {:?}: {:.1} ms", tm.stage, tm.ms);
        }
    }
    if dry_run {
        return;
    }
    if let Some(r) = &t.report {
        println!(
            "  Wrote {} tracks, {} playlists:",
            r.tracks_written, r.playlists_written
        );
        for f in &r.files_written {
            println!("    {}", f.display());
        }
    }
    if t.mismatches.is_empty() {
        println!(
            "  {}",
            out.green("Verified: read back and compared, no differences.")
        );
    } else {
        println!(
            "  {}",
            out.yellow(&format!(
                "Verification found {} difference(s):",
                t.mismatches.len()
            ))
        );
        for m in &t.mismatches {
            println!("    {m}");
        }
    }
    if let Some(id) = &t.backup {
        println!("  Backup: {id}");
        println!("  To undo: truelib backup restore {id}");
    }
}

/// Prints a [`ConvertOutcome`].
pub fn outcome(o: &ConvertOutcome, out: &Out) {
    println!(
        "{} {} ({} tracks){}",
        out.bold("Source:"),
        o.source,
        o.source_tracks,
        if o.dry_run { "   [dry run]" } else { "" }
    );
    for w in &o.warnings {
        out.warn(w);
    }
    if out.verbose {
        for tm in &o.timings {
            println!("  {:?}: {:.1} ms", tm.stage, tm.ms);
        }
    }
    for t in &o.targets {
        target(t, o.dry_run, out);
    }
    if o.dry_run {
        println!("\nDry run: nothing was written.");
    }
}

//! `truelib matrix`: what each format can store and what each pair of formats loses,
//! generated from the registered formats' capabilities via
//! [`truelib_transform::pair_losses`].

use std::fmt::Write as _;

use serde::Serialize;
use truelib_core::{
    Capabilities, ColorSupport, Format, GridSupport, Limit, LoopSupport, Registry, WriteMode,
};
use truelib_transform::pair_losses;

/// Formats whose writers are experimental: writing them needs `--experimental` (reads are
/// never gated). Playlists, rekordbox-xml, traktor and virtualdj are not listed.
pub const EXPERIMENTAL_WRITERS: &[&str] = &[
    "rekordbox-db",
    "rekordbox-usb",
    "serato",
    "engine",
    "mixxx",
    "djay",
    "djuced",
];

/// True if writing `id` requires `--experimental`.
pub fn is_experimental_writer(id: &str) -> bool {
    EXPERIMENTAL_WRITERS.contains(&id)
}

/// Feasibility of one conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Nothing is lost by design.
    Full,
    /// Possible, with losses.
    Lossy,
    /// Impossible: the source cannot be read or the target cannot be written.
    None,
}

impl Status {
    fn emoji(self) -> &'static str {
        match self {
            Status::Full => "✅",
            Status::Lossy => "⚠️",
            Status::None => "❌",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Status::Full => "ok",
            Status::Lossy => "lossy",
            Status::None => "--",
        }
    }
}

/// One cell of the pair grid.
#[derive(Debug, Clone, Serialize)]
pub struct Pair {
    /// Source format ID.
    pub from: String,
    /// Target format ID.
    pub to: String,
    /// Feasibility.
    pub status: Status,
    /// What is lost (empty unless `Lossy`).
    pub losses: Vec<String>,
}

/// All ordered pairs of registered formats.
pub fn pairs(registry: &Registry) -> Vec<Pair> {
    let mut out = Vec::new();
    for src in registry.iter() {
        for dst in registry.iter() {
            let (sc, dc) = (src.capabilities(), dst.capabilities());
            let (status, losses) = if !sc.read || !dc.write {
                (Status::None, Vec::new())
            } else {
                let l = pair_losses(sc, dc);
                (
                    if l.is_empty() {
                        Status::Full
                    } else {
                        Status::Lossy
                    },
                    l,
                )
            };
            out.push(Pair {
                from: src.id().to_string(),
                to: dst.id().to_string(),
                status,
                losses,
            });
        }
    }
    out
}

fn limit(l: Limit) -> String {
    match l {
        Limit::None => "none".into(),
        Limit::Max(n) => n.to_string(),
        Limit::Unlimited => "unlimited".into(),
    }
}

fn loops(l: LoopSupport) -> String {
    match l {
        LoopSupport::None => "none".into(),
        LoopSupport::MemoryOnly => "memory".into(),
        LoopSupport::HotAndMemory { max_hot, .. } => format!("hot ({max_hot}) + memory"),
    }
}

fn grid(g: GridSupport) -> &'static str {
    match g {
        GridSupport::None => "none",
        GridSupport::Constant => "constant",
        GridSupport::VariableNoBars => "variable (no bars)",
        GridSupport::VariableFromDownbeat => "variable (starts on a downbeat)",
        GridSupport::Variable => "variable",
    }
}

fn color(c: ColorSupport) -> String {
    match c {
        ColorSupport::None => "none".into(),
        ColorSupport::Palette(p) => format!("palette ({})", p.len()),
        ColorSupport::Rgb => "RGB".into(),
    }
}

fn yes(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

fn modes(c: &Capabilities) -> String {
    if c.write_modes.is_empty() {
        return "-".into();
    }
    c.write_modes
        .iter()
        .map(|m| match m {
            WriteMode::Create => "create",
            WriteMode::Upsert => "upsert",
            WriteMode::Replace => "replace",
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn notes(c: &Capabilities) -> String {
    let mut n = Vec::new();
    if c.writes_audio_files {
        n.push("modifies audio files (needs --yes)");
    }
    if c.requires_app_closed {
        n.push("app must be closed");
    }
    if n.is_empty() {
        "-".into()
    } else {
        n.join("; ")
    }
}

fn features_row(f: &dyn Format) -> Vec<String> {
    let c = f.capabilities();
    vec![
        format!("`{}`", f.id()),
        f.display_name().to_string(),
        yes(c.read).into(),
        yes(c.write).into(),
        modes(c),
        c.hot_cues.to_string(),
        limit(c.memory_cues),
        loops(c.loops),
        grid(c.grid).into(),
        color(c.cue_colors),
        color(c.track_colors),
        yes(c.folders).into(),
        yes(c.smart_playlists).into(),
        yes(c.rating).into(),
        yes(c.play_count).into(),
        {
            let n = notes(c);
            if c.write && is_experimental_writer(f.id().as_str()) {
                if n.is_empty() {
                    "experimental write (`--experimental`)".to_string()
                } else {
                    format!("{n}; experimental write (`--experimental`)")
                }
            } else {
                n
            }
        },
    ]
}

const FEATURE_HEADER: [&str; 16] = [
    "Format",
    "Name",
    "Read",
    "Write",
    "Write modes",
    "Hot cues",
    "Memory cues",
    "Loops",
    "Beat grid",
    "Cue colours",
    "Track colours",
    "Folders",
    "Smart playlists",
    "Rating",
    "Play count",
    "Notes",
];

fn md_row(cells: &[String]) -> String {
    format!("| {} |\n", cells.join(" | "))
}

/// The Markdown text of `docs/CAPABILITIES.md`.
pub fn markdown(registry: &Registry) -> String {
    let mut s = String::new();
    s.push_str("# Capability matrix\n\n");
    s.push_str(
        "<!-- Generated by `truelib matrix --markdown`. Do not edit by hand; regenerate with\n     \
         `cargo run -p truelib-cli -- matrix --markdown > docs/CAPABILITIES.md` -->\n\n",
    );
    s.push_str(
        "What each format can store, and what is lost when converting between formats with the \
         default fit policy. Generated from the capabilities the format crates declare.\n\n",
    );

    s.push_str("## What each format stores\n\n");
    s.push_str(&md_row(
        &FEATURE_HEADER
            .iter()
            .map(|h| h.to_string())
            .collect::<Vec<_>>(),
    ));
    s.push_str(&md_row(
        &FEATURE_HEADER
            .iter()
            .map(|_| "---".to_string())
            .collect::<Vec<_>>(),
    ));
    for f in registry.iter() {
        s.push_str(&md_row(&features_row(f)));
    }

    let all = pairs(registry);
    let ids: Vec<String> = registry.ids().iter().map(|i| i.to_string()).collect();
    s.push_str("\n## Conversions\n\n");
    s.push_str(
        "Rows are the source, columns the target. ✅ nothing lost by design, ⚠️ possible with \
         losses (see below), ❌ not possible (source cannot be read or target cannot be written).\n\n",
    );
    let mut header = vec!["from \\ to".to_string()];
    header.extend(ids.iter().map(|i| format!("`{i}`")));
    s.push_str(&md_row(&header));
    s.push_str(&md_row(
        &header.iter().map(|_| "---".to_string()).collect::<Vec<_>>(),
    ));
    for from in &ids {
        let mut row = vec![format!("`{from}`")];
        for to in &ids {
            let p = all.iter().find(|p| &p.from == from && &p.to == to);
            row.push(p.map_or("", |p| p.status.emoji()).to_string());
        }
        s.push_str(&md_row(&row));
    }

    s.push_str("\n## Losses by pair\n\n");
    let mut any = false;
    for from in &ids {
        let lossy: Vec<&Pair> = all
            .iter()
            .filter(|p| &p.from == from && p.status == Status::Lossy)
            .collect();
        if lossy.is_empty() {
            continue;
        }
        any = true;
        let _ = writeln!(s, "### From `{from}`\n");
        for p in lossy {
            let _ = writeln!(s, "- **→ `{}`**", p.to);
            for l in &p.losses {
                let _ = writeln!(s, "  - {l}");
            }
        }
        s.push('\n');
    }
    if !any {
        s.push_str("No conversion loses anything.\n");
    }
    s
}

/// Plain-text rendering for the terminal.
pub fn text(registry: &Registry, verbose: bool) -> String {
    let all = pairs(registry);
    let ids: Vec<String> = registry.ids().iter().map(|i| i.to_string()).collect();
    let w = ids.iter().map(|i| i.len()).max().unwrap_or(4).max(9);
    let mut s = String::new();
    let _ = writeln!(
        s,
        "Conversions (row = source, column = target): ok = nothing lost, lossy, -- = impossible\n"
    );
    let _ = write!(s, "{:w$}", "");
    for to in &ids {
        let _ = write!(s, " {to:>w$}");
    }
    s.push('\n');
    for from in &ids {
        let _ = write!(s, "{from:w$}");
        for to in &ids {
            let st = all
                .iter()
                .find(|p| &p.from == from && &p.to == to)
                .map_or("", |p| p.status.word());
            let _ = write!(s, " {st:>w$}");
        }
        s.push('\n');
    }
    if verbose {
        s.push_str("\nLosses:\n");
        for p in all.iter().filter(|p| p.status == Status::Lossy) {
            let _ = writeln!(s, "  {} -> {}", p.from, p.to);
            for l in &p.losses {
                let _ = writeln!(s, "      {l}");
            }
        }
    } else {
        s.push_str("\nUse -v for the losses of each pair, or --markdown for the full document.\n");
    }
    s
}

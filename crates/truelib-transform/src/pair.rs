//! [`pair_losses`]: static description of what is lost between two formats.

use truelib_core::{Capabilities, ColorSupport, CueKindTag, GridSupport, Limit, LoopSupport};

use crate::sink::kind_label;

/// What converting from a format with `src` capabilities to one with `dst` capabilities
/// loses, as short human-readable lines (for `truelib matrix`), assuming the default
/// [`FitPolicy`](crate::FitPolicy). Only features `src` can hold are mentioned; an empty
/// result means nothing is lost by design.
pub fn pair_losses(src: &Capabilities, dst: &Capabilities) -> Vec<String> {
    let mut out = Vec::new();
    cue_losses(src, dst, &mut out);
    if src.grid != GridSupport::None {
        match (src.grid, dst.grid) {
            (_, GridSupport::None) => out.push("beat grid: dropped (BPM kept)".into()),
            (
                GridSupport::Variable
                | GridSupport::VariableFromDownbeat
                | GridSupport::VariableNoBars,
                GridSupport::Constant,
            ) => out.push("beat grid: variable tempo reduced to one anchor + BPM".into()),
            (
                GridSupport::Variable | GridSupport::VariableFromDownbeat,
                GridSupport::VariableNoBars,
            ) => out.push("beat grid: positions in the bar dropped".into()),
            _ => {}
        }
    }
    color_loss(
        "track colours",
        src.track_colors,
        dst.track_colors,
        &mut out,
    );
    if src.rating && !dst.rating {
        out.push("rating: dropped".into());
    }
    if src.play_count && !dst.play_count {
        out.push("play count: dropped".into());
    }
    if src.folders && !dst.folders {
        out.push("folders: flattened into playlist names (\"Folder / Playlist\")".into());
    }
    if src.smart_playlists && !dst.smart_playlists {
        out.push("smart playlists: written as plain playlists of their tracks".into());
    }
    out
}

fn cue_losses(src: &Capabilities, dst: &Capabilities, out: &mut Vec<String>) {
    if !src.has_cues() {
        return;
    }
    if !dst.has_cues() {
        out.push("cues: all hot cues, memory cues and loops dropped".into());
        return;
    }
    let dst_memory = dst.memory_cues != Limit::None;
    let fate = if dst_memory {
        "become memory cues"
    } else {
        "are dropped"
    };
    if src.hot_cues > dst.hot_cues {
        if dst.hot_cues == 0 {
            out.push(format!("hot cues: format has none; hot cues {fate}"));
        } else {
            out.push(format!(
                "hot cues: {} slots instead of {}; cues in higher slots {fate}",
                dst.hot_cues, src.hot_cues
            ));
        }
    }
    let more_memory = match (src.memory_cues, dst.memory_cues) {
        (Limit::None, _) => false,
        (_, Limit::Unlimited) => false,
        (Limit::Unlimited, _) => true,
        (Limit::Max(a), Limit::Max(b)) => a > b,
        (Limit::Max(_), Limit::None) => true,
    };
    if more_memory {
        match dst.memory_cues {
            Limit::Max(n) if dst.hot_cues > 0 => out.push(format!(
                "memory cues: only the earliest {n} kept as such; the others and memory loops \
                 become hot cues while slots are free"
            )),
            Limit::Max(n) => out.push(format!("memory cues: only the earliest {n} kept")),
            _ => out.push("memory cues: dropped".into()),
        }
    }
    let src_loops = src.loops != LoopSupport::None && src.supports_cue_kind(CueKindTag::Loop);
    let dst_loops = dst.loops != LoopSupport::None && dst.supports_cue_kind(CueKindTag::Loop);
    if src_loops {
        if !dst_loops {
            out.push(if dst_memory {
                "loops: format has none; converted to cues at the loop start".into()
            } else {
                "loops: dropped".into()
            });
        } else {
            match (src.loops, dst.loops) {
                (LoopSupport::HotAndMemory { .. }, LoopSupport::MemoryOnly) => {
                    out.push("hot loops: become memory loops".into())
                }
                (
                    LoopSupport::HotAndMemory {
                        max_hot: a,
                        shares_slots: sa,
                    },
                    LoopSupport::HotAndMemory {
                        max_hot: b,
                        shares_slots: sb,
                    },
                ) => {
                    if b < a {
                        out.push(format!(
                            "hot loops: {b} slots instead of {a}; loops in higher slots become memory loops"
                        ));
                    }
                    if sb && !sa {
                        out.push(
                            "hot loops: share the hot cue slots; a loop on a taken slot becomes a memory loop"
                                .into(),
                        );
                    }
                }
                _ => {}
            }
        }
    }
    for &tag in src.cue_kinds {
        if matches!(tag, CueKindTag::Cue | CueKindTag::Loop) || dst.supports_cue_kind(tag) {
            continue;
        }
        let label = kind_label(tag);
        if dst_memory && dst.supports_cue_kind(CueKindTag::Cue) {
            out.push(format!(
                "{label} cues: become memory cues named \"{label}\""
            ));
        } else {
            out.push(format!("{label} cues: dropped"));
        }
    }
    if src.cue_names {
        if !dst.cue_names {
            out.push("cue names: dropped".into());
        } else if let Some(b) = dst.max_cue_name_len {
            if src.max_cue_name_len.is_none_or(|a| a > b) {
                out.push(format!("cue names: truncated to {b} characters"));
            }
        }
    }
    color_loss("cue colours", src.cue_colors, dst.cue_colors, out);
}

fn color_loss(what: &str, src: ColorSupport, dst: ColorSupport, out: &mut Vec<String>) {
    let src_has = match src {
        ColorSupport::None => false,
        ColorSupport::Palette(p) => !p.is_empty(),
        ColorSupport::Rgb => true,
    };
    if !src_has {
        return;
    }
    match dst {
        ColorSupport::Palette(p) if !p.is_empty() => {
            let same = matches!(src, ColorSupport::Palette(s) if s.iter().all(|c| p.contains(c)));
            if !same {
                out.push(format!(
                    "{what}: approximated to the nearest of {} palette colours",
                    p.len()
                ));
            }
        }
        ColorSupport::Rgb => {}
        _ => out.push(format!("{what}: dropped")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_core::WriteMode;
    use truelib_model::Rgb;

    const PALETTE: &[Rgb] = &[Rgb(255, 0, 0), Rgb(0, 255, 0)];

    fn rich() -> Capabilities {
        Capabilities {
            read: true,
            write: true,
            hot_cues: 8,
            memory_cues: Limit::Unlimited,
            loops: LoopSupport::HotAndMemory {
                max_hot: 8,
                shares_slots: false,
            },
            cue_kinds: CueKindTag::ALL,
            cue_names: true,
            grid: GridSupport::Variable,
            cue_colors: ColorSupport::Rgb,
            default_cue_colors: None,
            track_colors: ColorSupport::Rgb,
            rating: true,
            play_count: true,
            folders: true,
            smart_playlists: true,
            write_modes: &[WriteMode::Create],
            ..Capabilities::NONE
        }
    }

    #[test]
    fn identical_formats_lose_nothing() {
        assert!(pair_losses(&rich(), &rich()).is_empty());
        assert!(pair_losses(&Capabilities::NONE, &rich()).is_empty());
    }

    #[test]
    fn playlist_format_loses_everything() {
        let lines = pair_losses(&rich(), &Capabilities::NONE);
        let text = lines.join("\n");
        for needle in [
            "cues: all",
            "beat grid: dropped",
            "track colours: dropped",
            "rating",
            "play count",
            "folders",
            "smart playlists",
        ] {
            assert!(text.contains(needle), "{needle} missing in\n{text}");
        }
    }

    #[test]
    fn partial_downgrade() {
        let dst = Capabilities {
            hot_cues: 3,
            memory_cues: Limit::Max(10),
            loops: LoopSupport::MemoryOnly,
            cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
            max_cue_name_len: Some(16),
            grid: GridSupport::Constant,
            cue_colors: ColorSupport::Palette(PALETTE),
            default_cue_colors: None,
            ..rich()
        };
        let text = pair_losses(&rich(), &dst).join("\n");
        for needle in [
            "hot cues: 3 slots instead of 8",
            "earliest 10",
            "hot loops: become memory loops",
            "Fade In cues: become memory cues",
            "truncated to 16",
            "variable tempo",
            "cue colours: approximated",
        ] {
            assert!(text.contains(needle), "{needle} missing in\n{text}");
        }
        assert!(!text.contains("rating"));
    }
}

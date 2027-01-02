//! Capability descriptors: what a format can store (PLAN section 4.4).

use serde::Serialize;
use truelib_model::{CueKind, Rgb};

/// What a format can read, write and store. Formats keep one as a `static`/`const` and
/// return it from [`Format::capabilities`](crate::Format::capabilities).
///
/// truelib-transform fits a library to these capabilities before writing; the
/// `test_support` comparison only checks what is claimed here.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Capabilities {
    /// The format can be read.
    pub read: bool,
    /// The format can be written.
    pub write: bool,
    /// Maximum hot cue slots (0 = no hot cues).
    pub hot_cues: u8,
    /// How many memory (non-hot) cues a track can have. Memory loops do not count, except
    /// that `Limit::None` means no memory entries of any kind.
    pub memory_cues: Limit,
    /// Loop support.
    pub loops: LoopSupport,
    /// Cue kinds the format can store (see [`CueKindTag`]).
    pub cue_kinds: &'static [CueKindTag],
    /// Maximum cue name length in characters (`None` = unlimited or names unsupported).
    pub max_cue_name_len: Option<usize>,
    /// Process names of the DJ app, used by the app-running check (e.g. `"rekordbox.exe"`).
    pub process_names: &'static [&'static str],
    /// Beat grid support.
    pub grid: GridSupport,
    /// Cue colour support.
    pub cue_colors: ColorSupport,
    /// For formats that cannot store a cue without a colour (Serato): the colour of a hot or
    /// memory cue and of a loop that has none. `fit` fills it in (the cue then reads back with
    /// it; this is not a loss). `None`: cues without a colour stay without one.
    pub default_cue_colors: Option<(Rgb, Rgb)>,
    /// Track colour support.
    pub track_colors: ColorSupport,
    /// Cues can carry names.
    pub cue_names: bool,
    /// Star ratings are stored.
    pub rating: bool,
    /// Play counts are stored.
    pub play_count: bool,
    /// Playlist folders are supported (otherwise the tree is flattened).
    pub folders: bool,
    /// Smart playlists are stored natively (otherwise they are materialized).
    pub smart_playlists: bool,
    /// Writing modifies audio files (Serato tags live in the audio files).
    pub writes_audio_files: bool,
    /// The app must be closed while writing (database formats).
    pub requires_app_closed: bool,
    /// Supported write modes (empty when `write` is false).
    pub write_modes: &'static [WriteMode],
}

impl Capabilities {
    /// A format that supports nothing. Use it as the base of a struct update:
    /// `Capabilities { read: true, ..Capabilities::NONE }`.
    pub const NONE: Capabilities = Capabilities {
        read: false,
        write: false,
        hot_cues: 0,
        memory_cues: Limit::None,
        loops: LoopSupport::None,
        cue_kinds: &[],
        max_cue_name_len: None,
        process_names: &[],
        grid: GridSupport::None,
        cue_colors: ColorSupport::None,
        default_cue_colors: None,
        track_colors: ColorSupport::None,
        cue_names: false,
        rating: false,
        play_count: false,
        folders: false,
        smart_playlists: false,
        writes_audio_files: false,
        requires_app_closed: false,
        write_modes: &[],
    };

    /// What both formats can store: the capabilities to compare under when a library
    /// written as `self` is verified by re-reading it as `other` (see
    /// `WriteReport::verify_format`). Counts and levels take the smaller side, flags are
    /// ANDed, cue kinds are the common ones. Identity fields (`process_names`,
    /// `write_modes`, `writes_audio_files`, `requires_app_closed`) are `self`'s. Two
    /// different colour palettes cannot be intersected; `self`'s is kept.
    ///
    /// If the cue kinds differ this leaks one small slice (`cue_kinds` is `'static`);
    /// callers do this once per verified write.
    pub fn intersection(&self, other: &Capabilities) -> Capabilities {
        let kinds: Vec<CueKindTag> = self
            .cue_kinds
            .iter()
            .copied()
            .filter(|k| other.supports_cue_kind(*k))
            .collect();
        let cue_kinds: &'static [CueKindTag] = if kinds.len() == self.cue_kinds.len() {
            self.cue_kinds
        } else {
            Box::leak(kinds.into_boxed_slice())
        };
        let color = |a: ColorSupport, b: ColorSupport| match (a, b) {
            (ColorSupport::None, _) | (_, ColorSupport::None) => ColorSupport::None,
            (ColorSupport::Rgb, x) => x,
            (x, _) => x,
        };
        let loops = match (self.loops, other.loops) {
            (LoopSupport::None, _) | (_, LoopSupport::None) => LoopSupport::None,
            (LoopSupport::MemoryOnly, _) | (_, LoopSupport::MemoryOnly) => LoopSupport::MemoryOnly,
            (
                LoopSupport::HotAndMemory {
                    max_hot: a,
                    shares_slots: sa,
                },
                LoopSupport::HotAndMemory {
                    max_hot: b,
                    shares_slots: sb,
                },
            ) => LoopSupport::HotAndMemory {
                max_hot: a.min(b),
                shares_slots: sa || sb,
            },
        };
        let memory_cues = match (self.memory_cues, other.memory_cues) {
            (Limit::None, _) | (_, Limit::None) => Limit::None,
            (Limit::Max(a), Limit::Max(b)) => Limit::Max(a.min(b)),
            (Limit::Max(a), Limit::Unlimited) | (Limit::Unlimited, Limit::Max(a)) => Limit::Max(a),
            (Limit::Unlimited, Limit::Unlimited) => Limit::Unlimited,
        };
        let grid = match (self.grid, other.grid) {
            (GridSupport::None, _) | (_, GridSupport::None) => GridSupport::None,
            (GridSupport::Constant, _) | (_, GridSupport::Constant) => GridSupport::Constant,
            (GridSupport::VariableNoBars, _) | (_, GridSupport::VariableNoBars) => {
                GridSupport::VariableNoBars
            }
            (GridSupport::VariableFromDownbeat, _) | (_, GridSupport::VariableFromDownbeat) => {
                GridSupport::VariableFromDownbeat
            }
            _ => GridSupport::Variable,
        };
        Capabilities {
            read: self.read && other.read,
            write: self.write && other.write,
            hot_cues: self.hot_cues.min(other.hot_cues),
            memory_cues,
            loops,
            cue_kinds,
            max_cue_name_len: match (self.max_cue_name_len, other.max_cue_name_len) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
            process_names: self.process_names,
            grid,
            cue_colors: color(self.cue_colors, other.cue_colors),
            default_cue_colors: self.default_cue_colors,
            track_colors: color(self.track_colors, other.track_colors),
            cue_names: self.cue_names && other.cue_names,
            rating: self.rating && other.rating,
            play_count: self.play_count && other.play_count,
            folders: self.folders && other.folders,
            smart_playlists: self.smart_playlists && other.smart_playlists,
            writes_audio_files: self.writes_audio_files,
            requires_app_closed: self.requires_app_closed,
            write_modes: self.write_modes,
        }
    }

    /// True if cues of this kind can be stored.
    pub fn supports_cue_kind(&self, kind: CueKindTag) -> bool {
        self.cue_kinds.contains(&kind)
    }

    /// True if this write mode is supported.
    pub fn supports_write_mode(&self, mode: WriteMode) -> bool {
        self.write_modes.contains(&mode)
    }

    /// True if the format can store any cue at all (hot, memory or loop).
    pub fn has_cues(&self) -> bool {
        self.hot_cues > 0 || self.memory_cues != Limit::None || self.loops != LoopSupport::None
    }
}

impl Default for Capabilities {
    fn default() -> Self {
        Capabilities::NONE
    }
}

/// A count limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Limit {
    /// Not supported (zero allowed).
    None,
    /// At most this many.
    Max(u32),
    /// No limit.
    Unlimited,
}

impl Limit {
    /// True if `n` items fit within the limit.
    pub fn allows(self, n: usize) -> bool {
        match self {
            Limit::None => n == 0,
            Limit::Max(max) => n <= max as usize,
            Limit::Unlimited => true,
        }
    }
}

/// Loop support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum LoopSupport {
    /// No loops.
    None,
    /// Loops only as memory (non-hot) entries.
    MemoryOnly,
    /// Hot loops and memory loops.
    HotAndMemory {
        /// Maximum hot loop slots.
        max_hot: u8,
        /// Hot loops use the same slots as hot cues (rekordbox) rather than their own
        /// (Serato).
        shares_slots: bool,
    },
}

/// Beat grid support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum GridSupport {
    /// No grid.
    None,
    /// One anchor + one BPM.
    Constant,
    /// Every beat, so any tempo changes, but no bar positions.
    VariableNoBars,
    /// Several markers with their own BPM, but no bar positions: bars are counted from the
    /// first marker, which is always a downbeat.
    VariableFromDownbeat,
    /// Several markers with their own BPM (variable tempo).
    Variable,
}

/// Colour support for cues or tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ColorSupport {
    /// No colours.
    None,
    /// Only the colours of this fixed palette.
    Palette(&'static [Rgb]),
    /// Any 24-bit RGB colour.
    Rgb,
}

/// Field-less tag of [`CueKind`], used to list supported cue kinds in [`Capabilities`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum CueKindTag {
    /// [`CueKind::Cue`].
    Cue,
    /// [`CueKind::Loop`].
    Loop,
    /// [`CueKind::Load`].
    Load,
    /// [`CueKind::FadeIn`].
    FadeIn,
    /// [`CueKind::FadeOut`].
    FadeOut,
    /// [`CueKind::Intro`].
    Intro,
    /// [`CueKind::Outro`].
    Outro,
    /// [`CueKind::Jump`].
    Jump,
}

impl CueKindTag {
    /// Every tag, in declaration order.
    pub const ALL: &'static [CueKindTag] = &[
        CueKindTag::Cue,
        CueKindTag::Loop,
        CueKindTag::Load,
        CueKindTag::FadeIn,
        CueKindTag::FadeOut,
        CueKindTag::Intro,
        CueKindTag::Outro,
        CueKindTag::Jump,
    ];

    /// The tag of a cue kind.
    pub fn of(kind: &CueKind) -> CueKindTag {
        match kind {
            CueKind::Cue => CueKindTag::Cue,
            CueKind::Loop => CueKindTag::Loop,
            CueKind::Load => CueKindTag::Load,
            CueKind::FadeIn => CueKindTag::FadeIn,
            CueKind::FadeOut => CueKindTag::FadeOut,
            CueKind::Intro => CueKindTag::Intro,
            CueKind::Outro => CueKindTag::Outro,
            CueKind::Jump { .. } => CueKindTag::Jump,
        }
    }
}

impl From<&CueKind> for CueKindTag {
    fn from(kind: &CueKind) -> Self {
        CueKindTag::of(kind)
    }
}

/// How a writer treats an existing target (PLAN section 4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
pub enum WriteMode {
    /// Produce a fresh library file (XML exports, playlists).
    Create,
    /// Modify an existing library in place. Must preserve rows/attributes not in the model.
    Upsert,
    /// Like [`WriteMode::Upsert`], but may delete tracks, cues and playlists that are not in
    /// the source (`--mode replace`).
    Replace,
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::Ms;

    #[test]
    fn cue_kind_tag_covers_all_kinds() {
        let kinds = [
            CueKind::Cue,
            CueKind::Loop,
            CueKind::Load,
            CueKind::FadeIn,
            CueKind::FadeOut,
            CueKind::Intro,
            CueKind::Outro,
            CueKind::Jump { target: Ms(1.0) },
        ];
        let tags: Vec<_> = kinds.iter().map(CueKindTag::from).collect();
        assert_eq!(tags, CueKindTag::ALL);
    }

    #[test]
    fn limits_and_helpers() {
        assert!(Limit::None.allows(0));
        assert!(!Limit::None.allows(1));
        assert!(Limit::Max(3).allows(3));
        assert!(!Limit::Max(3).allows(4));
        assert!(Limit::Unlimited.allows(usize::MAX));

        let caps = Capabilities {
            hot_cues: 8,
            cue_kinds: &[CueKindTag::Cue],
            write_modes: &[WriteMode::Create],
            ..Capabilities::NONE
        };
        assert!(caps.has_cues());
        assert!(caps.supports_cue_kind(CueKindTag::Cue));
        assert!(!caps.supports_cue_kind(CueKindTag::Loop));
        assert!(caps.supports_write_mode(WriteMode::Create));
        assert!(!caps.supports_write_mode(WriteMode::Upsert));
        assert!(!caps.supports_write_mode(WriteMode::Replace));
        let db = Capabilities {
            write_modes: &[WriteMode::Upsert, WriteMode::Replace],
            ..Capabilities::NONE
        };
        assert!(db.supports_write_mode(WriteMode::Replace));
        assert!(!db.supports_write_mode(WriteMode::Create));
        assert!(!Capabilities::default().has_cues());
    }

    #[test]
    fn intersection_takes_the_common_subset() {
        let a = Capabilities {
            hot_cues: 8,
            memory_cues: Limit::Unlimited,
            cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
            rating: true,
            grid: GridSupport::Variable,
            cue_colors: ColorSupport::Rgb,
            default_cue_colors: None,
            ..Capabilities::NONE
        };
        let b = Capabilities {
            hot_cues: 4,
            memory_cues: Limit::Max(10),
            cue_kinds: &[CueKindTag::Cue, CueKindTag::Intro],
            grid: GridSupport::Constant,
            ..Capabilities::NONE
        };
        let i = a.intersection(&b);
        assert_eq!(i.hot_cues, 4);
        assert_eq!(i.memory_cues, Limit::Max(10));
        assert_eq!(i.cue_kinds, &[CueKindTag::Cue]);
        assert!(!i.rating);
        assert_eq!(i.grid, GridSupport::Constant);
        assert_eq!(i.cue_colors, ColorSupport::None);
        assert_eq!(a.intersection(&a), a);
    }
}

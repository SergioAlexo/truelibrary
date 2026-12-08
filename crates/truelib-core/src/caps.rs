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
    /// How many memory (non-hot) cues a track can have.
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
}

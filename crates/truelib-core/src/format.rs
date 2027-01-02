//! The [`Format`] trait every format adapter implements (PLAN section 4.4).

use std::path::PathBuf;

use truelib_model::{Codec, FormatId, Library};

use crate::{
    Capabilities, Location, ReadOptions, TimingFrame, TruelibError, WriteOptions, WriteReport,
};

/// A DJ library or playlist format.
///
/// Writer contract: a writer receives a library **already fitted** to its
/// [`capabilities`](Format::capabilities) by truelib-transform, but must still validate and
/// push anything it cannot write into [`WriteReport::losses`]. Upsert writers match tracks
/// by canonical path (truelib-paths) and never delete tracks, cues or playlists they did not
/// create.
pub trait Format: Send + Sync {
    /// Stable kebab-case ID used on the CLI (`"rekordbox-xml"`, `"traktor"`, ...).
    fn id(&self) -> FormatId;

    /// Human-readable name (`"rekordbox XML"`).
    fn display_name(&self) -> &'static str;

    /// What this format can store.
    fn capabilities(&self) -> &Capabilities;

    /// Default install/library locations that exist on this machine.
    fn detect(&self) -> Vec<Location>;

    /// Reads a library.
    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError>;

    /// Every file [`write`](Format::write) would modify for this library and location, so the
    /// pipeline can back them up first. Serato returns the audio files.
    fn files_touched(&self, lib: &Library, loc: &Location) -> Vec<PathBuf>;

    /// The files [`write`](Format::write) would really change with these options: created,
    /// modified or deleted. The pipeline backs these up; a path that does not exist yet is
    /// recorded as such, so restoring removes it. Defaults to
    /// [`files_touched`](Format::files_touched); formats with many files should leave out
    /// those that stay as they are. Must not write anything.
    ///
    /// # Errors
    /// Any error `write` would report before it changes the first file.
    fn files_changed(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<Vec<PathBuf>, TruelibError> {
        let _ = opts;
        Ok(self.files_touched(lib, loc))
    }

    /// Writes a library.
    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError>;

    /// The timing frame this format's positions use for a codec (see [`TimingFrame`]).
    /// Defaults to [`TimingFrame::Gapless`].
    fn timing_frame(&self, codec: Codec) -> TimingFrame {
        let _ = codec;
        TimingFrame::Gapless
    }
}

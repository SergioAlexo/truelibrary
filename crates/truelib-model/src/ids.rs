//! Identifiers: track indices and format IDs.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt;

/// Index of a track in [`crate::Library::tracks`] (`tracks[id.0]`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct TrackId(pub u32);

impl TrackId {
    /// The id as a `Vec` index.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Stable kebab-case format identifier used on the CLI and as the key of
/// [`crate::Track::source_ids`] (see AGENTS.md "Conventions").
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FormatId(pub Cow<'static, str>);

impl FormatId {
    /// rekordbox XML (`rekordbox.xml`).
    pub const REKORDBOX_XML: FormatId = FormatId::new("rekordbox-xml");
    /// rekordbox database (`master.db`).
    pub const REKORDBOX_DB: FormatId = FormatId::new("rekordbox-db");
    /// rekordbox USB / CDJ export (`export.pdb`).
    pub const REKORDBOX_USB: FormatId = FormatId::new("rekordbox-usb");
    /// Traktor `collection.nml`.
    pub const TRAKTOR: FormatId = FormatId::new("traktor");
    /// Serato (`_Serato_` database, crates, GEOB tags).
    pub const SERATO: FormatId = FormatId::new("serato");
    /// VirtualDJ `database.xml`.
    pub const VIRTUALDJ: FormatId = FormatId::new("virtualdj");
    /// Engine DJ `m.db`.
    pub const ENGINE: FormatId = FormatId::new("engine");
    /// Mixxx `mixxxdb.sqlite`.
    pub const MIXXX: FormatId = FormatId::new("mixxx");
    /// djay Pro.
    pub const DJAY: FormatId = FormatId::new("djay");
    /// DJUCED.
    pub const DJUCED: FormatId = FormatId::new("djuced");
    /// M3U / M3U8 playlists.
    pub const M3U: FormatId = FormatId::new("m3u");
    /// PLS playlists.
    pub const PLS: FormatId = FormatId::new("pls");
    /// XSPF playlists.
    pub const XSPF: FormatId = FormatId::new("xspf");
    /// iTunes / Music Library XML.
    pub const ITUNES_XML: FormatId = FormatId::new("itunes-xml");

    /// A format id from a static string (usable in `const`).
    pub const fn new(id: &'static str) -> FormatId {
        FormatId(Cow::Borrowed(id))
    }

    /// The id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for FormatId {
    fn from(s: String) -> Self {
        FormatId(Cow::Owned(s))
    }
}

impl From<&'static str> for FormatId {
    fn from(s: &'static str) -> Self {
        FormatId::new(s)
    }
}

impl fmt::Display for FormatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_id_eq_and_serde() {
        assert_eq!(FormatId::from("traktor".to_string()), FormatId::TRAKTOR);
        assert_eq!(FormatId::TRAKTOR.as_str(), "traktor");
        assert_eq!(FormatId::REKORDBOX_XML.to_string(), "rekordbox-xml");
        let json = serde_json::to_string(&FormatId::ENGINE).unwrap();
        assert_eq!(json, "\"engine\"");
        let back: FormatId = serde_json::from_str(&json).unwrap();
        assert_eq!(back, FormatId::ENGINE);
        assert_eq!(TrackId(7).index(), 7);
    }
}

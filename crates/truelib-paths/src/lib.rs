//! Path normalisation, per-app path encodings, `--map-path` remapping and track matching.
//!
//! Owning task: T05 (see `docs/plan/tasks/`). Every format crate goes through this crate
//! for paths; never hand-roll URL or `VOLUME` encoding.
//!
//! # The canonical path
//!
//! [`CanonicalPath`] is an absolute, normalised path (style detected from the string, not
//! the host OS; Windows `\`, upper-case drive; POSIX `/`; Unicode NFC; no trailing
//! separator) that also keeps the string it was read from ([`CanonicalPath::original`]).
//! Readers store `cp.to_disk_path()` (the same path, but with the names as the disk spells them
//! if those are not NFC) in [`truelib_model::TrackLocation::path`] and the native
//! string in `TrackLocation::original`. Writers do
//! `CanonicalPath::from_path(&track.location.path)?` and call the encoder for their app.
//!
//! # Which function each app uses
//!
//! | App / file | Field | Read (decode) | Write (encode) |
//! |---|---|---|---|
//! | rekordbox XML | `TRACK/@Location` (`file://localhost/C:/a%20b.mp3`) | [`rekordbox::decode`] | [`rekordbox::encode`] |
//! | iTunes / Music XML | `Location` (`file://localhost/...`) | [`itunes::decode`] | [`itunes::encode`] |
//! | Traktor NML | `LOCATION VOLUME/DIR/FILE` | [`traktor::decode`] | [`traktor::encode`] → [`traktor::TraktorLocation`] |
//! | Traktor NML | `PRIMARYKEY KEY` (`C:/:Music/:a.mp3`) | [`traktor::decode_primary_key`] | [`traktor::encode_primary_key`] |
//! | Serato | `pfil` / `ptrk` (relative to the drive root) | [`serato::decode`] | [`serato::encode`]; pick the database with [`serato::drive_root`] |
//! | VirtualDJ | `Song/@FilePath` (native absolute) | [`virtualdj::decode`] | [`virtualdj::encode`] |
//! | Engine DJ | `Track.path` (relative to `Engine Library`) | [`engine::decode`] | [`engine::encode`]; USB dir via [`engine::usb_library_dir`] |
//! | Mixxx | `track_locations.location` (`C:/Music/a.mp3`) | [`mixxx::decode`] | [`mixxx::encode`] |
//! | M3U / M3U8 | entry line | [`m3u::decode`] | [`m3u::encode`] with [`EntryMode`] |
//! | PLS | `FileN=` | [`pls::decode`] | [`pls::encode`] with [`EntryMode`] |
//! | XSPF | `<location>` (`file:///...` or relative ref) | [`xspf::decode`] | [`xspf::encode`] with [`EntryMode`] |
//! | anything else with `file:` URLs | | [`file_url::decode`] | [`file_url::encode`] with [`FileUrlHost`] |
//!
//! Decoders return the canonical path with `original()` set to the stored string; XML
//! escaping/unescaping is the caller's job. All encoders and decoders are pure string
//! functions (no disk access), so Windows and macOS libraries can be handled on any host.
//!
//! # Remapping, matching, disk checks
//!
//! - [`PathMap`]: ordered `--map-path FROM=TO` prefix rewrites (case-insensitive for
//!   Windows `FROM`); [`PathMap::apply_to_library`] rewrites a library and reports missing
//!   files.
//! - [`TrackMatcher`]: maps source tracks to target tracks (exact path → mapped path →
//!   name + size → artist + title + duration), with confidence and an ambiguity list.
//!   Ambiguous tracks are never matched.
//! - [`FsCache`] / [`exists_cached`]: memoised `exists` / file size for large libraries.
//!
//! ```
//! use truelib_paths::{rekordbox, traktor, CanonicalPath};
//! let p = rekordbox::decode("file://localhost/C:/Music/Sub/a%20b.mp3").unwrap();
//! assert_eq!(p.as_str(), r"C:\Music\Sub\a b.mp3");
//! let l = traktor::encode(&p, traktor::MAC_SYSTEM_VOLUME).unwrap();
//! assert_eq!((l.volume.as_str(), l.dir.as_str()), ("C:", "/:Music/:Sub/:"));
//! ```

#![warn(missing_docs)]

mod canonical;
mod disk;
pub mod engine;
pub mod file_url;
mod fs_cache;
mod matcher;
mod pathmap;
mod playlist;
pub mod serato;
mod simple;
pub mod traktor;

pub use canonical::{CanonicalPath, PathError, PathStyle};
pub use file_url::FileUrlHost;
pub use fs_cache::{exists_cached, global_cache, FsCache};
pub use matcher::{Ambiguity, MatchKind, MatchReport, TrackMatch, TrackMatcher};
pub use pathmap::{MissingPath, PathMap, PathMapReport, PathMapRule};
pub use playlist::{m3u, pls, xspf, EntryMode};
pub use simple::{itunes, mixxx, rekordbox, virtualdj};

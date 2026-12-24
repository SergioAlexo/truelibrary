//! The format registry, filled by truelib-cli from every format crate's `formats()`.

use truelib_model::FormatId;

use crate::{Format, Location};

/// All known formats, in registration order.
#[derive(Default)]
pub struct Registry {
    /// The registered formats.
    pub formats: Vec<Box<dyn Format>>,
}

impl Registry {
    /// A registry holding these formats.
    pub fn new(formats: Vec<Box<dyn Format>>) -> Registry {
        Registry { formats }
    }

    /// Adds formats (e.g. one crate's `formats()`).
    pub fn extend(&mut self, formats: impl IntoIterator<Item = Box<dyn Format>>) {
        self.formats.extend(formats);
    }

    /// The format with this ID (first registered wins).
    pub fn get(&self, id: &str) -> Option<&dyn Format> {
        self.formats
            .iter()
            .find(|f| f.id().as_str() == id)
            .map(|f| f.as_ref())
    }

    /// IDs of all formats, in registration order.
    pub fn ids(&self) -> Vec<FormatId> {
        self.formats.iter().map(|f| f.id()).collect()
    }

    /// Iterates over the registered formats.
    pub fn iter(&self) -> impl Iterator<Item = &dyn Format> {
        self.formats.iter().map(|f| f.as_ref())
    }

    /// Runs [`Format::detect`] on every format; returns each found location with its format.
    pub fn detect_all(&self) -> Vec<(FormatId, Location)> {
        self.formats
            .iter()
            .flat_map(|f| {
                let id = f.id();
                f.detect().into_iter().map(move |loc| (id.clone(), loc))
            })
            .collect()
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry")
            .field("formats", &self.ids())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Capabilities, CueKindTag, GridSupport, Limit, ReadOptions, TimingFrame, TruelibError,
        WriteMode, WriteOptions, WriteReport,
    };
    use std::path::PathBuf;
    use std::sync::Mutex;
    use truelib_model::{Codec, Library, SourceInfo};

    static DUMMY_CAPS: Capabilities = Capabilities {
        read: true,
        write: true,
        hot_cues: 8,
        memory_cues: Limit::Unlimited,
        cue_kinds: &[CueKindTag::Cue],
        grid: GridSupport::Constant,
        write_modes: &[WriteMode::Create],
        ..Capabilities::NONE
    };

    /// In-memory format: `write` stores the library, `read` returns it.
    struct Dummy {
        id: &'static str,
        stored: Mutex<Option<Library>>,
    }

    impl Dummy {
        fn boxed(id: &'static str) -> Box<dyn Format> {
            Box::new(Dummy {
                id,
                stored: Mutex::new(None),
            })
        }
    }

    impl Format for Dummy {
        fn id(&self) -> FormatId {
            FormatId::new(self.id)
        }
        fn display_name(&self) -> &'static str {
            "Dummy"
        }
        fn capabilities(&self) -> &Capabilities {
            &DUMMY_CAPS
        }
        fn detect(&self) -> Vec<Location> {
            vec![Location::file(format!("/dummy/{}.lib", self.id)).with_label("default")]
        }
        fn read(&self, loc: &Location, _opts: &ReadOptions) -> Result<Library, TruelibError> {
            let guard = self
                .stored
                .lock()
                .map_err(|_| TruelibError::Other("poisoned".into()))?;
            let mut lib = guard
                .clone()
                .ok_or_else(|| TruelibError::NotFound(loc.path.display().to_string()))?;
            lib.source = SourceInfo {
                format: Some(self.id()),
                path: Some(loc.path.clone()),
                ..SourceInfo::default()
            };
            Ok(lib)
        }
        fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
            vec![loc.path.clone()]
        }
        fn write(
            &self,
            lib: &Library,
            loc: &Location,
            opts: &WriteOptions,
        ) -> Result<WriteReport, TruelibError> {
            let mut report = WriteReport {
                files_written: vec![loc.path.clone()],
                tracks_written: lib.tracks.len(),
                playlists_written: lib.all_playlists_flat().len(),
                losses: Vec::new(),
                notes: Vec::new(),
                verify_format: None,
                ..WriteReport::default()
            };
            if !opts.dry_run {
                *self
                    .stored
                    .lock()
                    .map_err(|_| TruelibError::Other("poisoned".into()))? = Some(lib.clone());
            } else {
                report.files_written.clear();
            }
            Ok(report)
        }
        fn timing_frame(&self, codec: Codec) -> TimingFrame {
            match codec {
                Codec::Mp3 => TimingFrame::Mp3EncoderDelayIncluded,
                _ => TimingFrame::Gapless,
            }
        }
    }

    fn registry() -> Registry {
        let mut r = Registry::new(vec![Dummy::boxed("dummy-a")]);
        r.extend(vec![Dummy::boxed("dummy-b")]);
        r
    }

    #[test]
    fn get_and_ids() {
        let r = registry();
        assert_eq!(
            r.ids(),
            vec![FormatId::new("dummy-a"), FormatId::new("dummy-b")]
        );
        assert_eq!(
            r.get("dummy-b").map(|f| f.id()),
            Some(FormatId::new("dummy-b"))
        );
        assert!(r.get("nope").is_none());
        assert_eq!(r.iter().count(), 2);
        assert!(format!("{r:?}").contains("dummy-b"));
    }

    #[test]
    fn detect_all_tags_each_location() {
        let found = registry().detect_all();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0, FormatId::new("dummy-a"));
        assert_eq!(found[1].1.path, PathBuf::from("/dummy/dummy-b.lib"));
        assert_eq!(found[1].1.label.as_deref(), Some("default"));
    }

    #[test]
    fn round_trip_through_dummy() {
        let r = registry();
        let f = r.get("dummy-a").expect("registered");
        let loc = Location::file("/dummy/out.lib");
        assert!(matches!(
            f.read(&loc, &ReadOptions::default()),
            Err(TruelibError::NotFound(_))
        ));

        let mut lib = Library::default();
        lib.add_track(truelib_model::Track::default());
        let dry = f
            .write(
                &lib,
                &loc,
                &WriteOptions {
                    dry_run: true,
                    ..WriteOptions::default()
                },
            )
            .expect("dry run");
        assert!(dry.files_written.is_empty());
        assert!(f.read(&loc, &ReadOptions::default()).is_err());

        let report = f
            .write(&lib, &loc, &WriteOptions::default())
            .expect("write");
        assert_eq!(report.tracks_written, 1);
        assert_eq!(f.files_touched(&lib, &loc), vec![loc.path.clone()]);
        let back = f.read(&loc, &ReadOptions::default()).expect("read");
        crate::test_support::assert_library_eq_under(f.capabilities(), &lib, &back);
        assert_eq!(back.source.format, Some(FormatId::new("dummy-a")));

        assert_eq!(
            f.timing_frame(Codec::Mp3),
            TimingFrame::Mp3EncoderDelayIncluded
        );
        assert_eq!(f.timing_frame(Codec::Flac), TimingFrame::Gapless);
    }
}

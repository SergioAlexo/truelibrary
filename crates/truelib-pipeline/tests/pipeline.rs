//! Integration tests with fake JSON-file formats. Everything happens in temp dirs.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use truelib_core::{
    io::atomic_write, test_support::library_diffs_under, Capabilities, ColorSupport, CueKindTag,
    CuePolicy, Format, GridSupport, Limit, Location, LoopSupport, ReadOptions, Registry,
    TruelibError, WriteMode, WriteOptions, WriteReport,
};
use truelib_model::{Cue, CueKind, FormatId, Library, Ms, Node, Track, TrackId};
use truelib_pipeline::{
    needs_confirmation, CancelToken, ConvertRequest, NoProgress, Pipeline, ProcessLister,
};

const ALL_MODES: &[WriteMode] = &[WriteMode::Create, WriteMode::Upsert, WriteMode::Replace];

static RICH: Capabilities = Capabilities {
    read: true,
    write: true,
    hot_cues: 8,
    memory_cues: Limit::Unlimited,
    loops: LoopSupport::HotAndMemory {
        max_hot: 8,
        shares_slots: false,
    },
    cue_kinds: CueKindTag::ALL,
    max_cue_name_len: None,
    process_names: &["FakeDJ.exe", "FakeDJ"],
    grid: GridSupport::Variable,
    cue_colors: ColorSupport::Rgb,
    default_cue_colors: None,
    track_colors: ColorSupport::Rgb,
    cue_names: true,
    rating: true,
    play_count: true,
    folders: true,
    smart_playlists: true,
    writes_audio_files: false,
    requires_app_closed: true,
    write_modes: ALL_MODES,
};

static NO_RATING: Capabilities = Capabilities {
    rating: false,
    ..RICH
};

/// One memory cue, like Mixxx's main cue.
static ONE_MEMORY: Capabilities = Capabilities {
    memory_cues: Limit::Max(1),
    loops: LoopSupport::HotAndMemory {
        max_hot: 8,
        shares_slots: true,
    },
    ..RICH
};

static AUDIO: Capabilities = Capabilities {
    writes_audio_files: true,
    process_names: &[],
    ..RICH
};

/// A format storing the library as JSON in one file.
struct JsonFormat {
    id: &'static str,
    caps: &'static Capabilities,
    /// Drops every cue when writing (to test verification).
    lossy: bool,
    reads: Arc<AtomicUsize>,
    /// Reported as `WriteReport::verify_format`.
    verify_with: Option<&'static str>,
    /// `read` always fails (a format whose output cannot be read back as itself).
    unreadable: bool,
    /// `read` drops ratings (a format that cannot hold them).
    strips_rating: bool,
    /// Writes to `<path><suffix>` instead of the requested path and reports that.
    write_suffix: Option<&'static str>,
    /// What `files_changed` reports, when it is less than `files_touched`.
    changes: Option<Vec<PathBuf>>,
    /// Counts reads that had `include_drive_databases` set.
    drive_reads: Arc<AtomicUsize>,
}

impl JsonFormat {
    fn plain(id: &'static str, caps: &'static Capabilities) -> JsonFormat {
        JsonFormat {
            id,
            caps,
            lossy: false,
            reads: Arc::new(AtomicUsize::new(0)),
            verify_with: None,
            unreadable: false,
            strips_rating: false,
            write_suffix: None,
            changes: None,
            drive_reads: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn boxed(id: &'static str, caps: &'static Capabilities, lossy: bool) -> Box<dyn Format> {
        Box::new(JsonFormat {
            id,
            caps,
            lossy,
            reads: Arc::new(AtomicUsize::new(0)),
            verify_with: None,
            unreadable: false,
            strips_rating: false,
            write_suffix: None,
            changes: None,
            drive_reads: Arc::new(AtomicUsize::new(0)),
        })
    }
}

impl Format for JsonFormat {
    fn id(&self) -> FormatId {
        FormatId::new(self.id)
    }
    fn display_name(&self) -> &'static str {
        "Fake JSON"
    }
    fn capabilities(&self) -> &Capabilities {
        self.caps
    }
    fn detect(&self) -> Vec<Location> {
        Vec::new()
    }
    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if opts.include_drive_databases {
            self.drive_reads.fetch_add(1, Ordering::SeqCst);
        }
        if self.unreadable {
            return Err(TruelibError::parse(self.id(), "cannot read its own output"));
        }
        let bytes = fs::read(&loc.path)
            .map_err(|_| TruelibError::NotFound(loc.path.display().to_string()))?;
        let mut lib: Library = serde_json::from_slice(&bytes)
            .map_err(|e| TruelibError::parse(self.id(), e.to_string()))?;
        if self.strips_rating {
            for t in &mut lib.tracks {
                t.rating = None;
            }
        }
        Ok(lib)
    }
    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        vec![loc.path.clone()]
    }
    fn files_changed(
        &self,
        lib: &Library,
        loc: &Location,
        _opts: &WriteOptions,
    ) -> Result<Vec<PathBuf>, TruelibError> {
        Ok(match &self.changes {
            Some(c) => c.clone(),
            None => self.files_touched(lib, loc),
        })
    }
    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        assert!(
            !opts.dry_run,
            "the pipeline must not call write on a dry run"
        );
        let mut lib = lib.clone();
        if self.lossy {
            for t in &mut lib.tracks {
                t.cues.clear();
            }
        }
        let json =
            serde_json::to_vec_pretty(&lib).map_err(|e| TruelibError::Other(e.to_string()))?;
        let mut path = loc.path.clone().into_os_string();
        path.push(self.write_suffix.unwrap_or(""));
        let path = PathBuf::from(path);
        atomic_write(&path, json)?;
        Ok(WriteReport {
            files_written: vec![path],
            tracks_written: lib.tracks.len(),
            playlists_written: lib.all_playlists_flat().len(),
            losses: Vec::new(),
            notes: vec!["fake note".into()],
            verify_format: self.verify_with.map(FormatId::new),
            ..WriteReport::default()
        })
    }
}

struct FakeProcesses(Vec<&'static str>);

impl ProcessLister for FakeProcesses {
    fn process_names(&self) -> Vec<String> {
        self.0.iter().map(|s| s.to_string()).collect()
    }
}

struct Env {
    tmp: tempfile::TempDir,
    registry: Registry,
}

impl Env {
    fn new() -> Env {
        Env {
            tmp: tempfile::tempdir().expect("tempdir"),
            registry: Registry::new(vec![
                JsonFormat::boxed("fake-a", &RICH, false),
                JsonFormat::boxed("fake-b", &RICH, false),
                JsonFormat::boxed("fake-one-memory", &ONE_MEMORY, false),
                JsonFormat::boxed("fake-lossy", &RICH, true),
                JsonFormat::boxed("fake-audio", &AUDIO, false),
                Box::new(JsonFormat {
                    verify_with: Some("fake-xml"),
                    unreadable: true,
                    ..JsonFormat::plain("fake-djay", &RICH)
                }),
                Box::new(JsonFormat {
                    strips_rating: true,
                    ..JsonFormat::plain("fake-xml", &NO_RATING)
                }),
                Box::new(JsonFormat {
                    write_suffix: Some("8"),
                    ..JsonFormat::plain("fake-renamer", &RICH)
                }),
            ]),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn pipeline(&self, running: Vec<&'static str>) -> Pipeline {
        Pipeline::new(self.path("backups")).with_process_lister(Box::new(FakeProcesses(running)))
    }

    fn put(&self, name: &str, lib: &Library) -> Location {
        let loc = Location::file(self.path(name));
        fs::write(&loc.path, serde_json::to_vec_pretty(lib).expect("json")).expect("write");
        loc
    }

    fn get(&self, name: &str) -> Library {
        serde_json::from_slice(&fs::read(self.path(name)).expect("read")).expect("parse")
    }

    fn request(
        &self,
        src: &str,
        dst_fmt: &'static str,
        dst: &str,
        mode: WriteMode,
    ) -> ConvertRequest {
        let mut req = ConvertRequest::new(
            (FormatId::new("fake-a"), Location::file(self.path(src))),
            vec![(FormatId::new(dst_fmt), Location::file(self.path(dst)))],
        );
        req.write.mode = mode;
        req
    }
}

fn track(path: &str, title: &str) -> Track {
    let mut t = Track::default();
    t.location.path = PathBuf::from(path);
    t.location.original = path.to_string();
    t.tags.title = Some(title.to_string());
    t
}

fn hot(slot: u8, ms: f64) -> Cue {
    Cue {
        slot: Some(slot),
        ..Cue::new(CueKind::Cue, Ms(ms))
    }
}

/// Source: /m/a.mp3 (hot A@1000, B@2000, title "A new", bpm 124) and /m/n.mp3.
/// Playlists: Gigs/Friday [a, n], New [n].
fn source_lib() -> Library {
    let mut lib = Library::default();
    let mut a = track("/m/a.mp3", "A new");
    a.bpm = Some(124.0);
    a.cues = vec![hot(0, 1000.0), hot(1, 2000.0)];
    let a = lib.add_track(a);
    let n = lib.add_track(track("/m/n.mp3", "N"));
    lib.playlists = vec![
        Node::folder("Gigs", vec![Node::playlist("Friday", vec![a, n])]),
        Node::playlist("New", vec![n]),
    ];
    lib
}

/// Target: /m/t.mp3 (target only, rating 4), /m/a.mp3 (hot A@9000, genre "House",
/// title "A old"). Playlists: Gigs/{Friday [t], Keep [t, a]}, Top [t].
fn target_lib() -> Library {
    let mut lib = Library::default();
    let mut t = track("/m/t.mp3", "T");
    t.rating = Some(4);
    let t = lib.add_track(t);
    let mut a = track("/m/a.mp3", "A old");
    a.tags.genre = Some("House".into());
    a.cues = vec![hot(0, 9000.0)];
    a.source_ids.insert(FormatId::new("fake-b"), "42".into());
    let a = lib.add_track(a);
    let mut friday = Node::playlist("Friday", vec![t]);
    friday
        .source_ids_mut()
        .insert(FormatId::new("fake-b"), "P7".into());
    lib.playlists = vec![
        Node::folder("Gigs", vec![friday, Node::playlist("Keep", vec![t, a])]),
        Node::playlist("Top", vec![t]),
    ];
    lib
}

fn by_path<'a>(lib: &'a Library, p: &str) -> &'a Track {
    lib.find_by_path(Path::new(p)).expect("track present")
}

fn starts(t: &Track) -> Vec<f64> {
    let mut v: Vec<f64> = t.cues.iter().map(|c| c.start.0).collect();
    v.sort_by(f64::total_cmp);
    v
}

/// Every file below `dir` with its bytes.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(d: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in fs::read_dir(d).expect("read_dir") {
            let p = e.expect("entry").path();
            if p.is_dir() {
                out.insert(p.clone(), Vec::new());
                walk(&p, out);
            } else {
                out.insert(p.clone(), fs::read(&p).expect("read"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

fn upsert(policy: CuePolicy) -> (Env, Library) {
    let env = Env::new();
    env.put("src.json", &source_lib());
    env.put("dst.json", &target_lib());
    let mut req = env.request("src.json", "fake-b", "dst.json", WriteMode::Upsert);
    req.write.cue_policy = policy;
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    let t = &out.targets[0];
    assert!(t.verified(), "{:?}", t.mismatches);
    assert_eq!(t.plan.tracks_added, vec![PathBuf::from("/m/n.mp3")]);
    assert_eq!(t.plan.tracks_updated, vec![PathBuf::from("/m/a.mp3")]);
    assert!(t.plan.tracks_removed.is_empty());
    let lib = env.get("dst.json");
    assert!(lib.validate().is_empty());
    // Target-only data untouched; tags merged field by field; native ids kept.
    assert_eq!(lib.tracks.len(), 3);
    assert_eq!(by_path(&lib, "/m/t.mp3").rating, Some(4));
    let a = by_path(&lib, "/m/a.mp3");
    assert_eq!(a.tags.title.as_deref(), Some("A new"));
    assert_eq!(a.tags.genre.as_deref(), Some("House"));
    assert_eq!(a.bpm, Some(124.0));
    assert_eq!(a.source_ids[&FormatId::new("fake-b")], "42");
    (env, lib)
}

#[test]
fn create_writes_and_verifies() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let req = env.request("src.json", "fake-b", "out.json", WriteMode::Create);
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    assert_eq!(out.source_tracks, 2);
    assert!(!out.dry_run);
    // The fake audio paths do not exist: warned, not fatal.
    assert!(out
        .warnings
        .iter()
        .any(|w| w.contains("2 audio file(s) not found")));
    let t = &out.targets[0];
    assert!(t.verified(), "{:?}", t.mismatches);
    assert_eq!(t.notes, vec!["fake note".to_string()]);
    assert_eq!(t.plan.tracks_added.len(), 2);
    assert_eq!(t.plan.playlists_added, vec!["Gigs/Friday", "New"]);
    assert!(t.losses.is_empty());
    assert_eq!(t.report.as_ref().map(|r| r.tracks_written), Some(2));
    assert!(library_diffs_under(&RICH, &source_lib(), &env.get("out.json")).is_empty());

    // The backup records that the file did not exist, so restore deletes it.
    let pipeline = env.pipeline(vec![]);
    let id = t.backup.clone().expect("backup id");
    let manifest = pipeline.backups().get(&id).expect("manifest");
    assert_eq!(manifest.files.len(), 1);
    assert!(manifest.files[0].stored.is_none());
    let r = pipeline.backups().restore(&id).expect("restore");
    assert_eq!(r.removed, vec![env.path("out.json")]);
    assert!(!env.path("out.json").exists());
}

#[test]
fn upsert_cue_policy_overwrite() {
    let (_env, lib) = upsert(CuePolicy::Overwrite);
    assert_eq!(starts(by_path(&lib, "/m/a.mp3")), vec![1000.0, 2000.0]);
}

#[test]
fn upsert_cue_policy_fill_empty() {
    let (_env, lib) = upsert(CuePolicy::FillEmpty);
    // Slot A is taken in the target, slot B is free.
    assert_eq!(starts(by_path(&lib, "/m/a.mp3")), vec![2000.0, 9000.0]);
}

/// Memory cues of the source move to free hot slots before the merge, so they are not lost on a
/// track that has cues, and the target's own memory loop is neither moved nor copied.
#[test]
fn memory_cues_are_promoted_before_the_merge() {
    let memory_loop = |ms: f64| Cue {
        end: Some(Ms(ms + 500.0)),
        ..Cue::new(CueKind::Loop, Ms(ms))
    };
    let env = Env::new();
    let mut src = source_lib();
    src.tracks[0].cues.extend([
        Cue::new(CueKind::Cue, Ms(100.0)),
        Cue::new(CueKind::Cue, Ms(3000.0)),
        memory_loop(4000.0),
    ]);
    let mut dst = target_lib();
    dst.tracks[1].cues.push(memory_loop(7000.0));
    env.put("src.json", &src);
    env.put("dst.json", &dst);
    let mut req = env.request("src.json", "fake-one-memory", "dst.json", WriteMode::Upsert);
    req.write.cue_policy = CuePolicy::FillEmpty;
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    assert!(out.targets[0].mismatches.is_empty());
    let lib = env.get("dst.json");
    let mut got: Vec<(f64, Option<u8>)> = by_path(&lib, "/m/a.mp3")
        .cues
        .iter()
        .map(|c| (c.start.0, c.slot))
        .collect();
    got.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(
        got,
        [
            (2000.0, Some(1)),
            (3000.0, Some(2)),
            (4000.0, Some(3)),
            (7000.0, None),
            (9000.0, Some(0)),
        ]
    );
}

#[test]
fn upsert_cue_policy_skip() {
    let (_env, lib) = upsert(CuePolicy::Skip);
    assert_eq!(starts(by_path(&lib, "/m/a.mp3")), vec![9000.0]);
}

/// Playlist paths of a library with entries as track paths.
fn playlists(lib: &Library) -> Vec<(String, Vec<String>)> {
    lib.all_playlists_flat()
        .into_iter()
        .map(|(folders, n)| {
            let mut name = folders.join("/");
            if !name.is_empty() {
                name.push('/');
            }
            name.push_str(n.name());
            let entries = n
                .track_ids()
                .iter()
                .map(|id: &TrackId| {
                    lib.track(*id)
                        .expect("entry")
                        .location
                        .path
                        .display()
                        .to_string()
                })
                .collect();
            (name, entries)
        })
        .collect()
}

fn pl(name: &str, entries: &[&str]) -> (String, Vec<String>) {
    (
        name.to_string(),
        entries.iter().map(|s| s.to_string()).collect(),
    )
}

#[test]
fn upsert_playlist_replace_semantics() {
    let (_env, lib) = upsert(CuePolicy::Overwrite);
    assert_eq!(
        playlists(&lib),
        vec![
            pl("Gigs/Friday", &["/m/a.mp3", "/m/n.mp3"]),
            pl("Gigs/Keep", &["/m/t.mp3", "/m/a.mp3"]),
            pl("Top", &["/m/t.mp3"]),
            pl("New", &["/m/n.mp3"]),
        ]
    );
    // The replaced playlist keeps its native id.
    let friday = lib.all_playlists_flat()[0].1.clone();
    assert_eq!(friday.source_ids()[&FormatId::new("fake-b")], "P7");
}

#[test]
fn replace_mode_drops_target_only_data() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    env.put("dst.json", &target_lib());
    let req = env.request("src.json", "fake-b", "dst.json", WriteMode::Replace);
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    let t = &out.targets[0];
    assert!(t.verified(), "{:?}", t.mismatches);
    assert_eq!(t.plan.tracks_removed, vec![PathBuf::from("/m/t.mp3")]);
    assert_eq!(t.plan.playlists_removed, vec!["Gigs/Keep", "Top"]);
    let lib = env.get("dst.json");
    assert!(lib.validate().is_empty());
    assert_eq!(lib.tracks.len(), 2);
    // Matched track keeps the target's native id and target-only tags.
    let a = by_path(&lib, "/m/a.mp3");
    assert_eq!(a.source_ids[&FormatId::new("fake-b")], "42");
    assert_eq!(a.tags.genre.as_deref(), Some("House"));
    assert_eq!(
        playlists(&lib),
        vec![
            pl("Gigs/Friday", &["/m/a.mp3", "/m/n.mp3"]),
            pl("New", &["/m/n.mp3"]),
        ]
    );
}

#[test]
fn backup_restore_round_trip_is_byte_identical() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    // Write the target with unusual formatting so a re-serialisation would not match.
    let original = format!(
        "{}\n\n",
        serde_json::to_string(&target_lib()).expect("json")
    );
    fs::write(env.path("dst.json"), &original).expect("write");
    let req = env.request("src.json", "fake-b", "dst.json", WriteMode::Upsert);
    let pipeline = env.pipeline(vec![]);
    let out = pipeline
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    assert_ne!(
        fs::read(env.path("dst.json")).expect("read"),
        original.as_bytes()
    );

    let id = out.targets[0].backup.clone().expect("backup");
    let list = pipeline.backups().list().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, id);
    assert!(id.ends_with("-fake-b"), "{id}");
    assert_eq!(list[0].files[0].size, Some(original.len() as u64));

    let r = pipeline.backups().restore(&id).expect("restore");
    assert_eq!(r.restored, vec![env.path("dst.json")]);
    assert_eq!(
        fs::read(env.path("dst.json")).expect("read"),
        original.as_bytes()
    );
}

#[test]
fn backup_holds_only_the_files_that_change() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let registry = Registry::new(vec![
        JsonFormat::boxed("fake-a", &RICH, false),
        Box::new(JsonFormat {
            changes: Some(Vec::new()),
            ..JsonFormat::plain("fake-b", &RICH)
        }),
    ]);
    env.put("dst.json", &target_lib());
    let req = env.request("src.json", "fake-b", "dst.json", WriteMode::Upsert);
    let pipeline = env.pipeline(vec![]);
    let out = pipeline
        .convert(&req, &registry, &NoProgress)
        .expect("convert");
    let t = &out.targets[0];
    assert!(t.plan.files_touched.is_empty());
    let id = t.backup.clone().expect("backup");
    let manifest = pipeline.backups().get(&id).expect("manifest");
    assert!(manifest.files.is_empty(), "{:?}", manifest.files);
}

#[test]
fn dry_run_writes_nothing() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    env.put("dst.json", &target_lib());
    let before = snapshot(env.tmp.path());
    let mut req = env.request("src.json", "fake-b", "dst.json", WriteMode::Upsert);
    req.write.dry_run = true;
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    assert_eq!(snapshot(env.tmp.path()), before);
    assert!(!env.path("backups").exists());
    assert!(out.dry_run);
    let t = &out.targets[0];
    assert!(t.report.is_none() && t.backup.is_none() && !t.verified());
    assert_eq!(t.plan.tracks_added, vec![PathBuf::from("/m/n.mp3")]);
    assert_eq!(t.plan.playlists_added, vec!["New"]);
    assert_eq!(t.plan.playlists_replaced, vec!["Gigs/Friday"]);
    assert_eq!(t.plan.files_touched, vec![env.path("dst.json")]);
    let text = t.plan.to_string();
    assert!(text.contains("tracks added: 1"), "{text}");
}

#[test]
fn dry_run_only_warns_when_app_is_running() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let mut req = env.request("src.json", "fake-b", "dst.json", WriteMode::Create);
    req.write.dry_run = true;
    let out = env
        .pipeline(vec!["fakedj.exe"])
        .convert(&req, &env.registry, &NoProgress)
        .expect("dry run");
    assert!(
        out.warnings.iter().any(|w| w.contains("running")),
        "{:?}",
        out.warnings
    );
    assert!(!env.path("dst.json").exists());
}

#[test]
fn refuses_when_app_is_running_unless_forced() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    env.put("dst.json", &target_lib());
    let before = snapshot(env.tmp.path());
    let mut req = env.request("src.json", "fake-b", "dst.json", WriteMode::Upsert);
    let err = env
        .pipeline(vec!["explorer.exe", "FAKEDJ.EXE"])
        .convert(&req, &env.registry, &NoProgress)
        .expect_err("must refuse");
    assert!(
        matches!(&err, TruelibError::AppRunning(n) if n == "FakeDJ.exe"),
        "{err}"
    );
    assert_eq!(snapshot(env.tmp.path()), before);

    req.force = true;
    let out = env
        .pipeline(vec!["FakeDJ.exe"])
        .convert(&req, &env.registry, &NoProgress)
        .expect("forced");
    assert!(out.targets[0].verified());
}

#[test]
fn audio_writing_format_requires_yes() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let mut req = env.request("src.json", "fake-audio", "dst.json", WriteMode::Create);
    assert!(needs_confirmation(&req, &env.registry));
    let err = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect_err("needs yes");
    assert!(err.to_string().contains("--yes"), "{err}");
    assert!(!env.path("dst.json").exists());

    req.yes = true;
    assert!(!needs_confirmation(&req, &env.registry));
    env.pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("confirmed");
    assert!(env.path("dst.json").exists());
}

#[test]
fn verify_catches_lossy_writer() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let req = env.request("src.json", "fake-lossy", "dst.json", WriteMode::Create);
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    let t = &out.targets[0];
    assert!(!t.verified());
    assert!(
        t.mismatches
            .iter()
            .any(|m| m.contains("/m/a.mp3") && m.contains("cue")),
        "{:?}",
        t.mismatches
    );
    assert!(t.backup.is_some());
}

#[test]
fn sync_reads_source_once_and_upserts_every_target() {
    let reads = Arc::new(AtomicUsize::new(0));
    let env = Env::new();
    let registry = Registry::new(vec![
        Box::new(JsonFormat {
            reads: reads.clone(),
            ..JsonFormat::plain("fake-a", &RICH)
        }),
        JsonFormat::boxed("fake-b", &RICH, false),
    ]);
    env.put("src.json", &source_lib());
    env.put("dst1.json", &target_lib());
    let mut req = env.request("src.json", "fake-b", "dst1.json", WriteMode::Create);
    req.to.push((
        FormatId::new("fake-b"),
        Location::file(env.path("dst2.json")),
    ));
    let out = env
        .pipeline(vec![])
        .sync(&req, &registry, &NoProgress)
        .expect("sync");
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(out.targets.len(), 2);
    assert!(out.targets.iter().all(|t| t.verified()));
    assert_eq!(out.targets[0].plan.mode, WriteMode::Upsert);
    assert_eq!(env.get("dst1.json").tracks.len(), 3); // merged
    assert_eq!(env.get("dst2.json").tracks.len(), 2); // created
    assert!(out.targets[1]
        .warnings
        .iter()
        .any(|w| w.contains("will be created")));
}

#[test]
fn playlist_selection_limits_tracks() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let mut req = env.request("src.json", "fake-b", "dst.json", WriteMode::Create);
    req.playlists = vec!["New".into()];
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    assert_eq!(out.source_tracks, 1);
    let lib = env.get("dst.json");
    assert_eq!(playlists(&lib), vec![pl("New", &["/m/n.mp3"])]);

    req.playlists = vec!["Missing".into()];
    let err = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect_err("unknown playlist");
    assert!(matches!(err, TruelibError::NotFound(_)));
}

#[test]
fn path_map_rewrites_locations() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let mut req = env.request("src.json", "fake-b", "dst.json", WriteMode::Create);
    req.write.path_map = vec![("/m".into(), "/Volumes/USB".into())];
    env.pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    let lib = env.get("dst.json");
    assert!(lib.find_by_path(Path::new("/Volumes/USB/a.mp3")).is_some());
}

#[test]
fn cancelled_pipeline_writes_nothing() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let token = CancelToken::new();
    token.cancel();
    let req = env.request("src.json", "fake-b", "dst.json", WriteMode::Create);
    let err = env
        .pipeline(vec![])
        .with_cancel_token(token)
        .convert(&req, &env.registry, &NoProgress)
        .expect_err("cancelled");
    assert!(matches!(err, TruelibError::Cancelled));
    assert!(!env.path("dst.json").exists());
}

#[test]
fn rejects_unknown_formats_and_unsupported_modes() {
    let env = Env::new();
    env.put("src.json", &source_lib());
    let req = env.request("src.json", "nope", "dst.json", WriteMode::Create);
    assert!(matches!(
        env.pipeline(vec![])
            .convert(&req, &env.registry, &NoProgress),
        Err(TruelibError::NotFound(_))
    ));
    let mut req = env.request("src.json", "fake-b", "dst.json", WriteMode::Create);
    req.to.clear();
    assert!(env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .is_err());
}

#[test]
fn verify_follows_the_path_the_writer_reports() {
    // Like m3u -> m3u8: the writer picks another file name and says so.
    let env = Env::new();
    env.put("src.json", &source_lib());
    let req = env.request("src.json", "fake-renamer", "out.json", WriteMode::Create);
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    let t = &out.targets[0];
    assert!(!env.path("out.json").exists());
    assert!(env.path("out.json8").exists());
    assert!(t.verified(), "{:?}", t.mismatches);
}

#[test]
fn verify_uses_the_reports_verify_format_and_the_capability_intersection() {
    let env = Env::new();
    let mut lib = source_lib();
    lib.tracks[0].rating = Some(5);
    env.put("src.json", &lib);
    // fake-djay cannot read itself back; fake-xml re-reads it but cannot hold ratings.
    let req = env.request("src.json", "fake-djay", "out.json", WriteMode::Create);
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    let t = &out.targets[0];
    assert!(t.verified(), "{:?}", t.mismatches);
    assert_eq!(
        t.report.as_ref().and_then(|r| r.verify_format.clone()),
        Some(FormatId::new("fake-xml"))
    );
}

#[test]
fn unreadable_target_without_verify_format_is_a_mismatch() {
    let mut env = Env::new();
    env.registry = Registry::new(vec![
        JsonFormat::boxed("fake-a", &RICH, false),
        Box::new(JsonFormat {
            unreadable: true,
            ..JsonFormat::plain("fake-djay", &RICH)
        }),
    ]);
    env.put("src.json", &source_lib());
    let req = env.request("src.json", "fake-djay", "out.json", WriteMode::Create);
    let out = env
        .pipeline(vec![])
        .convert(&req, &env.registry, &NoProgress)
        .expect("convert");
    assert!(!out.targets[0].verified());
}

#[test]
fn read_options_reach_source_target_and_verify_reads() {
    // include_drive_databases travels in the request instead of a format wrapper.
    let drive_reads = Arc::new(AtomicUsize::new(0));
    let env = Env::new();
    let registry = Registry::new(vec![Box::new(JsonFormat {
        drive_reads: drive_reads.clone(),
        ..JsonFormat::plain("fake-a", &RICH)
    })]);
    env.put("src.json", &source_lib());
    let mut req = env.request("src.json", "fake-a", "out.json", WriteMode::Create);
    let out = env
        .pipeline(vec![])
        .convert(&req, &registry, &NoProgress)
        .expect("convert");
    assert!(out.targets[0].verified());
    assert_eq!(drive_reads.load(Ordering::SeqCst), 0);

    req.read.include_drive_databases = true;
    env.pipeline(vec![])
        .convert(&req, &registry, &NoProgress)
        .expect("convert");
    // Source read + verify read.
    assert_eq!(drive_reads.load(Ordering::SeqCst), 2);
}

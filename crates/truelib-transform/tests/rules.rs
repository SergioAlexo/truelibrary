//! One test (or more) per fitting rule of the T06 brief.

use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, GridSupport, Limit, LoopSupport, Loss, LossKind,
};
use truelib_model::{
    BeatGrid, Cue, CueKind, GridMarker, Library, Ms, Node, Rgb, Rule, RuleField, RuleOp, RuleSet,
    RuleValue, SmartRules, Track, TrackColor,
};
use truelib_transform::{fit, satisfies, violations, FitPolicy, KindFallback, LossSummary};

const PALETTE: &[Rgb] = &[Rgb(255, 0, 0), Rgb(0, 255, 0), Rgb(0, 0, 255)];

/// A rich target: everything supported.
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
        ..Capabilities::NONE
    }
}

fn hot(slot: u8, at: f64) -> Cue {
    Cue {
        slot: Some(slot),
        ..Cue::new(CueKind::Cue, Ms(at))
    }
}

fn hot_loop(slot: u8, at: f64) -> Cue {
    Cue {
        slot: Some(slot),
        end: Some(Ms(at + 1000.0)),
        ..Cue::new(CueKind::Loop, Ms(at))
    }
}

fn lib_with(cues: Vec<Cue>) -> Library {
    let mut lib = Library::default();
    let mut t = Track::default();
    t.file.duration_ms = Some(Ms(300_000.0));
    t.cues = cues;
    lib.add_track(t);
    lib
}

fn run(lib: &Library, caps: &Capabilities, policy: &FitPolicy) -> (Library, Vec<Loss>) {
    let (out, losses) = fit(lib, caps, policy);
    assert_eq!(out.validate(), vec![], "fitted library is invalid");
    assert_eq!(violations(&out, caps), Vec::<String>::new());
    let (again, more) = fit(&out, caps, policy);
    assert_eq!(again, out, "fit is not idempotent");
    assert!(more.is_empty(), "second fit reported {more:?}");
    (out, losses)
}

fn kinds(losses: &[Loss]) -> Vec<LossKind> {
    losses.iter().map(|l| l.kind.clone()).collect()
}

#[test]
fn rich_target_changes_nothing() {
    let mut lib = lib_with(vec![hot(0, 1.0), hot_loop(3, 5.0)]);
    lib.tracks[0].rating = Some(3);
    let (out, losses) = run(&lib, &rich(), &FitPolicy::default());
    assert_eq!(out, lib);
    assert!(losses.is_empty());
}

// Rule 1: hot cue slots.
#[test]
fn hot_cues_beyond_slots_are_demoted() {
    let caps = Capabilities {
        hot_cues: 3,
        ..rich()
    };
    let lib = lib_with(vec![hot(0, 1.0), hot(2, 2.0), hot(5, 3.0)]);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let slots: Vec<_> = out.tracks[0].cues.iter().map(|c| c.slot).collect();
    assert_eq!(slots, vec![Some(0), Some(2), None]);
    assert_eq!(kinds(&losses), vec![LossKind::HotCueDemotedToMemory]);
    assert!(losses[0].detail.contains("hot cue F"));
}

#[test]
fn hot_cues_dropped_without_memory_cues() {
    let caps = Capabilities {
        hot_cues: 2,
        memory_cues: Limit::None,
        ..rich()
    };
    let lib = lib_with(vec![hot(0, 1.0), hot(4, 2.0)]);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    assert_eq!(out.tracks[0].cues.len(), 1);
    assert_eq!(kinds(&losses), vec![LossKind::HotCueDropped]);

    // demote-hot-cues = false drops even when memory cues exist.
    let policy = FitPolicy {
        demote_hot_cues: false,
        ..FitPolicy::default()
    };
    let caps = Capabilities {
        hot_cues: 2,
        ..rich()
    };
    let (out, losses) = run(&lib, &caps, &policy);
    assert_eq!(out.tracks[0].cues.len(), 1);
    assert_eq!(kinds(&losses), vec![LossKind::HotCueDropped]);
}

#[test]
fn compact_slots_moves_ace_to_abc() {
    let caps = Capabilities {
        hot_cues: 3,
        ..rich()
    };
    let policy = FitPolicy {
        compact_slots: true,
        ..FitPolicy::default()
    };
    let lib = lib_with(vec![hot(4, 3.0), hot(0, 1.0), hot(2, 2.0)]);
    let (out, losses) = run(&lib, &caps, &policy);
    let slots: Vec<_> = out.tracks[0].cues.iter().map(|c| c.slot).collect();
    // Original order kept; A,C,E -> A,B,C.
    assert_eq!(slots, vec![Some(2), Some(0), Some(1)]);
    assert!(losses.is_empty());
}

// Rule 2: memory cue limit.
fn no_promotion() -> FitPolicy {
    FitPolicy {
        promote_memory_cues: false,
        ..FitPolicy::default()
    }
}

#[test]
fn memory_entries_over_the_limit_take_free_hot_slots() {
    let mut memory_loop = hot_loop(0, 2000.0);
    memory_loop.slot = None;
    let lib = lib_with(vec![
        Cue::new(CueKind::Cue, Ms(4000.0)),
        memory_loop,
        Cue::new(CueKind::Cue, Ms(1000.0)),
        hot(1, 500.0),
        Cue::new(CueKind::Cue, Ms(3000.0)),
    ]);
    let slots = |lib: &Library| -> Vec<(f64, Option<u8>)> {
        lib.tracks[0]
            .cues
            .iter()
            .map(|c| (c.start.0, c.slot))
            .collect()
    };
    let mut caps = Capabilities {
        memory_cues: Limit::Max(1),
        hot_cues: 8,
        loops: LoopSupport::HotAndMemory {
            max_hot: 8,
            shares_slots: true,
        },
        ..rich()
    };
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    // The earliest stays a memory cue, B keeps its slot, the rest follow it in time order.
    assert_eq!(
        slots(&out),
        [
            (4000.0, Some(4)),
            (2000.0, Some(2)),
            (1000.0, None),
            (500.0, Some(1)),
            (3000.0, Some(3)),
        ]
    );
    assert!(out.tracks[0].cues[1].is_loop());
    assert_eq!(losses.len(), 3);
    assert!(satisfies(&out, &caps));

    // Three slots: the gap (A) is used too, and what does not fit is reported.
    caps.hot_cues = 3;
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    assert_eq!(
        slots(&out),
        [
            (2000.0, Some(2)),
            (1000.0, None),
            (500.0, Some(1)),
            (3000.0, Some(0)),
        ]
    );
    assert!(kinds(&losses).contains(&LossKind::MemoryCueDropped));
}

#[test]
fn memory_cue_limit_keeps_earliest() {
    let caps = Capabilities {
        memory_cues: Limit::Max(2),
        ..rich()
    };
    let lib = lib_with(vec![
        Cue::new(CueKind::Cue, Ms(3000.0)),
        Cue::new(CueKind::Cue, Ms(1000.0)),
        hot(0, 500.0),
        Cue::new(CueKind::Cue, Ms(2000.0)),
    ]);
    let (out, losses) = run(&lib, &caps, &no_promotion());
    let starts: Vec<_> = out.tracks[0].cues.iter().map(|c| c.start.0).collect();
    assert_eq!(starts, vec![1000.0, 500.0, 2000.0]);
    assert_eq!(losses.len(), 1);
    assert!(losses[0].detail.contains("3.000 s"));
}

#[test]
fn memory_loops_do_not_count_as_memory_cues() {
    let memory_loop = |ms: f64| {
        let mut c = hot_loop(0, ms);
        c.slot = None;
        c
    };
    let lib = lib_with(vec![
        memory_loop(500.0),
        Cue::new(CueKind::Cue, Ms(1000.0)),
        memory_loop(2000.0),
        Cue::new(CueKind::Cue, Ms(3000.0)),
    ]);
    let starts =
        |lib: &Library| -> Vec<f64> { lib.tracks[0].cues.iter().map(|c| c.start.0).collect() };
    let caps = Capabilities {
        memory_cues: Limit::Max(1),
        ..rich()
    };
    let (out, losses) = run(&lib, &caps, &no_promotion());
    assert_eq!(starts(&out), [500.0, 1000.0, 2000.0]);
    assert_eq!(kinds(&losses), vec![LossKind::MemoryCueDropped]);
    assert!(satisfies(&out, &caps));

    // No memory entries at all: the loops go too.
    let none = Capabilities {
        memory_cues: Limit::None,
        ..rich()
    };
    let (out, _) = run(&lib, &none, &no_promotion());
    assert!(out.tracks[0].cues.is_empty());

    // Unless they may take free hot cue slots, in order of position.
    let (out, losses) = run(&lib, &none, &FitPolicy::default());
    let cues = &out.tracks[0].cues;
    assert_eq!(cues.len(), lib.tracks[0].cues.len());
    assert!(cues.iter().all(|c| c.slot.is_some()));
    assert!(kinds(&losses)
        .iter()
        .all(|k| matches!(k, LossKind::CueKindConverted(_))));
    assert!(satisfies(&out, &none));
}

// Rule 3: loops.
#[test]
fn loops_become_cues_without_loop_support() {
    let caps = Capabilities {
        loops: LoopSupport::None,
        cue_kinds: &[CueKindTag::Cue],
        ..rich()
    };
    let lib = lib_with(vec![hot_loop(0, 1000.0)]);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let c = &out.tracks[0].cues[0];
    assert_eq!(c.kind, CueKind::Cue);
    assert_eq!(c.start, Ms(1000.0));
    assert_eq!(c.end, None);
    assert_eq!(c.slot, None);
    assert_eq!(kinds(&losses), vec![LossKind::LoopDropped]);
    assert!(losses[0].detail.contains("converted to cue"));

    let policy = FitPolicy {
        loops_to_cues: false,
        ..FitPolicy::default()
    };
    let (out, _) = run(&lib, &caps, &policy);
    assert!(out.tracks[0].cues.is_empty());
}

#[test]
fn hot_loops_demoted_on_memory_only_target() {
    let caps = Capabilities {
        loops: LoopSupport::MemoryOnly,
        ..rich()
    };
    let lib = lib_with(vec![hot_loop(1, 1000.0)]);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    assert!(out.tracks[0].cues[0].is_loop());
    assert_eq!(out.tracks[0].cues[0].slot, None);
    assert_eq!(kinds(&losses), vec![LossKind::HotCueDemotedToMemory]);
}

#[test]
fn hot_loops_share_slots_with_hot_cues() {
    let caps = Capabilities {
        hot_cues: 4,
        loops: LoopSupport::HotAndMemory {
            max_hot: 4,
            shares_slots: true,
        },
        ..rich()
    };
    // Cue A and loop A collide; loop B is free.
    let lib = lib_with(vec![hot(0, 1.0), hot_loop(0, 2.0), hot_loop(1, 3.0)]);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let slots: Vec<_> = out.tracks[0].cues.iter().map(|c| c.slot).collect();
    assert_eq!(slots, vec![Some(0), None, Some(1)]);
    assert_eq!(kinds(&losses), vec![LossKind::HotCueDemotedToMemory]);
    assert!(losses[0].detail.contains("taken"));

    // Compacting moves the colliding loop to the next free slot instead.
    let policy = FitPolicy {
        compact_slots: true,
        ..FitPolicy::default()
    };
    let (out, losses) = run(&lib, &caps, &policy);
    let slots: Vec<_> = out.tracks[0].cues.iter().map(|c| c.slot).collect();
    assert_eq!(slots, vec![Some(0), Some(1), Some(2)]);
    assert!(losses.is_empty());
}

#[test]
fn separate_hot_loop_slots_are_independent() {
    let caps = Capabilities {
        hot_cues: 2,
        loops: LoopSupport::HotAndMemory {
            max_hot: 1,
            shares_slots: false,
        },
        ..rich()
    };
    let lib = lib_with(vec![hot(0, 1.0), hot_loop(0, 2.0), hot_loop(1, 3.0)]);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let slots: Vec<_> = out.tracks[0].cues.iter().map(|c| c.slot).collect();
    assert_eq!(slots, vec![Some(0), Some(0), None]);
    assert_eq!(kinds(&losses), vec![LossKind::HotCueDemotedToMemory]);
}

// Rule 4: cue kinds.
#[test]
fn unsupported_kinds_become_named_memory_cues() {
    let caps = Capabilities {
        cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
        ..rich()
    };
    let mut named = Cue::new(CueKind::Load, Ms(10.0));
    named.name = Some("Start".into());
    let mut intro = Cue::new(CueKind::Intro, Ms(0.0));
    intro.end = Some(Ms(8000.0));
    intro.slot = Some(5);
    let lib = lib_with(vec![Cue::new(CueKind::FadeIn, Ms(100.0)), named, intro]);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let cues = &out.tracks[0].cues;
    assert!(cues
        .iter()
        .all(|c| c.kind == CueKind::Cue && c.slot.is_none()));
    let names: Vec<_> = cues.iter().map(|c| c.name.as_deref()).collect();
    assert_eq!(names, vec![Some("Fade In"), Some("Start"), Some("Intro")]);
    assert_eq!(cues[2].end, None);
    assert_eq!(losses.len(), 3);
    assert_eq!(losses[0].kind, LossKind::CueKindConverted("Fade In".into()));

    let policy = FitPolicy {
        unsupported_cue_kinds: KindFallback::Drop,
        ..FitPolicy::default()
    };
    let (out, losses) = run(&lib, &caps, &policy);
    assert!(out.tracks[0].cues.is_empty());
    assert_eq!(losses.len(), 3);
}

#[test]
fn no_cue_support_drops_all_cues_once() {
    let caps = Capabilities {
        rating: true,
        ..Capabilities::NONE
    };
    let mut lib = lib_with(vec![hot(0, 1.0), hot_loop(1, 2.0)]);
    let mut t2 = lib.tracks[0].clone();
    t2.cues.push(Cue::new(CueKind::Cue, Ms(5.0)));
    lib.add_track(t2);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    assert!(out.tracks.iter().all(|t| t.cues.is_empty()));
    assert_eq!(losses.len(), 1);
    assert_eq!(losses[0].kind, LossKind::FieldUnsupported("cues".into()));
    assert!(losses[0].detail.contains("5 item(s)"));
}

// Rule 5: grid.
fn variable_grid() -> BeatGrid {
    BeatGrid {
        markers: vec![
            GridMarker::new(Ms(100.0), 120.0, 1),
            GridMarker::new(Ms(100.0 + 32.0 * 500.0), 126.0, 1),
        ],
    }
}

#[test]
fn variable_grid_simplified_to_constant() {
    let caps = Capabilities {
        grid: GridSupport::Constant,
        ..rich()
    };
    let mut lib = lib_with(vec![]);
    lib.tracks[0].grid = Some(variable_grid());
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let g = out.tracks[0].grid.as_ref().unwrap();
    assert_eq!(g.markers.len(), 1);
    let (anchor, bpm, _) = variable_grid().anchor_bpm().unwrap();
    assert_eq!(g.markers[0], GridMarker::new(anchor, bpm, 1));
    assert_eq!(kinds(&losses), vec![LossKind::GridSimplified]);
    assert!(losses[0].detail.contains("max drift"));
}

#[test]
fn memory_cue_under_a_hot_cue_takes_no_second_slot() {
    let caps = Capabilities {
        memory_cues: Limit::None,
        ..rich()
    };
    let hot = Cue {
        slot: Some(0),
        ..Cue::new(CueKind::Cue, Ms(1000.0))
    };
    let lib = lib_with(vec![
        hot,
        Cue::new(CueKind::Cue, Ms(1000.4)),
        Cue::new(CueKind::Cue, Ms(3000.0)),
    ]);
    let (out, _) = run(&lib, &caps, &FitPolicy::default());
    let got: Vec<_> = out.tracks[0]
        .cues
        .iter()
        .map(|c| (c.start.0, c.slot))
        .collect();
    assert_eq!(got, [(1000.0, Some(0)), (3000.0, Some(1))]);
}

#[test]
fn grid_starts_on_a_downbeat_when_the_format_needs_it() {
    let caps = Capabilities {
        grid: GridSupport::VariableFromDownbeat,
        ..rich()
    };
    let fitted = |markers: Vec<GridMarker>| {
        let mut lib = lib_with(vec![]);
        lib.tracks[0].grid = Some(BeatGrid { markers });
        let (out, _) = run(&lib, &caps, &FitPolicy::default());
        assert!(satisfies(&out, &caps));
        out.tracks[0].grid.clone().unwrap().markers
    };
    let m = |pos: f64, bpm: f64, beat: u8| GridMarker::new(Ms(pos), bpm, beat);
    // 120 BPM: a beat is 500 ms. Beat 3 is two beats before the next downbeat.
    assert_eq!(fitted(vec![m(100.0, 120.0, 3)]), [m(1100.0, 120.0, 1)]);
    assert_eq!(fitted(vec![m(100.0, 120.0, 1)]), [m(100.0, 120.0, 1)]);
    // The downbeat is inside the first segment: later markers keep their place.
    assert_eq!(
        fitted(vec![m(0.0, 120.0, 4), m(2000.0, 60.0, 4)]),
        [m(500.0, 120.0, 1), m(2000.0, 60.0, 4)]
    );
    // The first segment ends before the downbeat: its marker goes.
    assert_eq!(
        fitted(vec![m(0.0, 120.0, 2), m(500.0, 60.0, 3)]),
        [m(2500.0, 60.0, 1)]
    );
}

fn constant_caps() -> Capabilities {
    Capabilities {
        grid: GridSupport::Constant,
        ..rich()
    }
}

#[test]
fn constant_multi_marker_grid_collapses_silently() {
    let mut lib = lib_with(vec![]);
    lib.tracks[0].grid = Some(BeatGrid {
        markers: vec![
            GridMarker::new(Ms(100.0), 120.0, 1),
            GridMarker::new(Ms(100.0 + 8.0 * 500.0), 120.0, 1),
        ],
    });
    let (out, losses) = run(&lib, &constant_caps(), &FitPolicy::default());
    assert_eq!(
        out.tracks[0].grid,
        Some(BeatGrid::constant(Ms(100.0), 120.0, 1))
    );
    assert!(losses.is_empty());
}

#[test]
fn constant_grid_off_downbeat_moves_to_next_downbeat() {
    let mut lib = lib_with(vec![]);
    lib.tracks[0].bpm = Some(120.0);
    lib.tracks[0].grid = Some(BeatGrid::constant(Ms(100.0), 120.0, 2));
    let (out, losses) = run(&lib, &constant_caps(), &FitPolicy::default());
    // Beat 2 -> downbeat is 3 beats (1500 ms) later.
    assert_eq!(
        out.tracks[0].grid,
        Some(BeatGrid::constant(Ms(1600.0), 120.0, 1))
    );
    assert_eq!(kinds(&losses), vec![LossKind::GridSimplified]);
    // Idempotent.
    let (again, losses2) = run(&out, &constant_caps(), &FitPolicy::default());
    assert_eq!(again, out);
    assert!(losses2.is_empty());
}

#[test]
fn constant_multi_marker_off_downbeat_also_moves() {
    let mut lib = lib_with(vec![]);
    lib.tracks[0].grid = Some(BeatGrid {
        markers: vec![
            GridMarker::new(Ms(100.0), 120.0, 2),
            GridMarker::new(Ms(100.0 + 8.0 * 500.0), 120.0, 2),
        ],
    });
    let (out, losses) = run(&lib, &constant_caps(), &FitPolicy::default());
    assert_eq!(
        out.tracks[0].grid,
        Some(BeatGrid::constant(Ms(1600.0), 120.0, 1))
    );
    assert_eq!(kinds(&losses), vec![LossKind::GridSimplified]);
}

#[test]
fn constant_target_sets_track_bpm_from_reduced_grid() {
    let mut lib = lib_with(vec![]);
    lib.tracks[0].bpm = Some(99.0);
    lib.tracks[0].grid = Some(variable_grid());
    let (out, _) = run(&lib, &constant_caps(), &FitPolicy::default());
    let g = out.tracks[0].grid.as_ref().unwrap();
    assert_eq!(out.tracks[0].bpm, Some(g.markers[0].bpm));
    // A missing BPM is filled from a single-marker grid too; an existing one is kept.
    let mut lib = lib_with(vec![]);
    lib.tracks[0].bpm = None;
    lib.tracks[0].grid = Some(BeatGrid::constant(Ms(0.0), 128.0, 1));
    let (out, losses) = run(&lib, &constant_caps(), &FitPolicy::default());
    assert_eq!(out.tracks[0].bpm, Some(128.0));
    assert!(losses.is_empty());
    lib.tracks[0].bpm = Some(127.9);
    let (out, _) = run(&lib, &constant_caps(), &FitPolicy::default());
    assert_eq!(out.tracks[0].bpm, Some(127.9));
}

#[test]
fn constant_target_violations_match_what_fit_changes() {
    // Proptest regression shape: a lone downbeat marker with no track BPM.
    let mut lib = lib_with(vec![]);
    lib.tracks[0].bpm = None;
    lib.tracks[0].grid = Some(BeatGrid::constant(Ms(10535.0), 107.03, 1));
    let caps = constant_caps();
    assert!(!satisfies(&lib, &caps));
    let (out, _) = run(&lib, &caps, &FitPolicy::default());
    assert!(satisfies(&out, &caps));
    assert_eq!(out.tracks[0].bpm, Some(107.03));
    assert_eq!(out.tracks[0].grid, lib.tracks[0].grid);
    // Off-downbeat marker: flagged, moved later, beat_in_bar becomes 1.
    lib.tracks[0].bpm = Some(107.03);
    lib.tracks[0].grid = Some(BeatGrid::constant(Ms(8853.0), 120.0, 2));
    assert!(!satisfies(&lib, &caps));
    let (out, _) = run(&lib, &caps, &FitPolicy::default());
    assert!(satisfies(&out, &caps));
    let m = out.tracks[0].grid.as_ref().unwrap().markers[0];
    assert_eq!((m.pos, m.beat_in_bar), (Ms(8853.0 + 1500.0), 1));
}

#[test]
fn no_grid_support_keeps_bpm() {
    let caps = Capabilities {
        grid: GridSupport::None,
        ..rich()
    };
    let mut lib = lib_with(vec![]);
    lib.tracks[0].grid = Some(BeatGrid::constant(Ms(0.0), 124.0, 1));
    let mut t2 = lib.tracks[0].clone();
    t2.bpm = Some(124.5);
    lib.add_track(t2);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    assert_eq!(out.tracks[0].grid, None);
    assert_eq!(out.tracks[0].bpm, Some(124.0));
    assert_eq!(out.tracks[1].bpm, Some(124.5));
    assert_eq!(
        kinds(&losses),
        vec![LossKind::FieldUnsupported("beat grid".into())]
    );
}

// Rule 6: colours.
#[test]
fn colours_mapped_to_palette() {
    let caps = Capabilities {
        cue_colors: ColorSupport::Palette(PALETTE),
        default_cue_colors: None,
        track_colors: ColorSupport::Palette(PALETTE),
        ..rich()
    };
    let mut close = hot(0, 1.0);
    close.color = Some(Rgb(254, 1, 0)); // ΔE < 5: silent
    let mut far = hot(1, 2.0);
    far.color = Some(Rgb(200, 100, 255)); // far from every entry
    let mut lib = lib_with(vec![close, far]);
    lib.tracks[0].color = Some(TrackColor {
        rgb: Rgb(2, 253, 1),
        name: Some("Lime".into()),
    });
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let t = &out.tracks[0];
    assert_eq!(t.cues[0].color, Some(Rgb(255, 0, 0)));
    assert!(PALETTE.contains(&t.cues[1].color.unwrap()));
    let tc = t.color.as_ref().unwrap();
    assert_eq!(tc.rgb, Rgb(0, 255, 0));
    assert_eq!(tc.name, None);
    assert_eq!(kinds(&losses), vec![LossKind::ColorApproximated]);
    assert!(losses[0].detail.contains("cue colour"));
}

#[test]
fn colours_dropped_without_support() {
    let caps = Capabilities {
        cue_colors: ColorSupport::None,
        default_cue_colors: None,
        track_colors: ColorSupport::None,
        ..rich()
    };
    let mut c = hot(0, 1.0);
    c.color = Some(Rgb(1, 2, 3));
    let mut lib = lib_with(vec![c]);
    lib.tracks[0].color = Some(TrackColor {
        rgb: Rgb(1, 2, 3),
        name: None,
    });
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    assert_eq!(out.tracks[0].color, None);
    assert_eq!(out.tracks[0].cues[0].color, None);
    assert_eq!(
        kinds(&losses),
        vec![
            LossKind::FieldUnsupported("cue color".into()),
            LossKind::FieldUnsupported("track color".into()),
        ]
    );
}

// Rule 7: names.
#[test]
fn names_truncated_utf8_safe() {
    let caps = Capabilities {
        max_cue_name_len: Some(4),
        ..rich()
    };
    let mut c = hot(0, 1.0);
    c.name = Some("Ääöüé drop".into());
    let mut ok = hot(1, 2.0);
    ok.name = Some("Ünï".into());
    let lib = lib_with(vec![c, ok]);
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    assert_eq!(out.tracks[0].cues[0].name.as_deref(), Some("Ääöü"));
    assert_eq!(out.tracks[0].cues[1].name.as_deref(), Some("Ünï"));
    assert_eq!(kinds(&losses), vec![LossKind::NameTruncated]);

    let no_names = Capabilities {
        cue_names: false,
        ..rich()
    };
    let (out, losses) = run(&lib, &no_names, &FitPolicy::default());
    assert!(out.tracks[0].cues.iter().all(|c| c.name.is_none()));
    assert_eq!(losses.len(), 1);
}

// Rule 8: smart playlists.
#[test]
fn smart_playlists_materialized() {
    let caps = Capabilities {
        smart_playlists: false,
        ..rich()
    };
    let mut lib = Library::default();
    for genre in ["House", "Techno", "Tech House"] {
        let mut t = Track::default();
        t.tags.genre = Some(genre.into());
        lib.add_track(t);
    }
    let rules = SmartRules {
        canonical: Some(RuleSet {
            match_all: true,
            rules: vec![Rule {
                field: RuleField::Genre,
                op: RuleOp::Contains,
                value: RuleValue::Text("house".into()),
            }],
        }),
        native: None,
    };
    let mut evaluated = Node::smart("Housey", rules.clone(), vec![]);
    evaluated
        .source_ids_mut()
        .insert(truelib_model::FormatId::TRAKTOR, "uuid".into());
    let kept = Node::smart("Kept", rules, vec![truelib_model::TrackId(1)]);
    lib.playlists = vec![Node::folder("F", vec![evaluated, kept])];
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let Node::Folder { children, .. } = &out.playlists[0] else {
        panic!("folder expected")
    };
    match &children[0] {
        Node::Playlist {
            name,
            entries,
            source_ids,
            ..
        } => {
            assert_eq!(name, "Housey");
            assert_eq!(
                entries,
                &vec![truelib_model::TrackId(0), truelib_model::TrackId(2)]
            );
            assert_eq!(source_ids.len(), 1);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(children[1].track_ids(), &[truelib_model::TrackId(1)]);
    assert_eq!(losses.len(), 2);
    assert!(losses
        .iter()
        .all(|l| l.kind == LossKind::SmartPlaylistMaterialized));
    assert_eq!(losses[0].playlist.as_deref(), Some("F/Housey"));
}

// Rule 9: folders.
#[test]
fn folders_flattened() {
    let caps = Capabilities {
        folders: false,
        ..rich()
    };
    let mut lib = lib_with(vec![]);
    lib.playlists = vec![
        Node::playlist("Top", vec![]),
        Node::folder(
            "Gigs",
            vec![
                Node::folder("2026", vec![Node::playlist("Friday", vec![])]),
                Node::playlist("Warmup", vec![]),
                Node::folder("Empty", vec![]),
            ],
        ),
    ];
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    let names: Vec<_> = out.playlists.iter().map(|n| n.name().to_string()).collect();
    assert_eq!(names, vec!["Top", "Gigs / 2026 / Friday", "Gigs / Warmup"]);
    assert_eq!(
        kinds(&losses),
        vec![LossKind::FieldUnsupported("playlist folders".into())]
    );
    assert!(losses[0].detail.contains("3 item(s)"));
}

// Rule 10: rating / play count aggregated.
#[test]
fn unsupported_fields_reported_once_per_library() {
    let caps = Capabilities {
        rating: false,
        play_count: false,
        ..rich()
    };
    let mut lib = Library::default();
    for i in 0..5 {
        lib.add_track(Track {
            rating: Some(i % 6),
            play_count: Some(10),
            ..Track::default()
        });
    }
    let (out, losses) = run(&lib, &caps, &FitPolicy::default());
    assert!(out
        .tracks
        .iter()
        .all(|t| t.rating.is_none() && t.play_count.is_none()));
    assert_eq!(
        kinds(&losses),
        vec![
            LossKind::FieldUnsupported("play count".into()),
            LossKind::FieldUnsupported("rating".into()),
        ]
    );
    assert!(losses.iter().all(|l| l.track.is_none()));
    assert!(losses[1].detail.contains("5 item(s)"));
}

// Rule 11: positions.
#[test]
fn positions_clamped() {
    let mut neg = hot(0, -50.0);
    neg.kind = CueKind::Jump {
        target: Ms(400_000.0),
    };
    let late_loop = hot_loop(1, 299_500.0); // end 300_500 > duration
    let beyond_loop = hot_loop(2, 310_000.0); // collapses
    let lib = lib_with(vec![neg, late_loop, beyond_loop]);
    let (out, losses) = run(&lib, &rich(), &FitPolicy::default());
    let cues = &out.tracks[0].cues;
    assert_eq!(cues[0].start, Ms(0.0));
    assert_eq!(
        cues[0].kind,
        CueKind::Jump {
            target: Ms(300_000.0)
        }
    );
    assert_eq!(cues[1].end, Some(Ms(300_000.0)));
    assert!(cues[1].is_loop());
    assert_eq!(cues[2].kind, CueKind::Cue);
    assert_eq!(cues[2].start, Ms(300_000.0));
    assert_eq!(cues[2].end, None);
    assert_eq!(cues[2].slot, Some(2));
    assert_eq!(kinds(&losses), vec![LossKind::PositionClamped; 3]);
    assert!(losses[2].detail.contains("collapsed"));
}

#[test]
fn ids_and_extras_survive() {
    let caps = Capabilities {
        folders: false,
        ..Capabilities::NONE
    };
    let mut lib = lib_with(vec![hot(0, 1.0)]);
    lib.tracks[0]
        .source_ids
        .insert(truelib_model::FormatId::ENGINE, "42".into());
    lib.tracks[0]
        .extras
        .insert("engine.x".into(), serde_json::json!(1));
    let mut p = Node::playlist("P", vec![truelib_model::TrackId(0)]);
    p.extras_mut()
        .insert("engine.y".into(), serde_json::json!(2));
    lib.playlists = vec![Node::folder("F", vec![p])];
    let (out, _) = run(&lib, &caps, &FitPolicy::default());
    assert_eq!(out.tracks[0].source_ids, lib.tracks[0].source_ids);
    assert_eq!(out.tracks[0].extras, lib.tracks[0].extras);
    assert_eq!(out.playlists[0].extras().len(), 1);
    assert_eq!(out.playlists[0].name(), "F / P");
}

#[test]
fn satisfies_detects_violations() {
    let caps = Capabilities {
        hot_cues: 2,
        memory_cues: Limit::Max(1),
        cue_kinds: &[CueKindTag::Cue],
        max_cue_name_len: Some(3),
        cue_colors: ColorSupport::Palette(PALETTE),
        default_cue_colors: None,
        ..rich()
    };
    let ok = lib_with(vec![hot(0, 1.0)]);
    assert!(satisfies(&ok, &caps));

    let mut long = hot(1, 2.0);
    long.name = Some("long".into());
    long.color = Some(Rgb(1, 1, 1));
    let mut lib = lib_with(vec![
        hot(5, 1.0),
        long,
        hot_loop(0, 3.0),
        Cue::new(CueKind::Cue, Ms(-1.0)),
        Cue::new(CueKind::Cue, Ms(1e9)),
    ]);
    lib.tracks[0].grid = Some(variable_grid());
    lib.playlists = vec![Node::folder(
        "F",
        vec![Node::smart("S", SmartRules::default(), vec![])],
    )];
    let v = violations(
        &lib,
        &Capabilities {
            grid: GridSupport::Constant,
            folders: false,
            smart_playlists: false,
            ..caps.clone()
        },
    );
    let text = v.join("\n");
    for needle in [
        "slot 5 out of range",
        "name longer than 3",
        "colour #010101",
        "kind Loop not supported",
        "start -1",
        "start 1000000000",
        "2 grid markers",
        "folder \"F\"",
        "smart playlist \"S\"",
        "memory cue(s)",
    ] {
        assert!(text.contains(needle), "{needle} missing in\n{text}");
    }
    assert!(!satisfies(&lib, &caps));
}

#[test]
fn summary_of_fit_losses() {
    let caps = Capabilities {
        hot_cues: 1,
        rating: false,
        ..rich()
    };
    let mut lib = lib_with(vec![hot(0, 1.0), hot(3, 2.0), hot(4, 3.0)]);
    lib.tracks[0].rating = Some(5);
    let (_, losses) = run(&lib, &caps, &FitPolicy::default());
    let s = LossSummary::new(&losses);
    assert_eq!(s.total, 3);
    assert_eq!(s.count(&LossKind::HotCueDemotedToMemory), 2);
    assert_eq!(s.count(&LossKind::FieldUnsupported("rating".into())), 1);
}

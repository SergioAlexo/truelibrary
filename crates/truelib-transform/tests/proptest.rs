//! Property tests: `fit` output is valid, satisfies the caps, and `fit` is idempotent.

use proptest::collection::vec;
use proptest::prelude::*;
use truelib_core::{Capabilities, ColorSupport, CueKindTag, GridSupport, Limit, LoopSupport};
use truelib_model::arb::{arb_library, arb_rgb};
use truelib_model::Rgb;
use truelib_transform::{fit, pair_losses, satisfies, violations, FitPolicy, KindFallback};

/// Capabilities hold `&'static` slices; tests leak small vectors to build them.
fn leak<T>(v: Vec<T>) -> &'static [T] {
    Box::leak(v.into_boxed_slice())
}

fn arb_limit() -> impl Strategy<Value = Limit> {
    prop_oneof![
        Just(Limit::None),
        (0u32..6).prop_map(Limit::Max),
        Just(Limit::Unlimited),
    ]
}

fn arb_loops() -> impl Strategy<Value = LoopSupport> {
    prop_oneof![
        Just(LoopSupport::None),
        Just(LoopSupport::MemoryOnly),
        (0u8..10, any::<bool>()).prop_map(|(max_hot, shares_slots)| {
            LoopSupport::HotAndMemory {
                max_hot,
                shares_slots,
            }
        }),
    ]
}

fn arb_colors() -> impl Strategy<Value = ColorSupport> {
    prop_oneof![
        Just(ColorSupport::None),
        Just(ColorSupport::Rgb),
        vec(arb_rgb(), 0..8).prop_map(|p: Vec<Rgb>| ColorSupport::Palette(leak(p))),
    ]
}

fn arb_grid_support() -> impl Strategy<Value = GridSupport> {
    prop_oneof![
        Just(GridSupport::None),
        Just(GridSupport::Constant),
        Just(GridSupport::VariableNoBars),
        Just(GridSupport::VariableFromDownbeat),
        Just(GridSupport::Variable),
    ]
}

/// Arbitrary capabilities (any combination, even odd ones).
fn arb_caps() -> impl Strategy<Value = Capabilities> {
    (
        (
            0u8..10,
            arb_limit(),
            arb_loops(),
            any::<u8>(),
            proptest::option::of(0usize..12),
            arb_grid_support(),
        ),
        (arb_colors(), arb_colors(), any::<[bool; 5]>()),
    )
        .prop_map(
            |(
                (hot_cues, memory_cues, loops, kind_mask, max_cue_name_len, grid),
                (cue_colors, track_colors, [cue_names, rating, play_count, folders, smart]),
            )| {
                let kinds: Vec<CueKindTag> = CueKindTag::ALL
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| kind_mask & (1 << i) != 0)
                    .map(|(_, k)| *k)
                    .collect();
                Capabilities {
                    read: true,
                    write: true,
                    hot_cues,
                    memory_cues,
                    loops,
                    cue_kinds: leak(kinds),
                    max_cue_name_len,
                    grid,
                    cue_colors,
                    track_colors,
                    cue_names,
                    rating,
                    play_count,
                    folders,
                    smart_playlists: smart,
                    ..Capabilities::NONE
                }
            },
        )
}

fn arb_policy() -> impl Strategy<Value = FitPolicy> {
    (any::<[bool; 5]>(), any::<bool>()).prop_map(
        |([compact, demote, promote, loops, eval], drop)| FitPolicy {
            compact_slots: compact,
            demote_hot_cues: demote,
            promote_memory_cues: promote,
            loops_to_cues: loops,
            evaluate_smart_rules: eval,
            unsupported_cue_kinds: if drop {
                KindFallback::Drop
            } else {
                KindFallback::MemoryCue
            },
            ..FitPolicy::default()
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// The contract format agents rely on: with the default policy, `fit(arb_library)`
    /// validates cleanly and respects the caps.
    #[test]
    fn fit_output_is_valid_and_satisfies_caps(lib in arb_library(6), caps in arb_caps()) {
        let (out, _) = fit(&lib, &caps, &FitPolicy::default());
        prop_assert_eq!(out.validate(), vec![]);
        prop_assert_eq!(violations(&out, &caps), Vec::<String>::new());
        prop_assert_eq!(out.tracks.len(), lib.tracks.len());
    }

    /// `fit(fit(x)) == fit(x)`, with no further losses, for any policy.
    #[test]
    fn fit_is_idempotent(lib in arb_library(6), caps in arb_caps(), policy in arb_policy()) {
        let (once, _) = fit(&lib, &caps, &policy);
        prop_assert_eq!(once.validate(), vec![]);
        prop_assert!(satisfies(&once, &caps), "{:?}", violations(&once, &caps));
        let (twice, more) = fit(&once, &caps, &policy);
        prop_assert_eq!(&twice, &once);
        prop_assert!(more.is_empty(), "second fit reported {:?}", more);
    }

    /// A library that already satisfies the caps is left alone.
    #[test]
    fn satisfying_input_is_unchanged(lib in arb_library(4), caps in arb_caps()) {
        let (fitted, _) = fit(&lib, &caps, &FitPolicy::default());
        if satisfies(&lib, &caps) {
            prop_assert_eq!(&fitted, &lib);
        }
    }

    /// Fitting to "everything supported" loses nothing; pair_losses agrees.
    #[test]
    fn rich_target_is_lossless(lib in arb_library(4), caps in arb_caps()) {
        let rich = Capabilities {
            hot_cues: 16,
            memory_cues: Limit::Unlimited,
            loops: LoopSupport::HotAndMemory { max_hot: 16, shares_slots: false },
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
        };
        // Without a duration nothing is out of range (arb positions are non-negative).
        let mut lib = lib;
        for t in &mut lib.tracks {
            t.file.duration_ms = None;
        }
        let (out, losses) = fit(&lib, &rich, &FitPolicy::default());
        prop_assert!(losses.is_empty(), "{:?}", losses);
        prop_assert_eq!(out, lib);
        prop_assert!(pair_losses(&caps, &rich).is_empty());
    }
}

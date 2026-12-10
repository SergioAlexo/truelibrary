//! Format trait, format registry, capability descriptors, errors and reports.
//!
//! This crate is the contract between the pipeline/CLI and every format crate (PLAN
//! section 4.4). A format crate implements [`Format`] and exposes
//! `pub fn formats() -> Vec<Box<dyn truelib_core::Format>>`; truelib-cli collects those into
//! a [`Registry`].
//!
//! The canonical model is re-exported as [`model`] so format crates can depend on this crate
//! alone.
//!
//! `test_support` (library comparison under a capability set, used by every format's
//! round-trip test and by the pipeline's verify step) is always available; feature
//! `test-support` adds `test_support::fixture_copy`.
//!
//! Owning task: T02 (see `docs/plan/tasks/`).

#![warn(missing_docs)]

mod caps;
mod error;
mod format;
pub mod io;
mod location;
mod options;
mod registry;
mod report;
mod timing;

pub mod test_support;

/// The canonical data model (`truelib-model`), re-exported for format crates.
pub use truelib_model as model;

pub use caps::{
    Capabilities, ColorSupport, CueKindTag, GridSupport, Limit, LoopSupport, WriteMode,
};
pub use error::{BoxError, Result, TruelibError};
pub use format::Format;
pub use location::{Location, LocationKind};
pub use options::{CuePolicy, ReadOptions, WriteOptions};
pub use registry::Registry;
pub use report::{Loss, LossKind, WriteReport};
pub use test_support::library_diffs_under;
pub use timing::TimingFrame;

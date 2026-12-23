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
//! # Embedding example
//!
//! A host program (for example a DJ tool) builds a [`Registry`] from the format crates it
//! wants, then asks it what it can do. This example uses an empty registry so that it
//! touches no files:
//!
//! ```
//! use truelib_core::{Location, Registry, WriteMode, WriteOptions};
//!
//! // With the format crates as dependencies you would write, for each one:
//! //     registry.extend(truelib_fmt_traktor::formats());
//! let registry = Registry::default();
//! assert!(registry.ids().is_empty());
//! assert!(registry.get("traktor").is_none());
//!
//! // A location is plain data (nothing is opened until a format reads it).
//! let source = Location::file("collection.nml");
//!
//! // Write options default to a fresh library, and can be switched to a dry run.
//! let mut opts = WriteOptions::default();
//! assert_eq!(opts.mode, WriteMode::Create);
//! opts.dry_run = true;
//! assert!(source.path.ends_with("collection.nml"));
//! ```
//!
//! To run a whole conversion (with backups and safety checks) use `truelib-pipeline`.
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

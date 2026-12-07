//! Pioneer rekordbox formats: XML (`rekordbox-xml`), master.db (`rekordbox-db`) and
//! USB/device export (`rekordbox-usb`).
//!
//! Owning tasks (see `docs/plan/tasks/`):
//! - `common` and `xml`: T10
//! - `db`: T16 (read), T21 (write)
//! - `usb`: T22
//!
//! TODO(T02): once `truelib_core::Format` exists, add
//! `pub fn formats() -> Vec<Box<dyn truelib_core::Format>>` here, chaining
//! `xml::formats()`, `db::formats()` and `usb::formats()` (each a stub returning `vec![]`).

pub mod common;
pub mod db;
pub mod usb;
pub mod xml;

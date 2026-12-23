//! Pioneer rekordbox formats: XML (`rekordbox-xml`), master.db (`rekordbox-db`) and
//! USB/device export (`rekordbox-usb`).
//!
//! Owning tasks (see `docs/plan/tasks/`):
//! - `common` and `xml`: T10
//! - `db`: T16 (read), T21 (write)
//! - `usb`: T22

pub mod common;
pub mod db;
pub mod usb;
pub mod xml;

#[cfg(test)]
mod panic_tests;

/// All rekordbox formats: XML, then master.db, then USB export.
pub fn formats() -> Vec<Box<dyn truelib_core::Format>> {
    let mut all = xml::formats();
    all.extend(db::formats());
    all.extend(usb::formats());
    all
}

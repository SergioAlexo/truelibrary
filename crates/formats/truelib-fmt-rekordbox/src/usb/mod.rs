//! rekordbox USB/device export (`rekordbox-usb`).
//!
//! Owning task: T22.

// TODO(T22): USB export writer.

/// The `rekordbox-usb` format (none yet; T22 adds it).
pub fn formats() -> Vec<Box<dyn truelib_core::Format>> {
    vec![]
}

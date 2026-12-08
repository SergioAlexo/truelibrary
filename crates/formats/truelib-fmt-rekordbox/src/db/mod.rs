//! rekordbox master.db (`rekordbox-db`) reader and writer.
//!
//! Owning tasks: T16 (read), T21 (write).

// TODO(T16/T21): master.db reader/writer.

/// The `rekordbox-db` format (none yet; T16 adds it).
pub fn formats() -> Vec<Box<dyn truelib_core::Format>> {
    vec![]
}

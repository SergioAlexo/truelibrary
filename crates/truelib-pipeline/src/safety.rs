//! App-running check (PLAN section 4.5, rule 1). Only ever **reads** the process list.

use std::ffi::OsStr;

use truelib_core::Capabilities;

/// Lists the names of running processes. Injectable so tests never depend on the machine.
pub trait ProcessLister: Send + Sync {
    /// Names of the running processes (executable names, e.g. `"rekordbox.exe"`).
    fn process_names(&self) -> Vec<String>;
}

/// The real process list, read with `sysinfo`. Read-only: it never signals or kills
/// anything.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProcessLister;

impl ProcessLister for SystemProcessLister {
    fn process_names(&self) -> Vec<String> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.processes()
            .values()
            .map(|p| os_to_string(p.name()))
            .collect()
    }
}

fn os_to_string(s: &OsStr) -> String {
    s.to_string_lossy().into_owned()
}

/// Linux truncates process names (`comm`) to 15 bytes.
const LINUX_COMM_LEN: usize = 15;

/// The first of `caps.process_names` that is running, if any. Names compare
/// case-insensitively; a 15-character running name also matches a longer listed name it is
/// a prefix of (Linux truncation).
pub fn running_app(caps: &Capabilities, lister: &dyn ProcessLister) -> Option<String> {
    if caps.process_names.is_empty() {
        return None;
    }
    let running: Vec<String> = lister
        .process_names()
        .into_iter()
        .map(|n| n.to_lowercase())
        .collect();
    caps.process_names
        .iter()
        .find(|want| {
            let want = want.to_lowercase();
            running.iter().any(|r| {
                *r == want
                    || (r.len() == LINUX_COMM_LEN
                        && want.len() > LINUX_COMM_LEN
                        && want.starts_with(r.as_str()))
            })
        })
        .map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Vec<&'static str>);
    impl ProcessLister for Fake {
        fn process_names(&self) -> Vec<String> {
            self.0.iter().map(|s| s.to_string()).collect()
        }
    }

    static CAPS: Capabilities = Capabilities {
        process_names: &["rekordbox.exe", "rekordbox", "Serato DJ Pro"],
        ..Capabilities::NONE
    };

    #[test]
    fn detects_running_app_case_insensitively() {
        assert_eq!(
            running_app(&CAPS, &Fake(vec!["explorer.exe", "REKORDBOX.EXE"])),
            Some("rekordbox.exe".into())
        );
        assert_eq!(
            running_app(&CAPS, &Fake(vec!["Serato DJ Pro"])),
            Some("Serato DJ Pro".into())
        );
        assert_eq!(running_app(&CAPS, &Fake(vec!["rekordbox-helper"])), None);
        assert_eq!(running_app(&Capabilities::NONE, &Fake(vec!["x"])), None);
    }

    #[test]
    fn linux_truncated_names_match() {
        static LONG: Capabilities = Capabilities {
            process_names: &["Engine DJ Desktop"],
            ..Capabilities::NONE
        };
        assert!(running_app(&LONG, &Fake(vec!["Engine DJ Deskt"])).is_some());
    }

    #[test]
    fn system_lister_only_reads() {
        // Smoke test: the real list is readable (and contains at least this test process).
        assert!(!SystemProcessLister.process_names().is_empty());
    }
}

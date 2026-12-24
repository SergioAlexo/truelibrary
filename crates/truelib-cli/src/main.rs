//! `truelib`: move your DJ library between DJ apps, cues intact.
//!
//! Commands (PLAN section 4.6): `formats`, `detect`, `inspect`, `convert`, `sync`,
//! `matrix`, `backup list|restore`, `validate`, `calibrate`. Run `truelib --help` or
//! `truelib <command> --help` for an example of each.
//!
//! Exit codes: 0 ok, 1 error, 2 completed with losses (`--strict`), 3 target app running,
//! 4 user aborted (declined, Ctrl-C, or a confirmation was needed but the session is not
//! interactive).
//!
//! Test hooks (environment): `TRUELIB_BACKUP_DIR` replaces the backup directory;
//! `TRUELIB_FAKE_PROCESSES` (comma-separated names) replaces the process list used by the
//! app-running check.
//!
//! Owning task: T08.

mod args;
mod calibrate;
mod commands;
mod locate;
mod matrix;
mod out;
mod render;

use clap::Parser;
use truelib_core::TruelibError;

use crate::args::Cli;
use crate::commands::UserAbort;
use crate::out::Out;

/// Maps an error to the documented exit code.
fn exit_code(e: &anyhow::Error) -> i32 {
    for cause in e.chain() {
        if cause.downcast_ref::<UserAbort>().is_some() {
            return 4;
        }
        match cause.downcast_ref::<TruelibError>() {
            Some(TruelibError::AppRunning(_)) => return 3,
            Some(TruelibError::Cancelled) => return 4,
            _ => {}
        }
    }
    1
}

fn main() {
    let cli = Cli::parse();
    let out = Out::from_cli(&cli);
    let code = match commands::run(&cli, &out) {
        Ok(code) => code,
        Err(e) => {
            let code = exit_code(&e);
            if out.json {
                let _ = out.json(&serde_json::json!({
                    "error": format!("{e:#}"),
                    "exit_code": code,
                }));
            } else {
                eprintln!("error: {e:#}");
            }
            code
        }
    };
    std::process::exit(code);
}

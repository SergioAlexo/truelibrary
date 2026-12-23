//! Output settings (colour, verbosity, JSON) and the progress bar.

use std::cell::RefCell;
use std::io::IsTerminal;

use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use serde::Serialize;
use truelib_pipeline::{Progress, Stage};

use crate::args::{Cli, ColorChoice};

/// How the command prints.
#[derive(Debug, Clone, Copy)]
pub struct Out {
    /// `--json`.
    pub json: bool,
    /// `--quiet`.
    pub quiet: bool,
    /// `--verbose`.
    pub verbose: bool,
    /// Use ANSI colours on stdout.
    pub color: bool,
}

impl Out {
    /// Settings from the global flags.
    pub fn from_cli(cli: &Cli) -> Out {
        let color = match cli.color {
            ColorChoice::Always => true,
            ColorChoice::Never => false,
            ColorChoice::Auto => {
                !cli.json
                    && std::io::stdout().is_terminal()
                    && std::env::var_os("NO_COLOR").is_none()
            }
        };
        Out {
            json: cli.json,
            quiet: cli.quiet,
            verbose: cli.verbose,
            color,
        }
    }

    fn paint(&self, code: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    /// Bold text.
    pub fn bold(&self, s: &str) -> String {
        self.paint("1", s)
    }
    /// Yellow text (warnings, losses).
    pub fn yellow(&self, s: &str) -> String {
        self.paint("33", s)
    }
    /// Green text (success).
    pub fn green(&self, s: &str) -> String {
        self.paint("32", s)
    }

    /// Prints a JSON document to stdout.
    pub fn json<T: Serialize>(&self, value: &T) -> anyhow::Result<()> {
        println!("{}", serde_json::to_string_pretty(value)?);
        Ok(())
    }

    /// Prints a normal line unless `--quiet`.
    pub fn info(&self, s: impl AsRef<str>) {
        if !self.quiet {
            println!("{}", s.as_ref());
        }
    }

    /// Prints a warning to stderr.
    pub fn warn(&self, s: impl AsRef<str>) {
        eprintln!("{} {}", self.yellow("warning:"), s.as_ref());
    }

    /// True if a progress bar may be drawn.
    pub fn progress_enabled(&self) -> bool {
        !self.json && !self.quiet && std::io::stderr().is_terminal()
    }
}

/// A [`Progress`] drawing one `indicatif` bar on stderr; inert when disabled.
pub struct Bar {
    bar: RefCell<Option<ProgressBar>>,
    enabled: bool,
}

impl Bar {
    /// A bar that draws only if `enabled`.
    pub fn new(enabled: bool) -> Bar {
        Bar {
            bar: RefCell::new(None),
            enabled,
        }
    }

    /// Removes the bar from the screen.
    pub fn finish(&self) {
        if let Some(b) = self.bar.borrow_mut().take() {
            b.finish_and_clear();
        }
    }
}

fn stage_label(stage: Stage) -> &'static str {
    match stage {
        Stage::ReadSource => "reading source",
        Stage::SelectPlaylists => "selecting playlists",
        Stage::MapPaths => "mapping paths",
        Stage::ReadTarget => "reading target",
        Stage::Merge => "merging",
        Stage::Fit => "fitting to target",
        Stage::Plan => "planning",
        Stage::SafetyCheck => "safety checks",
        Stage::Backup => "backing up",
        Stage::Write => "writing",
        Stage::Verify => "verifying",
    }
}

impl Progress for Bar {
    fn start(&self, stage: Stage, total: u64) {
        if !self.enabled {
            return;
        }
        self.finish();
        let bar = if total > 0 {
            let b = ProgressBar::with_draw_target(Some(total), ProgressDrawTarget::stderr());
            b.set_style(
                ProgressStyle::with_template("{msg:<22} [{bar:30}] {pos}/{len}")
                    .unwrap_or_else(|_| ProgressStyle::default_bar())
                    .progress_chars("=> "),
            );
            b
        } else {
            let b = ProgressBar::with_draw_target(None, ProgressDrawTarget::stderr());
            b.set_style(
                ProgressStyle::with_template("{spinner} {msg}")
                    .unwrap_or_else(|_| ProgressStyle::default_spinner()),
            );
            b.enable_steady_tick(std::time::Duration::from_millis(100));
            b
        };
        bar.set_message(stage_label(stage));
        *self.bar.borrow_mut() = Some(bar);
    }

    fn inc(&self, n: u64) {
        if let Some(b) = self.bar.borrow().as_ref() {
            b.inc(n);
        }
    }

    fn message(&self, msg: &str) {
        if !self.enabled {
            return;
        }
        match self.bar.borrow().as_ref() {
            Some(b) => b.println(msg),
            None => eprintln!("{msg}"),
        }
    }
}

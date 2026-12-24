//! Command-line definition (clap derive).

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Move your DJ library between DJ apps: cues, loops, grids and playlists intact.
#[derive(Debug, Parser)]
#[command(
    name = "truelib",
    bin_name = "truelib",
    version,
    about,
    long_about = None,
    after_help = "Exit codes: 0 ok, 1 error, 2 completed with losses (--strict), 3 app running, 4 user aborted.\n\
                  Run `truelib <command> --help` for an example of each command."
)]
pub struct Cli {
    /// Print more detail (timings, every plan item and loss example).
    #[arg(short, long, global = true)]
    pub verbose: bool,
    /// Print only errors (and the bare result of the command).
    #[arg(long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,
    /// Machine-readable output: one JSON document on stdout, no prompts, no progress bars.
    #[arg(long, global = true)]
    pub json: bool,
    /// When to use colours.
    #[arg(long, global = true, value_enum, default_value_t = ColorChoice::Auto)]
    pub color: ColorChoice,
    #[command(subcommand)]
    pub command: Command,
}

/// `--color` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    /// Colour when stdout is a terminal.
    Auto,
    /// Always colour.
    Always,
    /// Never colour.
    Never,
}

/// The subcommands (PLAN section 4.6).
#[derive(Debug, Subcommand)]
pub enum Command {
    /// List supported formats and what each can read and write.
    #[command(after_help = "Example:\n  truelib formats\n  truelib formats --json")]
    Formats,
    /// Find installed DJ libraries on this machine (read-only).
    #[command(after_help = "Example:\n  truelib detect")]
    Detect,
    /// Show what is in a library: tracks, cues, playlists.
    #[command(after_help = "Example:\n  truelib inspect --from traktor\n  \
                  truelib inspect --from rekordbox-xml=C:\\music\\rekordbox.xml --track \"daft punk\" --json")]
    Inspect(InspectArgs),
    /// Convert a library into another format.
    #[command(
        after_help = "Example:\n  truelib convert --from rekordbox-xml=rekordbox.xml --to traktor=collection.nml --dry-run\n  \
                  truelib convert --from serato --to rekordbox-xml=out.xml --map-path D:\\Music=/Volumes/USB/Music"
    )]
    Convert(ConvertArgs),
    /// Merge a library into one or more existing libraries (convert --mode upsert).
    #[command(after_help = "Example:\n  truelib sync --from traktor --to virtualdj,engine")]
    Sync(ConvertArgs),
    /// Show what each pair of formats can carry over and what is lost.
    #[command(
        after_help = "Example:\n  truelib matrix\n  truelib matrix --markdown > docs/CAPABILITIES.md"
    )]
    Matrix {
        /// Print Markdown (the text of docs/CAPABILITIES.md) instead of a plain table.
        #[arg(long)]
        markdown: bool,
    },
    /// List or restore the automatic backups taken before every write.
    #[command(subcommand)]
    Backup(BackupCommand),
    /// Measure an app's raw hot-cue-A offsets on the click-track fixtures (read-only).
    #[command(
        after_help = "Example:\n  truelib calibrate --from traktor=collection.nml --app-version \"Traktor Pro 3.11.1 / Windows 11\"\n  \
                  truelib calibrate --from rekordbox-xml=rekordbox.xml --app-version \"rekordbox 7.0.9\" --json"
    )]
    Calibrate(CalibrateArgs),
    /// Parse a library and report problems (writes nothing).
    #[command(after_help = "Example:\n  truelib validate --from rekordbox-xml=rekordbox.xml")]
    Validate(ValidateArgs),
}

/// `backup` subcommands.
#[derive(Debug, Subcommand)]
pub enum BackupCommand {
    /// List the backups, oldest first.
    #[command(after_help = "Example:\n  truelib backup list")]
    List,
    /// Put the files of a backup back exactly as they were.
    #[command(after_help = "Example:\n  truelib backup restore 20260101T120000Z")]
    Restore {
        /// Backup ID (see `truelib backup list`).
        id: String,
        /// Restore even if the DJ app is running.
        #[arg(long)]
        force: bool,
        /// Do not ask for confirmation (required when not on a terminal).
        #[arg(long)]
        yes: bool,
    },
}

/// Arguments of `inspect`.
#[derive(Debug, Args)]
pub struct InspectArgs {
    /// Library to read: `<format>` (auto-detected) or `<format>=<path>`.
    #[arg(long, value_name = "FMT[=PATH]")]
    pub from: String,
    /// Only tracks whose artist, title or path contains this text (case-insensitive).
    #[arg(long, value_name = "TEXT")]
    pub track: Option<String>,
    /// Also read per-drive databases (VirtualDJ).
    #[arg(long)]
    pub include_drive_databases: bool,
}

/// Arguments of `validate`.
#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Library to read: `<format>` (auto-detected) or `<format>=<path>`.
    #[arg(long, value_name = "FMT[=PATH]")]
    pub from: String,
    /// Also read per-drive databases (VirtualDJ).
    #[arg(long)]
    pub include_drive_databases: bool,
}

/// Arguments of `calibrate`.
#[derive(Debug, Args)]
pub struct CalibrateArgs {
    /// Library saved by the DJ app, with hot cue A on the click of each click-track fixture:
    /// `<format>` (auto-detected) or `<format>=<path>`.
    #[arg(long, value_name = "FMT[=PATH]")]
    pub from: String,
    /// App name and version, cited in the `timing.toml` snippet (e.g. "Serato DJ Lite 3.1.2").
    #[arg(long, value_name = "TEXT")]
    pub app_version: String,
    /// GROUND_TRUTH.json of the fixtures [default: tests/fixtures/audio/GROUND_TRUTH.json].
    #[arg(long, value_name = "FILE")]
    pub ground_truth: Option<PathBuf>,
    /// Folder with the original fixture audio files, used to probe codec and LAME header and
    /// to match tracks by hash [default: the folder of the ground-truth file].
    #[arg(long, value_name = "DIR")]
    pub audio_dir: Option<PathBuf>,
    /// Also read per-drive databases (VirtualDJ).
    #[arg(long)]
    pub include_drive_databases: bool,
}

/// `--mode` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    /// Produce a fresh library file.
    Create,
    /// Merge into the existing library; never deletes.
    Upsert,
    /// Like upsert, but removes what the source does not have.
    Replace,
}

/// `--cues` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CuesArg {
    /// Replace the target's cues with the source's.
    Overwrite,
    /// Only write cues on target tracks that have none.
    FillEmpty,
    /// Never touch the target's cues.
    Skip,
}

/// Arguments of `convert` and `sync`.
#[derive(Debug, Args)]
pub struct ConvertArgs {
    /// Source: `<format>` (auto-detected) or `<format>=<path>`.
    #[arg(long, value_name = "FMT[=PATH]")]
    pub from: String,
    /// Target(s): `<format>[=<path>]`; `sync` accepts a comma-separated list.
    #[arg(long, value_name = "FMT[=PATH]")]
    pub to: String,
    /// Only this playlist or folder (name or `Folder/Name` path) and its tracks. Repeatable.
    #[arg(long, value_name = "NAME|PATH")]
    pub playlist: Vec<String>,
    /// Write mode (`convert` default: create; `sync` default: upsert).
    #[arg(long, value_enum)]
    pub mode: Option<ModeArg>,
    /// What to do with cues of tracks that already exist in the target.
    #[arg(long, value_enum, default_value_t = CuesArg::Overwrite)]
    pub cues: CuesArg,
    /// Rewrite a path prefix: `D:\Music=/Volumes/USB/Music`. Repeatable, applied in order.
    #[arg(long, value_name = "FROM=TO")]
    pub map_path: Vec<String>,
    /// Fit policy setting `key=value` (e.g. `loops-to-cues=false`). Repeatable.
    #[arg(long, value_name = "KEY=VALUE")]
    pub fit: Vec<String>,
    /// Format-specific write option `key=value` (e.g. `absolute_paths=true`). Repeatable.
    #[arg(long, value_name = "KEY=VALUE")]
    pub format_option: Vec<String>,
    /// Also read per-drive databases of the source (VirtualDJ).
    #[arg(long)]
    pub include_drive_databases: bool,
    /// Show the plan and losses; write nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Confirm up front (required for formats that modify audio files).
    #[arg(long)]
    pub yes: bool,
    /// Write even if the target app is running (dangerous).
    #[arg(long)]
    pub force: bool,
    /// Allow experimental writers (e.g. the rekordbox database).
    #[arg(long)]
    pub experimental: bool,
    /// Exit with code 2 if anything was lost.
    #[arg(long)]
    pub strict: bool,
    /// Write the full outcome as JSON to this file.
    #[arg(long, value_name = "FILE")]
    pub report: Option<PathBuf>,
}

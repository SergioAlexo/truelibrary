//! `gen-fixtures [--long] [--no-ffmpeg] [--out DIR]`
//!
//! Default output: `tests/fixtures/audio/` (short, committed set). `--long` writes the 90 s
//! brief-length set to `tests/fixtures/audio/long/` (git-ignored).

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut long = false;
    let mut use_ffmpeg = true;
    let mut out: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--long") => long = true,
            Some("--no-ffmpeg") => use_ffmpeg = false,
            Some("--out") => match args.next() {
                Some(p) => out = Some(PathBuf::from(p)),
                None => return usage("--out needs a directory"),
            },
            Some("-h" | "--help") => return usage(""),
            _ => return usage(&format!("unknown argument {a:?}")),
        }
    }
    let out = out.unwrap_or_else(|| {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("audio");
        if long {
            base.join("long")
        } else {
            base
        }
    });
    match gen_fixtures::generate(&out, long, use_ffmpeg) {
        Ok(m) => {
            println!("wrote {} files to {}", m.files.len(), out.display());
            match &m.ffmpeg {
                Some(v) => println!("encoder: {v}"),
                None => println!("ffmpeg not used"),
            }
            for f in &m.missing {
                println!("missing: {} ({})", f.file, f.reason);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("gen-fixtures: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage(err: &str) -> ExitCode {
    if !err.is_empty() {
        eprintln!("gen-fixtures: {err}");
    }
    eprintln!("usage: gen-fixtures [--long] [--no-ffmpeg] [--out DIR]");
    if err.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

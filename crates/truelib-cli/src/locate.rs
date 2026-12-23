//! The `--from fmt[=path]` / `--to fmt[=path]` location syntax and the format registry.

use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use truelib_core::{Location, LocationKind, Registry};
use truelib_model::FormatId;

/// The registry with every format crate's `formats()` (PLAN section 4.1).
pub fn build_registry() -> Registry {
    let mut r = Registry::default();
    r.extend(truelib_fmt_rekordbox::formats());
    r.extend(truelib_fmt_traktor::formats());
    r.extend(truelib_fmt_serato::formats());
    r.extend(truelib_fmt_virtualdj::formats());
    r.extend(truelib_fmt_engine::formats());
    r.extend(truelib_fmt_mixxx::formats());
    r.extend(truelib_fmt_djay::formats());
    r.extend(truelib_fmt_djuced::formats());
    r.extend(truelib_fmt_playlists::formats());
    r.extend(truelib_fmt_misc::formats());
    r
}

/// A parsed `fmt` or `fmt=path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// Format ID as typed.
    pub format: String,
    /// Explicit path, if given.
    pub path: Option<PathBuf>,
}

/// Parses `fmt` or `fmt=path` (split at the first `=`).
pub fn parse_spec(s: &str) -> Result<Spec> {
    let (fmt, path) = match s.split_once('=') {
        Some((f, p)) => (f, Some(p)),
        None => (s, None),
    };
    let fmt = fmt.trim();
    if fmt.is_empty() {
        bail!("empty format in `{s}`; expected <format> or <format>=<path>");
    }
    if let Some(p) = path {
        if p.is_empty() {
            bail!("empty path in `{s}`; expected <format>=<path>");
        }
    }
    Ok(Spec {
        format: fmt.to_string(),
        path: path.map(PathBuf::from),
    })
}

/// What kind of location an explicit path is. Existing paths are inspected; for paths that
/// do not exist yet a trailing separator or a missing extension means a directory, a root
/// means a drive. Never calls `Format::detect`, so explicit paths never trigger a scan of
/// the machine.
pub fn kind_of_path(path: &Path) -> LocationKind {
    if path.parent().is_none() && path.has_root() {
        return LocationKind::Drive;
    }
    if path.is_dir() {
        return LocationKind::Directory;
    }
    if path.is_file() {
        return LocationKind::File;
    }
    let s = path.to_string_lossy();
    if s.ends_with('/') || s.ends_with('\\') || path.extension().is_none() {
        LocationKind::Directory
    } else {
        LocationKind::File
    }
}

/// Resolves a spec to a format ID and location. Without a path the format's `detect()` must
/// find exactly one library.
pub fn resolve(registry: &Registry, spec: &str) -> Result<(FormatId, Location)> {
    let spec = parse_spec(spec)?;
    let Some(format) = registry.get(&spec.format) else {
        let ids: Vec<String> = registry.ids().iter().map(|i| i.to_string()).collect();
        bail!(
            "unknown format `{}`; known formats: {}",
            spec.format,
            ids.join(", ")
        );
    };
    let id = format.id();
    if let Some(path) = spec.path {
        let kind = kind_of_path(&path);
        return Ok((
            id,
            Location {
                path,
                kind,
                label: None,
            },
        ));
    }
    let mut found = format.detect();
    match found.len() {
        0 => bail!("no {id} library found on this machine; give a path: {id}=<path>"),
        1 => Ok((id, found.remove(0))),
        _ => {
            let list: Vec<String> = found
                .iter()
                .map(|l| match &l.label {
                    Some(label) => format!("  {id}={}   ({label})", l.path.display()),
                    None => format!("  {id}={}", l.path.display()),
                })
                .collect();
            bail!(
                "several {id} libraries found; pick one:\n{}",
                list.join("\n")
            )
        }
    }
}

/// Resolves a comma-separated list of specs (`sync --to a,b=path`).
pub fn resolve_many(registry: &Registry, specs: &str) -> Result<Vec<(FormatId, Location)>> {
    specs
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| resolve(registry, s))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_core::{
        Capabilities, Format, ReadOptions, TruelibError, WriteOptions, WriteReport,
    };
    use truelib_model::Library;

    static CAPS: Capabilities = Capabilities::NONE;

    struct Fake {
        id: &'static str,
        found: usize,
    }
    impl Format for Fake {
        fn id(&self) -> FormatId {
            FormatId::new(self.id)
        }
        fn display_name(&self) -> &'static str {
            "Fake"
        }
        fn capabilities(&self) -> &Capabilities {
            &CAPS
        }
        fn detect(&self) -> Vec<Location> {
            (0..self.found)
                .map(|i| Location::file(format!("/fake/{i}.lib")).with_label(format!("copy {i}")))
                .collect()
        }
        fn read(&self, _: &Location, _: &ReadOptions) -> Result<Library, TruelibError> {
            Err(TruelibError::Other("unused".into()))
        }
        fn files_touched(&self, _: &Library, _: &Location) -> Vec<PathBuf> {
            vec![]
        }
        fn write(
            &self,
            _: &Library,
            _: &Location,
            _: &WriteOptions,
        ) -> Result<WriteReport, TruelibError> {
            Err(TruelibError::Other("unused".into()))
        }
    }

    fn reg() -> Registry {
        Registry::new(vec![
            Box::new(Fake {
                id: "none",
                found: 0,
            }),
            Box::new(Fake {
                id: "one",
                found: 1,
            }),
            Box::new(Fake {
                id: "two",
                found: 2,
            }),
        ])
    }

    #[test]
    fn parses_specs() {
        let s = parse_spec("traktor=C:\\Music\\a=b.nml").unwrap();
        assert_eq!(s.format, "traktor");
        assert_eq!(s.path.unwrap(), PathBuf::from("C:\\Music\\a=b.nml"));
        assert_eq!(parse_spec("traktor").unwrap().path, None);
        assert!(parse_spec("=x").is_err());
        assert!(parse_spec("x=").is_err());
    }

    #[test]
    fn auto_detect_zero_one_many() {
        let r = reg();
        let e = resolve(&r, "none").unwrap_err().to_string();
        assert!(e.contains("none=<path>"), "{e}");
        let (id, loc) = resolve(&r, "one").unwrap();
        assert_eq!(id.as_str(), "one");
        assert_eq!(loc.path, PathBuf::from("/fake/0.lib"));
        let e = resolve(&r, "two").unwrap_err().to_string();
        assert!(
            e.contains("/fake/0.lib") && e.contains("/fake/1.lib"),
            "{e}"
        );
        let e = resolve(&r, "nope").unwrap_err().to_string();
        assert!(e.contains("unknown format") && e.contains("two"), "{e}");
    }

    #[test]
    fn explicit_path_skips_detect() {
        let (_, loc) = resolve(&reg(), "two=out/collection.nml").unwrap();
        assert_eq!(loc.kind, LocationKind::File);
        let (_, loc) = resolve(&reg(), "two=out/_Serato_").unwrap();
        assert_eq!(loc.kind, LocationKind::Directory);
        assert_eq!(resolve_many(&reg(), "one,two=x.lib").unwrap().len(), 2);
    }
}

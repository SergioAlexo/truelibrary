//! SQLite helpers: generic row access, schema introspection, the template schema used for
//! `Create`, and a column-aware insert that tolerates columns this crate does not know.

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection};
use std::collections::{BTreeSet, HashMap};
use truelib_core::TruelibError;

pub(crate) type Row = HashMap<String, Value>;

/// Schema versions (major) this crate writes. Everything else is read best-effort only.
pub(crate) const WRITABLE_MAJORS: &[i64] = &[2, 3];

/// Version stamped into databases created from the built-in template.
pub(crate) const TEMPLATE_VERSION: (i64, i64, i64) = (3, 0, 0);

/// Built-in empty library (schema modelled on the public descriptions, see
/// `docs/formats/engine.md`).
pub(crate) const TEMPLATE_DDL: &str = r#"
CREATE TABLE Information (id INTEGER PRIMARY KEY AUTOINCREMENT, uuid TEXT, schemaVersionMajor INTEGER, schemaVersionMinor INTEGER, schemaVersionPatch INTEGER, currentPlayedIndicator INTEGER, lastRekordBoxLibraryImportReadCounter INTEGER);
CREATE TABLE AlbumArt (id INTEGER PRIMARY KEY AUTOINCREMENT, hash TEXT, albumArt BLOB);
CREATE TABLE Track (id INTEGER PRIMARY KEY AUTOINCREMENT, playOrder INTEGER, length INTEGER, bpm INTEGER, year INTEGER, path TEXT, filename TEXT, bitrate INTEGER, bpmAnalyzed REAL, albumArtId INTEGER, fileBytes INTEGER, title TEXT, artist TEXT, album TEXT, genre TEXT, comment TEXT, label TEXT, composer TEXT, remixer TEXT, "key" INTEGER, rating INTEGER, albumArt TEXT, timeLastPlayed INTEGER, isPlayed NUMERIC, fileType TEXT, isAnalyzed NUMERIC, dateCreated INTEGER, dateAdded INTEGER, isAvailable NUMERIC, isMetadataOfPackedTrackChanged NUMERIC, isPerfomanceDataOfPackedTrackChanged NUMERIC, playedIndicator INTEGER, isMetadataImported NUMERIC, pdbImportKey INTEGER, streamingSource TEXT, uri TEXT, isBeatGridLocked NUMERIC, originDatabaseUuid TEXT, originTrackId INTEGER, streamingFlags INTEGER, explicitLyrics NUMERIC, lastEditTime INTEGER);
CREATE TABLE PerformanceData (trackId INTEGER PRIMARY KEY, trackData BLOB, overviewWaveFormData BLOB, beatData BLOB, quickCues BLOB, loops BLOB, thirdPartySourceId INTEGER, activeOnLoadLoops INTEGER);
CREATE TABLE Playlist (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT, parentListId INTEGER, isPersisted NUMERIC, nextListId INTEGER, lastEditTime INTEGER, isExplicitlyExported NUMERIC);
CREATE TABLE PlaylistEntity (id INTEGER PRIMARY KEY AUTOINCREMENT, listId INTEGER, trackId INTEGER, databaseUuid TEXT, nextEntityId INTEGER, membershipReference INTEGER);
CREATE INDEX index_Track_path ON Track (path);
CREATE INDEX index_PlaylistEntity_listId ON PlaylistEntity (listId);
"#;

pub(crate) fn sql_err(e: rusqlite::Error) -> TruelibError {
    TruelibError::Sqlite(e.into())
}

/// Double-quotes an SQL identifier.
pub(crate) fn q(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

/// Reads every row of `sql` into column-name keyed maps.
pub(crate) fn rows(
    conn: &Connection,
    sql: &str,
    params: &[Value],
) -> Result<Vec<Row>, TruelibError> {
    let mut stmt = conn.prepare(sql).map_err(sql_err)?;
    let names: Vec<String> = stmt.column_names().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    let mut it = stmt.query(params_from_iter(params)).map_err(sql_err)?;
    while let Some(r) = it.next().map_err(sql_err)? {
        let mut m = Row::new();
        for (i, n) in names.iter().enumerate() {
            m.insert(n.clone(), r.get::<_, Value>(i).map_err(sql_err)?);
        }
        out.push(m);
    }
    Ok(out)
}

pub(crate) fn int(r: &Row, k: &str) -> Option<i64> {
    match r.get(k)? {
        Value::Integer(i) => Some(*i),
        Value::Real(f) if f.is_finite() => Some(*f as i64),
        Value::Text(t) => t.trim().parse().ok(),
        _ => None,
    }
}

pub(crate) fn real(r: &Row, k: &str) -> Option<f64> {
    match r.get(k)? {
        Value::Integer(i) => Some(*i as f64),
        Value::Real(f) if f.is_finite() => Some(*f),
        Value::Text(t) => t.trim().parse().ok().filter(|f: &f64| f.is_finite()),
        _ => None,
    }
}

/// Non-empty text.
pub(crate) fn text(r: &Row, k: &str) -> Option<String> {
    match r.get(k)? {
        Value::Text(t) if !t.is_empty() => Some(t.clone()),
        _ => None,
    }
}

pub(crate) fn blob<'a>(r: &'a Row, k: &str) -> Option<&'a [u8]> {
    match r.get(k)? {
        Value::Blob(b) if !b.is_empty() => Some(b),
        _ => None,
    }
}

/// One column of a table, from `PRAGMA table_info`.
#[derive(Debug, Clone)]
pub(crate) struct Col {
    pub name: String,
    pub decl: String,
    pub not_null: bool,
    pub has_default: bool,
    pub pk: bool,
}

pub(crate) fn table_cols(conn: &Connection, table: &str) -> Result<Vec<Col>, TruelibError> {
    let rs = rows(conn, &format!("PRAGMA table_info({})", q(table)), &[])?;
    Ok(rs
        .iter()
        .map(|r| Col {
            name: text(r, "name").unwrap_or_default(),
            decl: text(r, "type").unwrap_or_default().to_ascii_uppercase(),
            not_null: int(r, "notnull") == Some(1),
            has_default: !matches!(r.get("dflt_value"), Some(Value::Null) | None),
            pk: int(r, "pk").unwrap_or(0) > 0,
        })
        .collect())
}

/// Where the performance blobs live.
#[derive(Debug, Clone)]
pub(crate) enum PerfLoc {
    /// Columns on `Track`.
    Inline,
    /// A separate table keyed by `key` (`trackId` or `id`).
    Table { key: String },
    /// Not present.
    None,
}

/// What the database looks like.
#[derive(Debug, Clone)]
pub(crate) struct Schema {
    pub version: (i64, i64, i64),
    pub uuid: String,
    pub tables: BTreeSet<String>,
    pub track_cols: Vec<Col>,
    pub perf: PerfLoc,
    pub perf_cols: Vec<Col>,
    pub playlist_cols: Vec<Col>,
    pub entity_cols: Vec<Col>,
}

impl Schema {
    pub fn load(conn: &Connection) -> Result<Schema, TruelibError> {
        let tables: BTreeSet<String> = rows(
            conn,
            "SELECT name FROM sqlite_master WHERE type IN ('table','view')",
            &[],
        )?
        .iter()
        .filter_map(|r| text(r, "name"))
        .collect();
        let mut version = (0, 0, 0);
        let mut uuid = String::new();
        if tables.contains("Information") {
            if let Some(r) =
                rows(conn, "SELECT * FROM Information ORDER BY id LIMIT 1", &[])?.first()
            {
                version = (
                    int(r, "schemaVersionMajor").unwrap_or(0),
                    int(r, "schemaVersionMinor").unwrap_or(0),
                    int(r, "schemaVersionPatch").unwrap_or(0),
                );
                uuid = text(r, "uuid").unwrap_or_default();
            }
        }
        let cols = |t: &str| -> Result<Vec<Col>, TruelibError> {
            if tables.contains(t) {
                table_cols(conn, t)
            } else {
                Ok(Vec::new())
            }
        };
        let track_cols = cols("Track")?;
        let perf_cols = cols("PerformanceData")?;
        let has = |cs: &[Col], n: &str| cs.iter().any(|c| c.name == n);
        let perf = if has(&track_cols, "beatData") {
            PerfLoc::Inline
        } else if has(&perf_cols, "trackId") {
            PerfLoc::Table {
                key: "trackId".into(),
            }
        } else if has(&perf_cols, "id") {
            PerfLoc::Table { key: "id".into() }
        } else {
            PerfLoc::None
        };
        Ok(Schema {
            version,
            uuid,
            playlist_cols: cols("Playlist")?,
            entity_cols: cols("PlaylistEntity")?,
            tables,
            track_cols,
            perf,
            perf_cols,
        })
    }

    pub fn version_string(&self) -> String {
        format!("{}.{}.{}", self.version.0, self.version.1, self.version.2)
    }

    pub fn has_playlists(&self) -> bool {
        self.tables.contains("Playlist") && self.tables.contains("PlaylistEntity")
    }

    /// `Ok` if this crate may write the database.
    pub fn check_writable(&self) -> Result<(), TruelibError> {
        let need = |c: &[Col], names: &[&str]| names.iter().all(|n| c.iter().any(|x| x.name == *n));
        let ok = WRITABLE_MAJORS.contains(&self.version.0)
            && self.tables.contains("Track")
            && need(&self.track_cols, &["id", "path", "title"])
            && need(
                &self.playlist_cols,
                &["id", "title", "parentListId", "nextListId"],
            )
            && need(
                &self.entity_cols,
                &["id", "listId", "trackId", "nextEntityId"],
            )
            && !matches!(self.perf, PerfLoc::None);
        if ok {
            Ok(())
        } else {
            Err(TruelibError::UnsupportedVersion {
                format: truelib_model::FormatId::ENGINE,
                found: format!(
                    "{} (tables: {})",
                    self.version_string(),
                    self.tables.iter().cloned().collect::<Vec<_>>().join(", ")
                ),
                supported: "Engine Library schema 2.x or 3.x with Track, Playlist and \
                            PlaylistEntity tables and performance data"
                    .into(),
            })
        }
    }
}

fn default_for(decl: &str) -> Value {
    if decl.contains("INT") || decl.contains("NUM") || decl.contains("BOOL") {
        Value::Integer(0)
    } else if decl.contains("REAL") || decl.contains("FLOA") || decl.contains("DOUB") {
        Value::Real(0.0)
    } else if decl.contains("BLOB") {
        Value::Blob(Vec::new())
    } else {
        Value::Text(String::new())
    }
}

/// Inserts a row, setting only the given columns that exist in the table, and filling any
/// other `NOT NULL` column without a default with a neutral value so unknown schema
/// additions do not make the insert fail. Returns the new rowid.
pub(crate) fn insert(
    tx: &Connection,
    table: &str,
    cols: &[Col],
    values: Vec<(&str, Value)>,
) -> Result<i64, TruelibError> {
    let mut names = Vec::new();
    let mut vals = Vec::new();
    for (n, v) in values {
        if cols.iter().any(|c| c.name == n) {
            names.push(q(n));
            vals.push(v);
        }
    }
    for c in cols {
        if c.not_null && !c.has_default && !c.pk && !names.contains(&q(&c.name)) {
            names.push(q(&c.name));
            vals.push(default_for(&c.decl));
        }
    }
    let sql = if names.is_empty() {
        format!("INSERT INTO {} DEFAULT VALUES", q(table))
    } else {
        format!(
            "INSERT INTO {} ({}) VALUES ({})",
            q(table),
            names.join(","),
            vec!["?"; names.len()].join(",")
        )
    };
    tx.execute(&sql, params_from_iter(vals)).map_err(sql_err)?;
    Ok(tx.last_insert_rowid())
}

/// Updates the given columns (those that exist) of the row with `key_col = key`.
pub(crate) fn update(
    tx: &Connection,
    table: &str,
    cols: &[Col],
    key_col: &str,
    key: i64,
    values: Vec<(&str, Value)>,
) -> Result<(), TruelibError> {
    let mut sets = Vec::new();
    let mut vals = Vec::new();
    for (n, v) in values {
        if cols.iter().any(|c| c.name == n) {
            sets.push(format!("{} = ?", q(n)));
            vals.push(v);
        }
    }
    if sets.is_empty() {
        return Ok(());
    }
    vals.push(Value::Integer(key));
    let sql = format!(
        "UPDATE {} SET {} WHERE {} = ?",
        q(table),
        sets.join(","),
        q(key_col)
    );
    tx.execute(&sql, params_from_iter(vals)).map_err(sql_err)?;
    Ok(())
}

/// Orders `(id, next)` pairs of a linked list: starts at the node nobody points to and
/// follows `next` (0 or an unknown id ends the chain). Nodes not reachable that way (broken
/// links, cycles) are appended by id so nothing is lost.
pub(crate) fn order_chain(items: &[(i64, i64)]) -> Vec<i64> {
    let ids: BTreeSet<i64> = items.iter().map(|x| x.0).collect();
    let next: HashMap<i64, i64> = items.iter().copied().collect();
    let pointed: BTreeSet<i64> = items
        .iter()
        .map(|x| x.1)
        .filter(|n| ids.contains(n))
        .collect();
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut heads: Vec<i64> = ids
        .iter()
        .copied()
        .filter(|i| !pointed.contains(i))
        .collect();
    heads.extend(ids.iter().copied());
    for h in heads {
        let mut cur = h;
        while ids.contains(&cur) && seen.insert(cur) {
            out.push(cur);
            cur = next.get(&cur).copied().unwrap_or(0);
        }
    }
    out
}

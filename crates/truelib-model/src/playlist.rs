//! Playlist tree and the canonical smart-playlist rule language.

use crate::{DateTimeUtc, Extras, FormatId, Key, Rgb, TrackId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A node of the playlist tree.
///
/// Every variant carries `source_ids` and `extras` with the same meaning as on
/// [`crate::Track`]; both default to empty when missing in JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Node {
    /// Folder containing other nodes, in order.
    Folder {
        /// Folder name.
        name: String,
        /// Child nodes, ordered.
        children: Vec<Node>,
        /// Native IDs of this node per format (rekordbox playlist ID, Engine list id, Traktor
        /// UUID, ...).
        #[serde(default)]
        source_ids: BTreeMap<FormatId, String>,
        /// Native data without a model field, keys namespaced `"<format>.<field>"`.
        #[serde(default)]
        extras: Extras,
    },
    /// Static playlist.
    Playlist {
        /// Playlist name.
        name: String,
        /// Tracks in order; duplicates allowed.
        entries: Vec<TrackId>,
        /// Native IDs of this node per format (rekordbox playlist ID, Engine list id, Traktor
        /// UUID, ...).
        #[serde(default)]
        source_ids: BTreeMap<FormatId, String>,
        /// Native data without a model field, keys namespaced `"<format>.<field>"`.
        #[serde(default)]
        extras: Extras,
    },
    /// Smart / intelligent playlist.
    Smart {
        /// Playlist name.
        name: String,
        /// The rules, canonical and/or native.
        rules: SmartRules,
        /// The tracks the rules matched when the source was read (for targets without smart
        /// playlists).
        materialized: Vec<TrackId>,
        /// Native IDs of this node per format (rekordbox playlist ID, Engine list id, Traktor
        /// UUID, ...).
        #[serde(default)]
        source_ids: BTreeMap<FormatId, String>,
        /// Native data without a model field, keys namespaced `"<format>.<field>"`.
        #[serde(default)]
        extras: Extras,
    },
}

impl Node {
    /// A folder with the given children and empty `source_ids` / `extras`.
    pub fn folder(name: impl Into<String>, children: Vec<Node>) -> Node {
        Node::Folder {
            name: name.into(),
            children,
            source_ids: BTreeMap::new(),
            extras: Extras::new(),
        }
    }

    /// A static playlist with the given entries and empty `source_ids` / `extras`.
    pub fn playlist(name: impl Into<String>, entries: Vec<TrackId>) -> Node {
        Node::Playlist {
            name: name.into(),
            entries,
            source_ids: BTreeMap::new(),
            extras: Extras::new(),
        }
    }

    /// A smart playlist with the given rules and materialized tracks, and empty
    /// `source_ids` / `extras`.
    pub fn smart(name: impl Into<String>, rules: SmartRules, materialized: Vec<TrackId>) -> Node {
        Node::Smart {
            name: name.into(),
            rules,
            materialized,
            source_ids: BTreeMap::new(),
            extras: Extras::new(),
        }
    }

    /// The node's name.
    pub fn name(&self) -> &str {
        match self {
            Node::Folder { name, .. } | Node::Playlist { name, .. } | Node::Smart { name, .. } => {
                name
            }
        }
    }

    /// Mutable access to the node's name.
    pub fn name_mut(&mut self) -> &mut String {
        match self {
            Node::Folder { name, .. } | Node::Playlist { name, .. } | Node::Smart { name, .. } => {
                name
            }
        }
    }

    /// Native IDs of this node per format.
    pub fn source_ids(&self) -> &BTreeMap<FormatId, String> {
        match self {
            Node::Folder { source_ids, .. }
            | Node::Playlist { source_ids, .. }
            | Node::Smart { source_ids, .. } => source_ids,
        }
    }

    /// Mutable access to the native IDs of this node.
    pub fn source_ids_mut(&mut self) -> &mut BTreeMap<FormatId, String> {
        match self {
            Node::Folder { source_ids, .. }
            | Node::Playlist { source_ids, .. }
            | Node::Smart { source_ids, .. } => source_ids,
        }
    }

    /// Native data of this node without a model field.
    pub fn extras(&self) -> &Extras {
        match self {
            Node::Folder { extras, .. }
            | Node::Playlist { extras, .. }
            | Node::Smart { extras, .. } => extras,
        }
    }

    /// Mutable access to the node's extras.
    pub fn extras_mut(&mut self) -> &mut Extras {
        match self {
            Node::Folder { extras, .. }
            | Node::Playlist { extras, .. }
            | Node::Smart { extras, .. } => extras,
        }
    }

    /// `true` for [`Node::Folder`].
    pub fn is_folder(&self) -> bool {
        matches!(self, Node::Folder { .. })
    }

    /// Track entries of a playlist (`entries`) or smart playlist (`materialized`); empty for a
    /// folder.
    pub fn track_ids(&self) -> &[TrackId] {
        match self {
            Node::Folder { .. } => &[],
            Node::Playlist { entries, .. } => entries,
            Node::Smart { materialized, .. } => materialized,
        }
    }
}

/// Smart playlist rules: the canonical form when the reader could translate them, and the
/// native form verbatim for round-tripping into the same format.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartRules {
    /// Rules in the canonical language, if translatable.
    pub canonical: Option<RuleSet>,
    /// Native rule data as stored by the source format.
    pub native: Option<(FormatId, String)>,
}

/// A set of rules combined with AND (`match_all`) or OR.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleSet {
    /// `true`: all rules must match; `false`: any rule.
    pub match_all: bool,
    /// The rules.
    pub rules: Vec<Rule>,
}

/// One smart-playlist condition: `field op value`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// Track property being tested.
    pub field: RuleField,
    /// Comparison.
    pub op: RuleOp,
    /// Operand(s). `Between` uses [`RuleValue::Range`]; `InLast` carries its own operand
    /// and uses [`RuleValue::None`].
    pub value: RuleValue,
}

/// Track property a [`Rule`] tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RuleField {
    /// [`crate::Track::bpm`].
    Bpm,
    /// [`crate::Track::key`].
    Key,
    /// Genre tag.
    Genre,
    /// Artist tag.
    Artist,
    /// Title tag.
    Title,
    /// [`crate::Track::rating`].
    Rating,
    /// [`crate::Track::date_added`].
    DateAdded,
    /// Comment tag.
    Comment,
    /// Label tag.
    Label,
    /// Year tag.
    Year,
    /// Track colour.
    Color,
    /// [`crate::Track::play_count`].
    PlayCount,
}

/// Comparison operator of a [`Rule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RuleOp {
    /// Equal.
    Is,
    /// Not equal.
    IsNot,
    /// Text contains.
    Contains,
    /// Text does not contain.
    NotContains,
    /// Text starts with.
    StartsWith,
    /// Greater than.
    Gt,
    /// Less than.
    Lt,
    /// Inclusive range (value is [`RuleValue::Range`]).
    Between,
    /// Date within the last N days.
    InLast(u32),
}

/// Operand of a [`Rule`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum RuleValue {
    /// No operand (e.g. for [`RuleOp::InLast`]).
    #[default]
    None,
    /// Text.
    Text(String),
    /// Number (BPM, rating, year, play count).
    Number(f64),
    /// Inclusive numeric range.
    Range(f64, f64),
    /// Musical key.
    Key(Key),
    /// Point in time.
    Date(DateTimeUtc),
    /// Colour.
    Color(Rgb),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_helpers() {
        let p = Node::playlist("A", vec![TrackId(1), TrackId(1)]);
        let s = Node::smart("S", SmartRules::default(), vec![TrackId(2)]);
        let f = Node::folder("F", vec![p.clone(), s.clone()]);
        assert_eq!(p.name(), "A");
        assert_eq!(f.name(), "F");
        assert!(f.is_folder() && !p.is_folder());
        assert_eq!(p.track_ids(), &[TrackId(1), TrackId(1)]);
        assert_eq!(s.track_ids(), &[TrackId(2)]);
        assert!(f.track_ids().is_empty());
        assert!(f.source_ids().is_empty() && s.extras().is_empty());
    }

    #[test]
    fn constructors_match_literals() {
        let p = Node::playlist(String::from("P"), vec![TrackId(3)]);
        assert_eq!(
            p,
            Node::Playlist {
                name: "P".into(),
                entries: vec![TrackId(3)],
                source_ids: BTreeMap::new(),
                extras: Extras::new(),
            }
        );
        let s = Node::smart("S", SmartRules::default(), vec![TrackId(4)]);
        assert_eq!(
            s,
            Node::Smart {
                name: "S".into(),
                rules: SmartRules::default(),
                materialized: vec![TrackId(4)],
                source_ids: BTreeMap::new(),
                extras: Extras::new(),
            }
        );
        assert_eq!(
            Node::folder("F", vec![p.clone(), s.clone()]),
            Node::Folder {
                name: "F".into(),
                children: vec![p, s],
                source_ids: BTreeMap::new(),
                extras: Extras::new(),
            }
        );
    }

    #[test]
    fn node_accessors_mut() {
        for mut n in [
            Node::folder("F", vec![]),
            Node::playlist("P", vec![]),
            Node::smart("S", SmartRules::default(), vec![]),
        ] {
            *n.name_mut() = "renamed".into();
            n.source_ids_mut()
                .insert(FormatId::REKORDBOX_DB, "1234".into());
            n.extras_mut()
                .insert("engine.list_type".into(), serde_json::Value::from(1));
            assert_eq!(n.name(), "renamed");
            assert_eq!(n.source_ids()[&FormatId::REKORDBOX_DB], "1234");
            assert_eq!(n.extras()["engine.list_type"], serde_json::Value::from(1));
            let json = serde_json::to_string(&n).unwrap();
            assert_eq!(serde_json::from_str::<Node>(&json).unwrap(), n);
        }
    }

    #[test]
    fn node_json_without_ids_or_extras_deserializes() {
        let json = r#"[
            {"Folder": {"name": "F", "children": [
                {"Playlist": {"name": "P", "entries": [0, 1]}}
            ]}},
            {"Smart": {"name": "S", "rules": {}, "materialized": [2]}}
        ]"#;
        let nodes: Vec<Node> = serde_json::from_str(json).unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].name(), "F");
        assert!(nodes[0].source_ids().is_empty() && nodes[0].extras().is_empty());
        let Node::Folder { children, .. } = &nodes[0] else {
            panic!("expected folder");
        };
        assert_eq!(children[0].track_ids(), &[TrackId(0), TrackId(1)]);
        assert!(children[0].source_ids().is_empty() && children[0].extras().is_empty());
        assert_eq!(nodes[1].track_ids(), &[TrackId(2)]);
        assert!(nodes[1].source_ids().is_empty() && nodes[1].extras().is_empty());
    }

    #[test]
    fn rules_serde() {
        let rs = RuleSet {
            match_all: true,
            rules: vec![
                Rule {
                    field: RuleField::Bpm,
                    op: RuleOp::Between,
                    value: RuleValue::Range(120.0, 128.0),
                },
                Rule {
                    field: RuleField::DateAdded,
                    op: RuleOp::InLast(30),
                    value: RuleValue::None,
                },
                Rule {
                    field: RuleField::Key,
                    op: RuleOp::Is,
                    value: RuleValue::Key(Key {
                        tonic: 9,
                        minor: true,
                    }),
                },
            ],
        };
        let json = serde_json::to_string(&rs).unwrap();
        assert_eq!(serde_json::from_str::<RuleSet>(&json).unwrap(), rs);
    }
}

//! Playlist tree and the canonical smart-playlist rule language.

use crate::{DateTimeUtc, FormatId, Key, Rgb, TrackId};
use serde::{Deserialize, Serialize};

/// A node of the playlist tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Node {
    /// Folder containing other nodes, in order.
    Folder {
        /// Folder name.
        name: String,
        /// Child nodes, ordered.
        children: Vec<Node>,
    },
    /// Static playlist.
    Playlist {
        /// Playlist name.
        name: String,
        /// Tracks in order; duplicates allowed.
        entries: Vec<TrackId>,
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
    },
}

impl Node {
    /// The node's name.
    pub fn name(&self) -> &str {
        match self {
            Node::Folder { name, .. } | Node::Playlist { name, .. } | Node::Smart { name, .. } => {
                name
            }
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
        let p = Node::Playlist {
            name: "A".into(),
            entries: vec![TrackId(1), TrackId(1)],
        };
        let s = Node::Smart {
            name: "S".into(),
            rules: SmartRules::default(),
            materialized: vec![TrackId(2)],
        };
        let f = Node::Folder {
            name: "F".into(),
            children: vec![p.clone(), s.clone()],
        };
        assert_eq!(p.name(), "A");
        assert_eq!(f.name(), "F");
        assert!(f.is_folder() && !p.is_folder());
        assert_eq!(p.track_ids(), &[TrackId(1), TrackId(1)]);
        assert_eq!(s.track_ids(), &[TrackId(2)]);
        assert!(f.track_ids().is_empty());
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

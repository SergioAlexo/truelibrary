//! `djmdPlaylist.SmartList` (an XML `NODE` of `CONDITION`s) to the canonical [`RuleSet`], and
//! a small evaluator so the matching tracks can be materialized for targets without smart
//! playlists.
//!
//! Property names and operator numbers follow pyrekordbox's `smartlist.py` (MIT) and
//! rb-exp's `smart.rs` (MIT, see `THIRD_PARTY.md`). Only rules whose encoding is known are
//! translated; a list with any other rule keeps its native XML only.

use chrono::{NaiveDate, Utc};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use truelib_core::model::{Key, Rule, RuleField, RuleOp, RuleSet, RuleValue, Track};

/// One `CONDITION`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub property: String,
    pub operator: u8,
    pub unit: String,
    pub left: String,
    pub right: String,
}

/// A parsed smart list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartList {
    /// `LogicalOperator` 1 = match all, 2 = match any.
    pub all: bool,
    pub conditions: Vec<Condition>,
}

fn attr(e: &BytesStart<'_>, name: &str) -> Result<String, String> {
    for a in e.attributes() {
        let a = a.map_err(|err| err.to_string())?;
        if a.key.0 == name {
            let v = a
                .normalized_value(XmlVersion::Explicit1_0)
                .map_err(|err| err.to_string())?;
            return Ok(v.into_owned());
        }
    }
    Ok(String::new())
}

/// Parses the XML stored in `SmartList`.
pub fn parse(xml: &str) -> Result<SmartList, String> {
    let mut reader = Reader::from_str(xml);
    let mut list: Option<SmartList> = None;
    loop {
        match reader
            .read_event()
            .map_err(|e| format!("unreadable rules ({e})"))?
        {
            Event::Start(e) | Event::Empty(e) => match e.name().0 {
                "NODE" if list.is_none() => {
                    list = Some(SmartList {
                        all: attr(&e, "LogicalOperator")? != "2",
                        conditions: Vec::new(),
                    });
                }
                "NODE" => return Err("nested rule groups are not supported".into()),
                "CONDITION" => {
                    let l = list.as_mut().ok_or("a rule outside the rule list")?;
                    l.conditions.push(Condition {
                        property: attr(&e, "PropertyName")?,
                        operator: attr(&e, "Operator")?.trim().parse().unwrap_or(0),
                        unit: attr(&e, "ValueUnit")?,
                        left: attr(&e, "ValueLeft")?,
                        right: attr(&e, "ValueRight")?,
                    });
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    list.ok_or_else(|| "no rules".to_string())
}

fn field_of(property: &str) -> Option<RuleField> {
    Some(match property {
        "genre" => RuleField::Genre,
        "artist" => RuleField::Artist,
        "name" => RuleField::Title,
        "comments" => RuleField::Comment,
        "label" => RuleField::Label,
        "bpm" => RuleField::Bpm,
        "rating" => RuleField::Rating,
        "year" => RuleField::Year,
        "counter" => RuleField::PlayCount,
        "stockDate" | "dateCreated" => RuleField::DateAdded,
        "key" => RuleField::Key,
        _ => return None,
    })
}

fn is_text(f: RuleField) -> bool {
    matches!(
        f,
        RuleField::Genre
            | RuleField::Artist
            | RuleField::Title
            | RuleField::Comment
            | RuleField::Label
    )
}

fn parse_date(s: &str) -> Option<chrono::DateTime<Utc>> {
    let d = NaiveDate::parse_from_str(s.trim().get(..10)?, "%Y-%m-%d").ok()?;
    Some(d.and_hms_opt(0, 0, 0)?.and_utc())
}

fn translate(c: &Condition) -> Result<Rule, String> {
    let field =
        field_of(&c.property).ok_or_else(|| format!("rule \"{}\" is not mapped", c.property))?;
    let unsupported = || {
        format!(
            "operator {} on \"{}\" is not mapped",
            c.operator, c.property
        )
    };
    let num = |s: &str| {
        s.trim()
            .parse::<f64>()
            .map_err(|_| format!("bad number in \"{}\"", c.property))
    };
    let (op, value) = match (field, c.operator) {
        (f, 1 | 2 | 8 | 9 | 10) if is_text(f) => {
            let op = match c.operator {
                1 => RuleOp::Is,
                2 => RuleOp::IsNot,
                8 => RuleOp::Contains,
                9 => RuleOp::NotContains,
                _ => RuleOp::StartsWith,
            };
            (op, RuleValue::Text(c.left.clone()))
        }
        (RuleField::Key, 1 | 2) => {
            let k = Key::parse(c.left.trim()).map_err(|_| format!("bad key {:?}", c.left))?;
            (
                if c.operator == 1 {
                    RuleOp::Is
                } else {
                    RuleOp::IsNot
                },
                RuleValue::Key(k),
            )
        }
        (RuleField::Bpm | RuleField::Rating | RuleField::Year | RuleField::PlayCount, 1..=5) => {
            match c.operator {
                1 => (RuleOp::Is, RuleValue::Number(num(&c.left)?)),
                2 => (RuleOp::IsNot, RuleValue::Number(num(&c.left)?)),
                3 => (RuleOp::Gt, RuleValue::Number(num(&c.left)?)),
                4 => (RuleOp::Lt, RuleValue::Number(num(&c.left)?)),
                _ => (
                    RuleOp::Between,
                    RuleValue::Range(num(&c.left)?, num(&c.right)?),
                ),
            }
        }
        (RuleField::DateAdded, 6) => {
            let n = num(&c.left)?;
            let days = if c.unit == "month" { n * 30.0 } else { n };
            if !(0.0..=1.0e6).contains(&days) {
                return Err("bad day count".into());
            }
            // Range checked above, whole days.
            (RuleOp::InLast(days as u32), RuleValue::None)
        }
        (RuleField::DateAdded, 1..=5) => {
            let d = parse_date(&c.left).ok_or("bad date")?;
            match c.operator {
                1 => (RuleOp::Is, RuleValue::Date(d)),
                2 => (RuleOp::IsNot, RuleValue::Date(d)),
                3 => (RuleOp::Gt, RuleValue::Date(d)),
                4 => (RuleOp::Lt, RuleValue::Date(d)),
                _ => return Err(unsupported()),
            }
        }
        _ => return Err(unsupported()),
    };
    Ok(Rule { field, op, value })
}

/// The canonical rules, or why the list cannot be translated.
pub fn to_rule_set(list: &SmartList) -> Result<RuleSet, String> {
    if list.conditions.is_empty() {
        return Err("no conditions".into());
    }
    let rules = list
        .conditions
        .iter()
        .map(translate)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(RuleSet {
        match_all: list.all,
        rules,
    })
}

fn text_of(t: &Track, f: RuleField) -> String {
    let v = match f {
        RuleField::Genre => &t.tags.genre,
        RuleField::Artist => &t.tags.artist,
        RuleField::Title => &t.tags.title,
        RuleField::Comment => &t.tags.comment,
        RuleField::Label => &t.tags.label,
        _ => &None,
    };
    v.as_deref().unwrap_or("").trim().to_lowercase()
}

fn number_of(t: &Track, f: RuleField) -> Option<f64> {
    match f {
        RuleField::Bpm => t.bpm,
        RuleField::Rating => t.rating.map(f64::from),
        RuleField::Year => t.tags.year.map(f64::from),
        RuleField::PlayCount => t.play_count.map(f64::from),
        _ => None,
    }
}

fn rule_matches(r: &Rule, t: &Track, now: chrono::DateTime<Utc>) -> bool {
    if is_text(r.field) {
        let hay = text_of(t, r.field);
        let RuleValue::Text(n) = &r.value else {
            return false;
        };
        let n = n.trim().to_lowercase();
        return match r.op {
            RuleOp::Is => hay == n,
            RuleOp::IsNot => hay != n,
            RuleOp::Contains => !n.is_empty() && hay.contains(&n),
            RuleOp::NotContains => n.is_empty() || !hay.contains(&n),
            RuleOp::StartsWith => hay.starts_with(&n),
            _ => false,
        };
    }
    match (&r.field, &r.value) {
        (RuleField::Key, RuleValue::Key(k)) => match r.op {
            RuleOp::Is => t.key == Some(*k),
            RuleOp::IsNot => t.key != Some(*k),
            _ => false,
        },
        (RuleField::DateAdded, v) => {
            let Some(d) = t.date_added else {
                return matches!(r.op, RuleOp::IsNot);
            };
            match (r.op, v) {
                (RuleOp::InLast(n), _) => d > now - chrono::Duration::days(i64::from(n)),
                (RuleOp::Is, RuleValue::Date(x)) => d.date_naive() == x.date_naive(),
                (RuleOp::IsNot, RuleValue::Date(x)) => d.date_naive() != x.date_naive(),
                (RuleOp::Gt, RuleValue::Date(x)) => d.date_naive() > x.date_naive(),
                (RuleOp::Lt, RuleValue::Date(x)) => d.date_naive() < x.date_naive(),
                _ => false,
            }
        }
        (f, v) => {
            let x = number_of(t, *f).unwrap_or(0.0);
            match (r.op, v) {
                (RuleOp::Is, RuleValue::Number(a)) => (x - a).abs() < 0.005,
                (RuleOp::IsNot, RuleValue::Number(a)) => (x - a).abs() >= 0.005,
                (RuleOp::Gt, RuleValue::Number(a)) => x > *a,
                (RuleOp::Lt, RuleValue::Number(a)) => x < *a,
                (RuleOp::Between, RuleValue::Range(a, b)) => x >= a.min(*b) && x <= a.max(*b),
                _ => false,
            }
        }
    }
}

/// Does `t` match `rules` (evaluated now)?
pub fn matches(rules: &RuleSet, t: &Track) -> bool {
    if rules.rules.is_empty() {
        return false;
    }
    let now = Utc::now();
    let one = |r: &Rule| rule_matches(r, t, now);
    if rules.match_all {
        rules.rules.iter().all(one)
    } else {
        rules.rules.iter().any(one)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<NODE Id="7" LogicalOperator="1" AutomaticUpdate="0">
        <CONDITION PropertyName="genre" Operator="1" ValueUnit="" ValueLeft="House &amp; Co" ValueRight=""/>
        <CONDITION PropertyName="bpm" Operator="5" ValueUnit="" ValueLeft="120" ValueRight="130"/>
    </NODE>"#;

    #[test]
    fn parse_and_translate() {
        let l = parse(XML).unwrap();
        assert!(l.all);
        assert_eq!(l.conditions[0].left, "House & Co");
        let rs = to_rule_set(&l).unwrap();
        assert_eq!(rs.rules.len(), 2);
        let mut t = Track::default();
        t.tags.genre = Some("house & co".into());
        t.bpm = Some(125.0);
        assert!(matches(&rs, &t));
        t.bpm = Some(140.0);
        assert!(!matches(&rs, &t));
    }

    #[test]
    fn unknown_rules_are_not_translated() {
        let l = parse(
            r#"<NODE LogicalOperator="2"><CONDITION PropertyName="myTag" Operator="8" ValueLeft="5"/></NODE>"#,
        )
        .unwrap();
        assert!(!l.all);
        assert!(to_rule_set(&l).is_err());
        assert!(parse("<x/>").is_err());
    }
}

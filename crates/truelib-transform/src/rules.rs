//! A small evaluator for canonical smart-playlist rules ([`RuleSet`]).

use truelib_model::{
    approx_eq, DateTimeUtc, Key, Rgb, Rule, RuleField, RuleOp, RuleSet, RuleValue, Track,
    BPM_TOLERANCE,
};

/// True if `track` matches `rules`: all rules (`match_all`) or any rule. An empty rule set
/// matches every track.
///
/// `now` is the reference time for [`RuleOp::InLast`]; with `None` such rules never match.
/// See [`rule_matches`] for the semantics of each rule.
pub fn rules_match(rules: &RuleSet, track: &Track, now: Option<DateTimeUtc>) -> bool {
    if rules.rules.is_empty() {
        return true;
    }
    let mut each = rules.rules.iter().map(|r| rule_matches(r, track, now));
    if rules.match_all {
        each.all(|m| m)
    } else {
        each.any(|m| m)
    }
}

/// True if `track` matches one rule.
///
/// - Text fields (genre, artist, title, comment, label): case-insensitive `Is`, `IsNot`,
///   `Contains`, `NotContains`, `StartsWith`; a missing tag is the empty string. A number
///   operand is compared as text.
/// - Numbers (BPM, rating, year, play count): `Is`/`IsNot` (within 0.001), `Gt`, `Lt`,
///   `Between` (inclusive [`RuleValue::Range`]). A missing rating or play count is 0; a
///   missing BPM or year matches only `IsNot`. A text operand is parsed as a number.
/// - Key: `Is`/`IsNot` with a [`RuleValue::Key`] or a parseable text.
/// - Date added: `Is`/`IsNot` (same UTC day), `Gt` (after), `Lt` (before), `InLast(days)`.
/// - Colour: `Is`/`IsNot` with a [`RuleValue::Color`] or a hex text.
///
/// Any other combination (wrong operand type, unsupported operator) does not match.
pub fn rule_matches(rule: &Rule, track: &Track, now: Option<DateTimeUtc>) -> bool {
    let tags = &track.tags;
    match rule.field {
        RuleField::Genre => text_rule(tags.genre.as_deref(), rule),
        RuleField::Artist => text_rule(tags.artist.as_deref(), rule),
        RuleField::Title => text_rule(tags.title.as_deref(), rule),
        RuleField::Comment => text_rule(tags.comment.as_deref(), rule),
        RuleField::Label => text_rule(tags.label.as_deref(), rule),
        RuleField::Bpm => num_rule(track.bpm, rule),
        RuleField::Year => num_rule(tags.year.map(f64::from), rule),
        RuleField::Rating => num_rule(Some(f64::from(track.rating.unwrap_or(0))), rule),
        RuleField::PlayCount => num_rule(Some(f64::from(track.play_count.unwrap_or(0))), rule),
        RuleField::Key => key_rule(track.key, rule),
        RuleField::DateAdded => date_rule(track.date_added, rule, now),
        RuleField::Color => color_rule(track.color.as_ref().map(|c| c.rgb), rule),
    }
}

fn text_rule(value: Option<&str>, rule: &Rule) -> bool {
    let needle = match &rule.value {
        RuleValue::Text(s) => s.to_lowercase(),
        RuleValue::Number(n) => n.to_string(),
        _ => return false,
    };
    let hay = value.unwrap_or("").to_lowercase();
    match rule.op {
        RuleOp::Is => hay == needle,
        RuleOp::IsNot => hay != needle,
        RuleOp::Contains => hay.contains(&needle),
        RuleOp::NotContains => !hay.contains(&needle),
        RuleOp::StartsWith => hay.starts_with(&needle),
        _ => false,
    }
}

fn num_rule(value: Option<f64>, rule: &Rule) -> bool {
    if let (RuleOp::Between, RuleValue::Range(a, b)) = (rule.op, &rule.value) {
        return value.is_some_and(|v| v >= *a && v <= *b);
    }
    let n = match &rule.value {
        RuleValue::Number(n) => *n,
        RuleValue::Text(s) => match s.trim().parse::<f64>() {
            Ok(n) => n,
            Err(_) => return false,
        },
        _ => return false,
    };
    let eq = value.is_some_and(|v| approx_eq(v, n, BPM_TOLERANCE));
    match rule.op {
        RuleOp::Is => eq,
        RuleOp::IsNot => !eq,
        RuleOp::Gt => value.is_some_and(|v| v > n),
        RuleOp::Lt => value.is_some_and(|v| v < n),
        _ => false,
    }
}

fn key_rule(value: Option<Key>, rule: &Rule) -> bool {
    let k = match &rule.value {
        RuleValue::Key(k) => *k,
        RuleValue::Text(s) => match Key::parse(s) {
            Ok(k) => k,
            Err(_) => return false,
        },
        _ => return false,
    };
    match rule.op {
        RuleOp::Is => value == Some(k),
        RuleOp::IsNot => value != Some(k),
        _ => false,
    }
}

fn date_rule(value: Option<DateTimeUtc>, rule: &Rule, now: Option<DateTimeUtc>) -> bool {
    if let RuleOp::InLast(days) = rule.op {
        let since = now.and_then(|n| {
            chrono::TimeDelta::try_days(i64::from(days)).and_then(|d| n.checked_sub_signed(d))
        });
        return matches!((value, since), (Some(v), Some(s)) if v >= s);
    }
    let RuleValue::Date(d) = &rule.value else {
        return false;
    };
    let same_day = value.is_some_and(|v| v.date_naive() == d.date_naive());
    match rule.op {
        RuleOp::Is => same_day,
        RuleOp::IsNot => !same_day,
        RuleOp::Gt => value.is_some_and(|v| v > *d),
        RuleOp::Lt => value.is_some_and(|v| v < *d),
        _ => false,
    }
}

fn color_rule(value: Option<Rgb>, rule: &Rule) -> bool {
    let c = match &rule.value {
        RuleValue::Color(c) => *c,
        RuleValue::Text(s) => match Rgb::from_hex(s) {
            Ok(c) => c,
            Err(_) => return false,
        },
        _ => return false,
    };
    match rule.op {
        RuleOp::Is => value == Some(c),
        RuleOp::IsNot => value != Some(c),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::TrackColor;

    fn rule(field: RuleField, op: RuleOp, value: RuleValue) -> Rule {
        Rule { field, op, value }
    }

    fn track() -> Track {
        let mut t = Track::default();
        t.tags.genre = Some("Tech House".into());
        t.tags.artist = Some("Somebody".into());
        t.tags.year = Some(2021);
        t.bpm = Some(126.0);
        t.rating = Some(4);
        t.key = Some(Key::parse("8A").unwrap());
        t.date_added = Some(chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap());
        t.color = Some(TrackColor {
            rgb: Rgb(255, 0, 0),
            name: None,
        });
        t
    }

    #[test]
    fn text_rules() {
        let t = track();
        let txt = |op, s: &str| rule(RuleField::Genre, op, RuleValue::Text(s.into()));
        assert!(rule_matches(&txt(RuleOp::Is, "tech house"), &t, None));
        assert!(rule_matches(&txt(RuleOp::Contains, "HOUSE"), &t, None));
        assert!(rule_matches(&txt(RuleOp::StartsWith, "tech"), &t, None));
        assert!(rule_matches(&txt(RuleOp::NotContains, "techno"), &t, None));
        assert!(!rule_matches(&txt(RuleOp::IsNot, "Tech House"), &t, None));
        assert!(!rule_matches(&txt(RuleOp::Gt, "a"), &t, None));
        // Missing tag is the empty string.
        let c = rule(
            RuleField::Comment,
            RuleOp::NotContains,
            RuleValue::Text("x".into()),
        );
        assert!(rule_matches(&c, &t, None));
    }

    #[test]
    fn number_rules() {
        let t = track();
        let bpm = |op, v| rule(RuleField::Bpm, op, v);
        assert!(rule_matches(
            &bpm(RuleOp::Is, RuleValue::Number(126.0)),
            &t,
            None
        ));
        assert!(rule_matches(
            &bpm(RuleOp::Gt, RuleValue::Number(120.0)),
            &t,
            None
        ));
        assert!(!rule_matches(
            &bpm(RuleOp::Lt, RuleValue::Number(120.0)),
            &t,
            None
        ));
        assert!(rule_matches(
            &bpm(RuleOp::Between, RuleValue::Range(120.0, 126.0)),
            &t,
            None
        ));
        assert!(rule_matches(
            &bpm(RuleOp::Is, RuleValue::Text("126".into())),
            &t,
            None
        ));
        let pc = rule(RuleField::PlayCount, RuleOp::Is, RuleValue::Number(0.0));
        assert!(rule_matches(&pc, &t, None));
        let mut no_bpm = track();
        no_bpm.bpm = None;
        assert!(!rule_matches(
            &bpm(RuleOp::Gt, RuleValue::Number(0.0)),
            &no_bpm,
            None
        ));
        assert!(rule_matches(
            &bpm(RuleOp::IsNot, RuleValue::Number(1.0)),
            &no_bpm,
            None
        ));
    }

    #[test]
    fn key_color_date_rules() {
        let t = track();
        let k = rule(RuleField::Key, RuleOp::Is, RuleValue::Text("Am".into()));
        assert!(rule_matches(&k, &t, None));
        let c = rule(
            RuleField::Color,
            RuleOp::Is,
            RuleValue::Color(Rgb(255, 0, 0)),
        );
        assert!(rule_matches(&c, &t, None));
        let c2 = rule(
            RuleField::Color,
            RuleOp::IsNot,
            RuleValue::Text("#00ff00".into()),
        );
        assert!(rule_matches(&c2, &t, None));
        let added = t.date_added.unwrap();
        let in_last = rule(RuleField::DateAdded, RuleOp::InLast(7), RuleValue::None);
        let now = added + chrono::TimeDelta::days(3);
        assert!(rule_matches(&in_last, &t, Some(now)));
        assert!(!rule_matches(&in_last, &t, None));
        let later = added + chrono::TimeDelta::days(30);
        assert!(!rule_matches(&in_last, &t, Some(later)));
        let before = rule(RuleField::DateAdded, RuleOp::Lt, RuleValue::Date(later));
        assert!(rule_matches(&before, &t, None));
        let same = rule(RuleField::DateAdded, RuleOp::Is, RuleValue::Date(added));
        assert!(rule_matches(&same, &t, None));
    }

    #[test]
    fn rule_sets() {
        let t = track();
        let yes = rule(
            RuleField::Genre,
            RuleOp::Contains,
            RuleValue::Text("house".into()),
        );
        let no = rule(RuleField::Rating, RuleOp::Is, RuleValue::Number(5.0));
        let all = RuleSet {
            match_all: true,
            rules: vec![yes.clone(), no.clone()],
        };
        let any = RuleSet {
            match_all: false,
            rules: vec![yes, no],
        };
        assert!(!rules_match(&all, &t, None));
        assert!(rules_match(&any, &t, None));
        assert!(rules_match(&RuleSet::default(), &t, None));
    }
}

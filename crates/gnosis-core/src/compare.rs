//! Wording and metadata evidence for human review, not a truth or authority test.

use std::ops::Range;

use serde::Serialize;

use crate::passage::Passage;

#[cfg(test)]
mod tests;
mod wording;
use wording::{Bound, Duration, Wording, tokenize};

#[derive(Debug, Serialize)]
pub struct Cue {
    pub value: String,
    /// Half-open UTF-8 range in Passage.text, not in the original Markdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_bytes: Option<Range<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
}

impl Cue {
    fn label(value: &str) -> Self {
        Self {
            value: value.into(),
            text_bytes: None,
            seconds: None,
        }
    }

    fn duration(d: &Duration) -> Self {
        Self {
            value: d.compact(),
            text_bytes: Some(d.bytes.clone()),
            seconds: Some(d.seconds),
        }
    }

    fn marker(text: &str, span: Option<Range<usize>>) -> Option<Self> {
        let bytes = span?;
        let value = text[bytes.clone()].split_whitespace().next()?.into();
        Some(Self {
            value,
            text_bytes: Some(bytes),
            seconds: None,
        })
    }
}

/// Comparison evidence, separate from the reasons a pair was retrieved.
#[derive(Debug, Serialize)]
pub struct Trigger {
    pub kind: &'static str,
    pub candidate: Option<Cue>,
    pub other: Option<Cue>,
}

impl Trigger {
    fn pair(kind: &'static str, a: &str, b: &str) -> Self {
        Self {
            kind,
            candidate: Some(Cue::label(a)),
            other: Some(Cue::label(b)),
        }
    }

    fn durations(kind: &'static str, a: &Duration, b: &Duration) -> Self {
        Self {
            kind,
            candidate: Some(Cue::duration(a)),
            other: Some(Cue::duration(b)),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub relation: &'static str,
    pub triggers: Vec<Trigger>,
    pub explanation: String,
    pub action: String,
}

/// Compare one candidate returned by retrieval. A shared number, date or
/// heading alone is not evidence that the passages discuss the same thing.
pub fn compare(draft: &Passage, other: &Passage) -> Option<Comparison> {
    compare_against(draft)(other)
}

/// Tokenize the query once for all hits in its shortlist.
pub fn compare_against(draft: &Passage) -> impl Fn(&Passage) -> Option<Comparison> + '_ {
    let left = tokenize(&draft.text);
    move |other| {
        let comparison = compare_content(draft, other, &left)?;
        Some(apply_context(draft, other, comparison))
    }
}

fn apply_context(draft: &Passage, other: &Passage, mut comparison: Comparison) -> Comparison {
    let mut different = false;
    let mut missing = false;
    for (key, label, x, y) in [
        ("subject", "subject", &draft.subject, &other.subject),
        ("property", "property", &draft.property, &other.property),
        ("scope", "scope", &draft.scope, &other.scope),
        (
            "effective",
            "effective date",
            &draft.effective,
            &other.effective,
        ),
    ] {
        if x != y {
            comparison.triggers.push(Trigger {
                kind: key,
                candidate: x.as_deref().map(Cue::label),
                other: y.as_deref().map(Cue::label),
            });
        }
        match (x, y) {
            (Some(x), Some(y)) if x != y => {
                comparison
                    .explanation
                    .push_str(&format!(" Different {label} labels: {x:?} vs {y:?}."));
                different = true;
            }
            (Some(_), None) | (None, Some(_)) => {
                comparison
                    .explanation
                    .push_str(&format!(" The {label} is unknown on one side."));
                missing = true;
            }
            _ => {}
        }
    }
    if different {
        comparison.relation = "different_context";
        comparison.action =
            "Check whether the labeled contexts overlap; both passages may apply.".into();
    } else if missing {
        comparison.relation = "uncertain";
        comparison.action =
            "Clarify the missing context before treating these as the same claim.".into();
    } else if comparison.relation == "possible_conflict"
        && (draft.scope.is_none() || draft.effective.is_none())
    {
        comparison
            .explanation
            .push_str(" Shared scope and effective period are not established.");
    }

    if draft.deprecated || other.deprecated {
        let status = |p: &Passage| {
            p.deprecated
                .then(|| Cue::label(p.replacement.as_deref().unwrap_or("deprecated")))
        };
        comparison.triggers.push(Trigger {
            kind: "deprecated",
            candidate: status(draft),
            other: status(other),
        });
    }
    for (name, passage) in [("draft", draft), ("existing passage", other)] {
        if let Some(replacement) = &passage.replacement {
            let status = if passage.deprecated {
                " is deprecated and"
            } else {
                ""
            };
            comparison.explanation.push_str(&format!(
                " The {name}{status} lists {replacement:?} as its superseding replacement."
            ));
            comparison.action =
                "Check the replacement and its applicability before relying on superseded wording."
                    .into();
        } else if passage.deprecated {
            comparison.explanation.push_str(&format!(
                " The {name} is deprecated; no replacement is specified."
            ));
            comparison.action =
                "Ask the owner for current wording before relying on a deprecated passage.".into();
        }
    }
    comparison
}

fn compare_content(
    draft: &Passage,
    other: &Passage,
    left: &[wording::Token<'_>],
) -> Option<Comparison> {
    let same_heading = draft.heading == other.heading;
    if same_heading && draft.text == other.text && draft.kind == other.kind {
        return Some(Comparison {
            relation: "duplicate",
            triggers: vec![Trigger::pair("exact", "heading + body", "heading + body")],
            explanation: "The heading and body match exactly.".into(),
            action: "Reference the existing wording if it applies to the same scope and period."
                .into(),
        });
    }
    let right = tokenize(&other.text);
    let (mut a, mut b) = (Wording::new(left), Wording::new(&right));
    if let Some(opening) = a.opposing_opening(left, &draft.text, &b) {
        a = opening;
    } else if let Some(opening) = b.opposing_opening(&right, &other.text, &a) {
        b = opening;
    }
    let paragraph = compare_wording(draft, other, &a, &b, false);
    if paragraph
        .as_ref()
        .is_some_and(|c| c.relation == "possible_conflict")
    {
        return paragraph;
    }
    let mut xs = wording::sentences(&draft.text, left).peekable();
    let mut ys = wording::sentences(&other.text, &right).peekable();
    if xs.peek().is_none_or(|s| s.len() == left.len())
        && ys.peek().is_none_or(|s| s.len() == right.len())
    {
        return paragraph;
    }
    let right = ys.map(Wording::new).collect::<Vec<_>>();
    let mut best = paragraph;
    for x in xs.map(Wording::new) {
        for y in &right {
            if let Some(mut c) = compare_wording(draft, other, &x, y, true) {
                c.explanation.insert_str(0, "Matching sentences: ");
                if c.relation == "possible_conflict" {
                    return Some(c);
                }
                best.get_or_insert(c);
            }
        }
    }
    best
}

fn compare_wording(
    draft: &Passage,
    other: &Passage,
    a: &Wording<'_>,
    b: &Wording<'_>,
    sentence: bool,
) -> Option<Comparison> {
    let same_heading = !sentence && draft.heading == other.heading;
    let keyed = !sentence
        && draft.subject.is_some()
        && draft.subject == other.subject
        && draft.property.is_some()
        && draft.property == other.property;
    let shared = a.terms.intersection(&b.terms).count();
    let longer = a.terms.len().max(b.terms.len());
    let aligned = a.shape == b.shape;
    let quantities = a.duration.as_ref().zip(b.duration.as_ref());
    if sentence && (shared < 2 || shared * 2 < longer) {
        return None;
    }
    let clause = a.changed_clause(b);
    let extension =
        clause.is_some() && (a.shape.starts_with(&b.shape) || b.shape.starts_with(&a.shape));
    let heading_anchor = same_heading && !Wording::new(&tokenize(&draft.heading)).terms.is_empty();
    let similar = shared * 2 >= longer && (shared >= 2 || heading_anchor && shared > 0);
    let short_claim = (same_heading && shared > 0 && (aligned || extension))
        || (heading_anchor && quantities.is_some() && (a.terms == b.terms || extension));
    if !keyed && !similar && !short_claim {
        return None;
    }

    let draft_obs = draft.kind.eq_ignore_ascii_case("observation");
    let other_obs = other.kind.eq_ignore_ascii_case("observation");
    let rule =
        |p: &Passage| p.kind.eq_ignore_ascii_case("rule") || p.kind.eq_ignore_ascii_case("policy");
    let mut evidence = Vec::new();
    let mut triggers = Vec::new();
    if draft.kind != other.kind {
        triggers.push(Trigger::pair("type", &draft.kind, &other.kind));
    }
    let (relation, action) = if draft_obs && rule(other) || other_obs && rule(draft) {
        evidence
            .push("An observation describes a case; a rule or policy prescribes behavior.".into());
        if let Some((x, y)) = quantities {
            let (value, policy) = if draft_obs { (x, y) } else { (y, x) };
            if value.bound == Bound::Value
                && policy.bound != Bound::Value
                && a.negations + b.negations == 0
                && (keyed || a.terms == b.terms)
            {
                let position = if policy.includes(value.seconds) {
                    "within"
                } else {
                    "outside"
                };
                triggers.push(Trigger::durations(position, x, y));
                evidence.push(format!(
                    "If the measure is the same, the observed {} is {position} the stated bound ({}).",
                    value.label, policy.description()
                ));
            }
        }
        (
            "observation_vs_rule",
            "Check the measurement and applicability; keep evidence distinct from policy.",
        )
    } else {
        let mut difference = false;
        if let Some(marker) = clause {
            let exception = marker == "exception";
            triggers.push(Trigger {
                kind: if exception {
                    "exception"
                } else {
                    "alternative"
                },
                candidate: Cue::marker(&draft.text, a.clause_span(exception, &draft.text)),
                other: Cue::marker(&other.text, b.clause_span(exception, &other.text)),
            });
            evidence.push(format!(
                "The wording of an {marker} differs or appears on only one side."
            ));
            difference = true;
        }
        if aligned && a.negations + b.negations == 1 {
            triggers.push(Trigger {
                kind: "negation",
                candidate: Cue::marker(&draft.text, a.negation.clone()),
                other: Cue::marker(&other.text, b.negation.clone()),
            });
            evidence.push("Otherwise similar wording contains a negation on only one side.".into());
            difference = true;
        }
        if let Some((x, y)) = quantities {
            if (x.bound != y.bound || x.seconds != y.seconds)
                && (aligned || shared >= 4 && a.reordered_duration(b))
            {
                let kind = if x.seconds == y.seconds {
                    "boundary"
                } else {
                    "duration"
                };
                triggers.push(Trigger::durations(kind, x, y));
                evidence.push(threshold_change(x, y));
                difference = true;
            } else if x.seconds == y.seconds {
                triggers.push(Trigger::durations("equal_duration", x, y));
                evidence.push(format!(
                    "Both durations normalize to {} seconds.",
                    x.seconds
                ));
            }
        }
        let same_measurement = keyed
            && draft.scope.is_some()
            && draft.scope == other.scope
            && draft.effective.is_some()
            && draft.effective == other.effective;
        if difference && (!(draft_obs && other_obs) || same_measurement) {
            (
                "possible_conflict",
                "Check the conditions and boundary cases with the owner before changing either passage.",
            )
        } else {
            if evidence.is_empty() {
                evidence.push(if draft.kind != other.kind {
                    format!(
                        "Related wording appears under different types: {:?} vs {:?}.",
                        draft.kind, other.kind
                    )
                } else if keyed {
                    let key = format!(
                        "{} / {}",
                        draft.subject.as_deref()?,
                        draft.property.as_deref()?
                    );
                    triggers.push(Trigger::pair("subject_property", &key, &key));
                    "The subject and property match, but the wording or intent differs.".into()
                } else {
                    let words = a
                        .terms
                        .intersection(&b.terms)
                        .copied()
                        .take(3)
                        .collect::<Vec<_>>()
                        .join(", ");
                    triggers.push(Trigger::pair("shared_words", &words, &words));
                    format!("The passages share wording ({words}) but the text or headings differ.")
                });
            }
            (
                "overlap",
                "Compare the full conditions; reference the existing wording only if it means the same thing.",
            )
        }
    };

    Some(Comparison {
        relation,
        triggers,
        explanation: evidence.join(" "),
        action: action.into(),
    })
}

fn threshold_change(draft: &Duration, other: &Duration) -> String {
    if draft.seconds == other.seconds
        && draft.bound != Bound::Value
        && other.bound != Bound::Value
        && draft.includes(draft.seconds) != other.includes(draft.seconds)
    {
        let side = if draft.includes(draft.seconds) {
            "draft"
        } else {
            "existing passage"
        };
        format!(
            "Draft {} vs existing {}. Only the {side} includes the boundary at exactly {}.",
            draft.description(),
            other.description(),
            draft.label
        )
    } else if draft.seconds == other.seconds {
        format!(
            "The threshold wording differs: {} vs {}.",
            draft.description(),
            other.description()
        )
    } else {
        format!(
            "Durations differ: draft {} ({} seconds) vs existing {} ({} seconds).",
            draft.description(),
            draft.seconds,
            other.description(),
            other.seconds
        )
    }
}

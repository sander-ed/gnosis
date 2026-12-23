//! Wording and metadata evidence for human review, not a truth or authority test.

use std::ops::Range;

use serde::Serialize;

use crate::passage::Passage;

#[cfg(test)]
mod tests;
mod wording;
use wording::{Bound, Quantity, Wording, tokenize};

#[derive(Debug, Serialize)]
pub struct Cue {
    pub value: String,
    /// Half-open UTF-8 range in Passage.text, not in the original Markdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_bytes: Option<Range<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
    /// Calendar durations (months and years) as months.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub months: Option<u64>,
}

impl Cue {
    fn label(value: &str) -> Self {
        Self {
            value: value.into(),
            text_bytes: None,
            seconds: None,
            months: None,
        }
    }

    fn quantity(d: &Quantity) -> Self {
        Self {
            value: d.compact(),
            text_bytes: Some(d.bytes.clone()),
            seconds: d.seconds(),
            months: d.months(),
        }
    }

    fn marker(text: &str, span: Option<Range<usize>>) -> Option<Self> {
        let bytes = span?;
        let value = text[bytes.clone()].split_whitespace().next()?.into();
        Some(Self {
            value,
            text_bytes: Some(bytes),
            seconds: None,
            months: None,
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

    fn quantities(kind: &'static str, a: &Quantity, b: &Quantity) -> Self {
        Self {
            kind,
            candidate: Some(Cue::quantity(a)),
            other: Some(Cue::quantity(b)),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub relation: &'static str,
    pub triggers: Vec<Trigger>,
    pub explanation: String,
    pub action: String,
    /// Shared content words over all content words of the compared wording, 0 to 1.
    pub similarity: f64,
}

/// Compare one candidate returned by retrieval. A shared number, date or
/// heading alone is not evidence that the passages discuss the same thing.
pub fn compare(draft: &Passage, other: &Passage) -> Option<Comparison> {
    compare_against(draft)(other)
}

/// Compare one passage with others. `Prepared` analyzes it once for many.
pub fn compare_against(draft: &Passage) -> impl Fn(&Passage) -> Option<Comparison> + '_ {
    let tokens = tokenize(&draft.text);
    move |other| Draft::new(draft, &tokens).compare(other)
}

/// A passage prepared for comparison with all hits of its query.
pub struct Prepared<'a> {
    passage: &'a Passage,
    tokens: Vec<wording::Token<'a>>,
}

impl<'a> Prepared<'a> {
    pub fn new(passage: &'a Passage) -> Self {
        Self {
            passage,
            tokens: tokenize(&passage.text),
        }
    }

    pub fn comparer(&self) -> impl Fn(&Passage) -> Option<Comparison> + '_ {
        let draft = Draft::new(self.passage, &self.tokens);
        move |other| draft.compare(other)
    }
}

struct Draft<'a> {
    passage: &'a Passage,
    tokens: &'a [wording::Token<'a>],
    whole: Wording<'a>,
    sentences: Vec<Wording<'a>>,
    single: bool,
}

impl<'a> Draft<'a> {
    fn new(passage: &'a Passage, tokens: &'a [wording::Token<'a>]) -> Self {
        let mut whole = Wording::new(tokens);
        whole.row = passage.row;
        let mut split = wording::sentences(&passage.text, tokens).peekable();
        let single = split.peek().is_none_or(|s| s.len() == tokens.len());
        Self {
            passage,
            tokens,
            whole,
            sentences: if single { vec![] } else { unique(split) },
            single,
        }
    }

    fn compare(&self, other: &Passage) -> Option<Comparison> {
        let comparison = compare_content(self, other)?;
        Some(apply_context(self.passage, other, comparison))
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
    // Context labels qualify a difference; similar wording stays an overlap.
    let conflict = comparison.relation == "possible_conflict";
    if different && conflict {
        comparison.relation = "different_context";
        comparison.action =
            "Check whether the labeled contexts overlap; both passages may apply.".into();
    } else if missing && conflict {
        comparison.relation = "uncertain";
        comparison.action =
            "Clarify the missing context before treating these as the same claim.".into();
    } else if conflict && (draft.scope.is_none() || draft.effective.is_none()) {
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

// The first cell of a table row is its key. Rows about different keys share
// layout and vocabulary but never make competing claims.
fn row_key(p: &Passage) -> Option<String> {
    p.row.then(|| {
        let key = p.text.split(" | ").next().unwrap_or_default();
        key.split_whitespace()
            .flat_map(str::chars)
            .flat_map(char::to_lowercase)
            .collect()
    })
}

fn compare_content(prepared: &Draft<'_>, other: &Passage) -> Option<Comparison> {
    let draft = prepared.passage;
    let same_heading = draft.heading == other.heading;
    // A copied paragraph is a duplicate wherever it sits; a short shared
    // phrase under another heading is just overlap.
    let copied = draft.text == other.text && draft.text.chars().count() >= 80;
    if draft.text == other.text && (same_heading && draft.kind == other.kind || copied) {
        let (cue, explanation) = if same_heading {
            ("heading + body", "The heading and body match exactly.")
        } else {
            ("body", "The text matches exactly under different headings.")
        };
        return Some(Comparison {
            relation: "duplicate",
            triggers: vec![Trigger::pair("exact", cue, cue)],
            explanation: explanation.into(),
            action: "Reference the existing wording if it applies to the same scope and period."
                .into(),
            similarity: 1.0,
        });
    }
    if let (Some(x), Some(y)) = (row_key(draft), row_key(other))
        && x != y
    {
        return None;
    }
    let right = tokenize(&other.text);
    let mut b = Wording::new(&right);
    b.row = other.row;
    let left = prepared.tokens;
    let mut a = &prepared.whole;
    let opening;
    if let Some(found) = a.opposing_opening(left, &draft.text, &b) {
        opening = found;
        a = &opening;
    } else if let Some(found) = b.opposing_opening(&right, &other.text, a) {
        b = found;
    }
    let mut ys = wording::sentences(&other.text, &right).peekable();
    let single = prepared.single && ys.peek().is_none_or(|s| s.len() == right.len());
    // Similarity describes the passages, whichever sentences matched.
    let union = a.terms.union(&b.terms).count();
    let similarity = if union == 0 {
        0.0
    } else {
        let shared = a.terms.intersection(&b.terms).count();
        (shared as f64 / union as f64 * 100.0).round() / 100.0
    };
    let found = compare_matches(prepared, other, a, &b, single, ys);
    found.map(|mut c| {
        c.similarity = similarity;
        c
    })
}

fn compare_matches<'a>(
    prepared: &Draft<'_>,
    other: &Passage,
    a: &Wording<'_>,
    b: &Wording<'_>,
    single: bool,
    ys: impl Iterator<Item = &'a [wording::Token<'a>]>,
) -> Option<Comparison> {
    let draft = prepared.passage;
    let left = prepared.tokens;
    // An "or", an "unless" or a value only changes a claim within its own sentence.
    let paragraph = compare_wording(draft, other, a, b, false, single);
    if single
        || paragraph
            .as_ref()
            .is_some_and(|c| c.relation == "possible_conflict")
    {
        return paragraph;
    }
    let right = unique(ys);
    let single_left;
    let left: &[Wording<'_>] = if prepared.single {
        single_left = [Wording::new(left)];
        &single_left
    } else {
        &prepared.sentences
    };
    let mut conflict: Option<Comparison> = None;
    let mut sentence: Option<Comparison> = None;
    // Two very long lists keep their passage-level comparison only.
    if left.len() * right.len() > 20_000 {
        return paragraph;
    }
    for x in left {
        for y in &right {
            if let Some(mut c) = compare_wording(draft, other, x, y, true, true) {
                c.explanation.insert_str(0, "Matching sentences: ");
                let slot = if c.relation == "possible_conflict" {
                    &mut conflict
                } else {
                    &mut sentence
                };
                if slot.as_ref().is_none_or(|k| c.similarity > k.similarity) {
                    *slot = Some(c);
                }
            }
        }
    }
    conflict.or(paragraph).or(sentence)
}

// Repeated sentences give the same comparisons; compare each once.
fn unique<'a>(sentences: impl Iterator<Item = &'a [wording::Token<'a>]>) -> Vec<Wording<'a>> {
    wording::distinct(sentences)
        .map(Wording::new)
        .filter(|w| !w.terms.is_empty())
        .collect()
}

fn compare_wording(
    draft: &Passage,
    other: &Passage,
    a: &Wording<'_>,
    b: &Wording<'_>,
    sentence: bool,
    // Both sides are single sentences: a clause or a value can be compared.
    local: bool,
) -> Option<Comparison> {
    let same_heading = !sentence && draft.heading == other.heading;
    let shared = a.terms.intersection(&b.terms).count();
    // Passages of one document share its subject and property; that alone
    // says nothing about two of its paragraphs.
    let keyed = !sentence
        && draft.path != other.path
        && shared > 0
        && draft.subject.is_some()
        && draft.subject == other.subject
        && draft.property.is_some()
        && draft.property == other.property;
    let longer = a.terms.len().max(b.terms.len());
    let union = a.terms.union(&b.terms).count();
    let aligned = a.shape == b.shape;
    // Sentences with little in common can't match; skip the costly checks.
    if sentence && shared * 5 < union {
        return None;
    }
    // A changed clause already requires the rest of the claim to line up,
    // and a paired value the words around it.
    let clause = local
        .then(|| a.changed_clause(b, if sentence { 2 } else { 1 }))
        .flatten();
    // Different identifiers or ISO dates usually mean different cases.
    let titles = [
        wording::heading_numbers(&draft.heading),
        wording::heading_numbers(&other.heading),
    ];
    // Different identifiers, ISO dates or years usually mean different cases,
    // and so do two examples.
    let example = |p: &Passage| p.kind.eq_ignore_ascii_case("example");
    let cases = a.numbers != b.numbers
        || !a.years.is_empty() && !b.years.is_empty() && a.years != b.years
        || example(draft) && example(other);
    let pairs = if local && !cases {
        a.paired(b, [&titles[0], &titles[1]])
    } else {
        vec![]
    };
    // A value difference needs sentences about the same thing, or passages
    // that declare the same subject and property.
    let anchored = (keyed || shared * 5 >= union) && pairs.iter().any(|(x, y)| x.differs(y));
    let quantities = (!pairs.is_empty()).then_some(pairs);
    // A short shared sentence such as "See the policy." is not overlap.
    if sentence && clause.is_none() && !anchored && (shared < 3 || shared * 2 < longer) {
        return None;
    }
    let extension =
        clause.is_some() && (a.shape.starts_with(&b.shape) || b.shape.starts_with(&a.shape));
    let heading_anchor = same_heading && !Wording::new(&tokenize(&draft.heading)).terms.is_empty();
    let similar = shared * 2 >= longer && (shared >= 2 || heading_anchor && shared > 0);
    let short_claim = (same_heading && shared > 0 && (aligned || extension))
        || (heading_anchor && quantities.is_some() && (a.terms == b.terms || extension));
    if !keyed && !similar && !short_claim && clause.is_none() && !anchored {
        return None;
    }

    let draft_obs = draft.kind.eq_ignore_ascii_case("observation");
    let other_obs = other.kind.eq_ignore_ascii_case("observation");
    let rule =
        |p: &Passage| p.kind.eq_ignore_ascii_case("rule") || p.kind.eq_ignore_ascii_case("policy");
    let mut evidence = Vec::new();
    let mut triggers = Vec::new();
    let (relation, action) = if draft_obs && rule(other) || other_obs && rule(draft) {
        evidence
            .push("An observation describes a case; a rule or policy prescribes behavior.".into());
        // Show the values side by side; say whether an observed value meets
        // a stated bound when the units allow it.
        for (x, y) in quantities.iter().flatten().filter(|(x, y)| x.differs(y)) {
            let (value, policy) = if draft_obs { (*x, *y) } else { (*y, *x) };
            let kind = if value.bound == Bound::Value
                && policy.bound != Bound::Value
                && value.measure == policy.measure
                && a.negations + b.negations == 0
            {
                let position = if policy.includes(value.amount) {
                    "within"
                } else {
                    "outside"
                };
                evidence.push(format!(
                    "If the measure is the same, the observed {} is {position} the stated bound ({}).",
                    value.label,
                    policy.description()
                ));
                position
            } else {
                evidence.push(threshold_change(x, y));
                x.measure.kind()
            };
            triggers.push(Trigger::quantities(kind, x, y));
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
        if let Some(pairs) = &quantities {
            // Pairs already share the words around each value.
            let changed: Vec<_> = pairs.iter().filter(|(x, y)| x.differs(y)).collect();
            if !changed.is_empty() && (anchored || aligned) {
                for (x, y) in changed {
                    let kind = if x.same_value(y) {
                        "boundary"
                    } else {
                        x.measure.kind()
                    };
                    triggers.push(Trigger::quantities(kind, x, y));
                    evidence.push(threshold_change(x, y));
                }
                difference = true;
            } else if let [(x, y)] = pairs.as_slice()
                && x.same_value(y)
                && x.measure.kind() == "duration"
            {
                triggers.push(Trigger::quantities("equal_duration", x, y));
                evidence.push(match x.seconds() {
                    Some(seconds) => format!("Both durations normalize to {seconds} seconds."),
                    None => format!("Both durations normalize to {} months.", x.amount),
                });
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
                evidence.push(if keyed {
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
    if draft.kind != other.kind {
        evidence.push(format!(
            "The documents have different types: {:?} vs {:?}.",
            draft.kind, other.kind
        ));
    }

    Some(Comparison {
        relation,
        triggers,
        explanation: evidence.join(" "),
        action: action.into(),
        similarity: if union == 0 {
            0.0
        } else {
            (shared as f64 / union as f64 * 100.0).round() / 100.0
        },
    })
}

fn threshold_change(draft: &Quantity, other: &Quantity) -> String {
    if draft.same_value(other)
        && draft.bound != Bound::Value
        && other.bound != Bound::Value
        && draft.includes(draft.amount) != other.includes(draft.amount)
    {
        let side = if draft.includes(draft.amount) {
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
    } else if draft.same_value(other) {
        format!(
            "The threshold wording differs: {} vs {}.",
            draft.description(),
            other.description()
        )
    } else if draft.measure != other.measure {
        format!(
            "Values differ and use different units: draft {} vs existing {}.",
            draft.description(),
            other.description()
        )
    } else {
        format!(
            "Values differ: draft {} vs existing {}.",
            draft.description(),
            other.description()
        )
    }
}

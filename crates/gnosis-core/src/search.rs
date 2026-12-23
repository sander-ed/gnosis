//! Deterministic, in-memory candidate retrieval. A score orders evidence; it
//! does not say whether two passages agree. All cutoffs are reported.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::passage::Passage;

#[cfg(test)]
mod tests;

const MAX_TERMS: usize = 24;
const POSTINGS_PER_LANE: usize = 64;
const EXTRA_LOCATIONS: usize = 4;
/// Per-passage group budget shared by workspace reports and offline evaluation.
pub const CANDIDATE_LIMIT: usize = 32;

#[derive(Debug)]
pub struct Search<'a> {
    pub hits: Vec<Hit<'a>>,
    /// Some candidates were not examined: postings were sampled, or more
    /// groups matched than the limit. Using only the rarest query terms and
    /// listing a few extra locations are by design and don't count.
    pub truncated: bool,
    pub postings_visited: usize,
}

#[derive(Debug)]
pub struct Hit<'a> {
    pub passage: &'a Passage,
    /// The hit's group of identical passages, so that a pair found from both
    /// sides can be reported once.
    pub group: GroupId,
    pub score: f64,
    pub reasons: Vec<&'static str>,
    /// Eligible locations, including `passage` but excluding the draft itself.
    pub copies: usize,
    pub locations: Vec<&'a Passage>,
}

/// Identifies a group within one index while it is not modified.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupId(usize);

impl GroupId {
    fn of(group: &Group) -> Self {
        Self(std::ptr::from_ref(group) as usize)
    }
}

// Addresses differ between runs; keep them out of debug output and tests.
impl std::fmt::Debug for GroupId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GroupId")
    }
}

type Pair = (String, String);
/// Selects passages by location, for example by pack.
pub type Filter<'f> = dyn Fn(&Passage) -> bool + Sync + 'f;
type Span = (usize, usize);
type Postings = BTreeSet<Posting>;

// Body first for a range lookup across contexts. Matching wording in a
// different scope, time, heading or type must remain separately comparable.
#[derive(Clone, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
struct Key {
    body: String,
    heading: String,
    kind: String,
    subject: Option<String>,
    property: Option<String>,
    scope: Option<String>,
    effective: Option<String>,
}

impl Key {
    fn new(p: &Passage) -> Self {
        Self {
            body: normalized(&p.text),
            heading: normalized(&p.heading),
            kind: normalized(&p.kind),
            subject: p.subject.as_deref().map(normalized),
            property: p.property.as_deref().map(normalized),
            scope: p.scope.as_deref().map(normalized),
            effective: p.effective.as_deref().map(normalized),
        }
    }
}

/// The binary cache is disposable; version it together with the tokenizer and
/// passage extractor. No corpus-wide rankings are stored.
#[derive(Default, Serialize, Deserialize)]
pub struct Index {
    files: BTreeMap<String, Vec<(Span, bool, Key)>>,
    groups: BTreeMap<Key, Group>,
    words: BTreeMap<String, Postings>,
    pairs: BTreeMap<Pair, Postings>,
    scopes: BTreeMap<String, Postings>,
    total_len: usize,
}

// The first location is the representative, independent of insertion order.
#[derive(Clone, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
struct Location {
    deprecated: bool,
    path: String,
    slot: usize,
}

#[derive(Serialize, Deserialize)]
struct Group {
    members: BTreeMap<Location, Box<Passage>>,
    fields: Fields,
}

#[derive(Default, Serialize, Deserialize)]
struct Fields {
    terms: BTreeMap<String, usize>,
    len: usize,
    pair: Option<Pair>,
    negated: bool,
    amounts: String,
}

// Ordering lets a query seek directly to numeric and negative evidence, even
// when millions of near-copies share the same words and subject.
#[derive(Clone, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
struct Posting {
    negated: bool,
    amounts: String,
    location: Location,
}

fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .nfc()
        .flat_map(char::to_lowercase)
        .collect()
}

impl Fields {
    fn new(key: &Key) -> Self {
        let mut fields = Self::default();
        if let (Some(subject), Some(property)) = (&key.subject, &key.property)
            && !subject.is_empty()
            && !property.is_empty()
        {
            fields.pair = Some((subject.clone(), property.clone()));
        }
        for (text, weight) in [(&key.body, 1), (&key.heading, 2)] {
            let words = text.split(|c: char| !c.is_alphanumeric() && !matches!(c, '\'' | '’'));
            let operators = text.split(|c: char| !"<>=!≤≥≠%".contains(c));
            for word in words.chain(operators).filter(|w| !w.is_empty()) {
                *fields.terms.entry(word.to_owned()).or_default() += weight;
                fields.len += 1;
                if weight == 1 {
                    fields.negated |= matches!(
                        word,
                        "not"
                            | "dont"
                            | "never"
                            | "no"
                            | "without"
                            | "cannot"
                            | "excludes"
                            | "ikke"
                            | "ingen"
                            | "aldri"
                            | "uten"
                            | "unntatt"
                    ) || word.ends_with("n't")
                        || word.ends_with("n’t");
                    if word.starts_with(char::is_numeric) {
                        fields.amounts.push_str(word);
                        fields.amounts.push(' ');
                    }
                }
            }
        }
        fields
    }
}

fn update<K: Clone + Ord>(map: &mut BTreeMap<K, Postings>, key: &K, row: &Posting, add: bool) {
    if add {
        map.entry(key.clone()).or_default().insert(row.clone());
    } else if let Some(rows) = map.get_mut(key) {
        rows.remove(row);
        if rows.is_empty() {
            map.remove(key);
        }
    }
}

impl Index {
    /// Replace all spans for a workspace-relative path. An empty list deletes it.
    pub fn replace(&mut self, path: &str, mut passages: Vec<Passage>) {
        if let Some(old) = self.files.remove(path) {
            for (slot, (_, deprecated, key)) in old.into_iter().enumerate().rev() {
                let loc = Location {
                    deprecated,
                    path: path.into(),
                    slot,
                };
                self.change(&key, loc, None);
            }
        }
        passages.sort_by_key(|p| (p.bytes.start, p.bytes.end));
        passages.dedup_by_key(|p| (p.bytes.start, p.bytes.end));
        let mut spans = Vec::with_capacity(passages.len());
        for (slot, mut passage) in passages.into_iter().enumerate() {
            let span = (passage.bytes.start, passage.bytes.end);
            path.clone_into(&mut passage.path);
            let key = Key::new(&passage);
            let deprecated = passage.deprecated;
            let loc = Location {
                deprecated,
                path: path.into(),
                slot,
            };
            self.change(&key, loc, Some(passage));
            spans.push((span, deprecated, key));
        }
        if !spans.is_empty() {
            self.files.insert(path.into(), spans);
        }
    }

    fn change(&mut self, key: &Key, location: Location, passage: Option<Passage>) {
        let group = self.groups.entry(key.clone()).or_insert_with(|| Group {
            members: BTreeMap::new(),
            fields: Fields::new(key),
        });
        let old = group.members.keys().next().cloned();
        if let Some(passage) = passage {
            group.members.insert(location, Box::new(passage));
        } else {
            group.members.remove(&location);
        }
        let new = group.members.keys().next();
        if old.as_ref() == new {
            return;
        }

        // Only the representative appears in the inverted lists.
        for (location, add) in [(old.as_ref(), false), (new, true)] {
            let Some(location) = location else { continue };
            if add {
                self.total_len += group.fields.len;
            } else {
                self.total_len -= group.fields.len;
            }
            let row = Posting {
                location: location.clone(),
                negated: group.fields.negated,
                // A long table must not copy every number into every posting.
                amounts: group.fields.amounts.chars().take(32).collect(),
            };
            for word in group.fields.terms.keys() {
                update(&mut self.words, word, &row, add);
            }
            if let Some(pair) = &group.fields.pair {
                update(&mut self.pairs, pair, &row, add);
            }
            if let Some(scope) = &key.scope {
                update(&mut self.scopes, scope, &row, add);
            }
        }
        if new.is_none() {
            self.groups.remove(key);
        }
    }

    /// One current-preferred representative per body and context, for streaming audits.
    pub fn passages(&self) -> impl Iterator<Item = &Passage> {
        self.groups
            .values()
            .filter_map(|g| g.members.values().next().map(Box::as_ref))
    }

    /// Stream the same queries as `passages()` followed by `query()`, reusing
    /// the normalized text and term frequencies already in the index.
    pub fn audit(&self, limit: usize) -> impl Iterator<Item = (&Passage, Search<'_>)> {
        self.audit_in(limit, &|_| true, None, (0, 1))
            .map(|(_, _, draft, result)| (draft, result))
    }

    /// Distinct body and context groups, the number of audit queries at most.
    pub fn len(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Like `audit`, but query only groups with a member accepted by `checked`
    /// (that member is the query) and only return passages accepted by `allow`.
    /// `shard = (i, n)` takes every nth group from the ith, so that threads can
    /// share an audit; each result carries its group's position for merging
    /// and its group identity, as in `Hit::group`.
    pub fn audit_in<'s>(
        &'s self,
        limit: usize,
        checked: &'s Filter<'s>,
        allow: Option<&'s Filter<'s>>,
        (part, parts): (usize, usize),
    ) -> impl Iterator<Item = (usize, GroupId, &'s Passage, Search<'s>)> {
        let groups = self
            .groups
            .iter()
            .enumerate()
            .skip(part)
            .step_by(parts.max(1));
        groups.filter_map(move |(position, (key, group))| {
            let draft = group
                .members
                .values()
                .map(Box::as_ref)
                .find(|p| checked(p))?;
            let result = self.rank(draft, key, &group.fields, Budget::new(limit), allow);
            Some((position, GroupId::of(group), draft, result))
        })
    }

    /// Search at most `limit` distinct groups. Same text at a different
    /// location is evidence, even within the same document.
    pub fn query(&self, draft: &Passage, limit: usize) -> Search<'_> {
        self.query_in(draft, limit, None)
    }

    /// Like `query`, returning only passages accepted by `allow`.
    pub fn query_in(
        &self,
        draft: &Passage,
        limit: usize,
        allow: Option<&Filter<'_>>,
    ) -> Search<'_> {
        let draft_key = Key::new(draft);
        let query = Fields::new(&draft_key);
        self.rank(draft, &draft_key, &query, Budget::new(limit), allow)
    }

    #[cfg(test)]
    fn retrieve(
        &self,
        draft: &Passage,
        limit: usize,
        max_terms: usize,
        per_lane: usize,
    ) -> Search<'_> {
        let draft_key = Key::new(draft);
        let query = Fields::new(&draft_key);
        let budget = Budget {
            limit,
            max_terms,
            per_lane,
        };
        self.rank(draft, &draft_key, &query, budget, None)
    }

    fn rank(
        &self,
        draft: &Passage,
        draft_key: &Key,
        query: &Fields,
        Budget {
            limit,
            max_terms,
            per_lane,
        }: Budget,
        allow: Option<&Filter<'_>>,
    ) -> Search<'_> {
        let mut terms: Vec<_> = query
            .terms
            .iter()
            .filter_map(|(word, weight)| {
                let rows = self.words.get(word)?;
                Some((word, *weight, rows))
            })
            .collect();
        terms.sort_unstable_by_key(|(word, _, rows)| (rows.len(), *word));
        terms.truncate(max_terms);
        let mut truncated = false;

        let mut keys = BTreeSet::new();
        if let Some((key, _)) = self.groups.get_key_value(draft_key) {
            keys.insert(key);
        }
        let start = Key {
            body: draft_key.body.clone(),
            ..Default::default()
        };
        for (key, _) in self.groups.range(start..) {
            if key.body != draft_key.body {
                break;
            }
            if keys.len() >= per_lane && key != draft_key {
                truncated = true;
                break;
            }
            keys.insert(key);
        }
        let pair = query.pair.as_ref().and_then(|pair| self.pairs.get(pair));
        let scope = draft_key.scope.as_ref().and_then(|s| self.scopes.get(s));
        let mut postings_visited = 0;
        for rows in pair
            .into_iter()
            .chain(scope)
            .chain(terms.iter().map(|(_, _, rows)| *rows))
        {
            let mut visited = 0;
            sample(rows, per_lane, |row| {
                visited += 1;
                let loc = &row.location;
                keys.insert(&self.files[&loc.path][loc.slot].2);
            });
            postings_visited += visited;
            truncated |= visited < rows.len();
        }

        let n = self.groups.len() as f64;
        let avg_len = self.total_len.max(1) as f64 / n.max(1.0);
        let weights: Vec<_> = terms
            .iter()
            .map(|(term, weight, rows)| {
                let idf = ((n + 1.0) / (rows.len() as f64 + 0.5)).ln();
                (*term, idf * (*weight).min(2) as f64)
            })
            .collect();
        let eligible = |p: &&Passage| {
            (p.path != draft.path || p.bytes != draft.bytes) && allow.is_none_or(|allow| allow(p))
        };
        let excluded = self.files.get(&draft.path).and_then(|spans| {
            let range = (draft.bytes.start, draft.bytes.end);
            let slot = spans.binary_search_by_key(&range, |s| s.0).ok()?;
            Some(&spans[slot].2)
        });
        let mut candidates = Vec::new();
        for key in keys {
            let group = &self.groups[key];
            let Some(passage) = group.members.values().map(Box::as_ref).find(eligible) else {
                continue;
            };
            let fields = &group.fields;
            // BM25 with k1 = 1.2, b = .75; headings count twice.
            let norm = 1.2 * (0.25 + 0.75 * fields.len as f64 / avg_len);
            let score: f64 = weights
                .iter()
                .filter_map(|(term, weight)| {
                    let tf = *fields.terms.get(*term)? as f64;
                    Some(weight * 2.2 * tf / (tf + norm))
                })
                .sum();
            let exact = key.body == draft_key.body;
            let typed = query.pair.is_some() && fields.pair == query.pair;
            if !exact && !typed && score == 0.0 {
                continue;
            }
            candidates.push(Candidate {
                group,
                passage,
                score,
                same_group: key == draft_key,
                same_scope: draft_key.scope.is_some() && key.scope == draft_key.scope,
                exact,
                typed,
                copies: match allow {
                    None => group.members.len() - usize::from(Some(key) == excluded),
                    Some(_) => group
                        .members
                        .values()
                        .map(Box::as_ref)
                        .filter(eligible)
                        .count(),
                },
                // An unrelated extra identifier should not consume the
                // changed-value slot when the draft quantity is still present.
                changed: !fields.amounts.is_empty()
                    && query
                        .amounts
                        .split_whitespace()
                        .any(|n| !fields.terms.contains_key(n)),
                negation: query.negated != fields.negated,
            });
        }
        truncated |= candidates.len() > limit;
        let hits = shortlist(candidates, limit)
            .into_iter()
            .map(|c| {
                let mut reasons = Vec::new();
                if c.exact {
                    reasons.push("exact");
                }
                if c.score > 0.0 {
                    reasons.push("bm25");
                }
                if c.typed {
                    reasons.push("subject-property");
                }
                if c.same_scope {
                    reasons.push("same-scope");
                }
                if c.changed {
                    reasons.push("changed-quantity");
                }
                if c.negation {
                    reasons.push("negation");
                }
                let locations = c
                    .group
                    .members
                    .values()
                    .map(Box::as_ref)
                    .filter(eligible)
                    .skip(1)
                    .take(EXTRA_LOCATIONS)
                    .collect();
                Hit {
                    passage: c.passage,
                    group: GroupId::of(c.group),
                    score: c.score,
                    reasons,
                    copies: c.copies,
                    locations,
                }
            })
            .collect();
        Search {
            hits,
            truncated,
            postings_visited,
        }
    }
}

/// How many groups to return, query terms to use and postings to visit.
#[derive(Clone, Copy)]
struct Budget {
    limit: usize,
    max_terms: usize,
    per_lane: usize,
}

impl Budget {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            max_terms: MAX_TERMS,
            per_lane: POSTINGS_PER_LANE,
        }
    }
}

// Each range contains only positive/negative passages with/without numbers.
// Taking both ends prevents a single repeated quantity from hiding a change.
fn sample<'a>(rows: &'a Postings, per_lane: usize, mut visit: impl FnMut(&'a Posting)) {
    if rows.len() <= per_lane {
        rows.iter().for_each(visit);
        return;
    }
    let numeric = Posting {
        amounts: "0".into(),
        ..Default::default()
    };
    let negative = Posting {
        negated: true,
        ..Default::default()
    };
    let both = Posting {
        negated: true,
        ..numeric.clone()
    };
    for mut lane in [
        rows.range(..&numeric),
        rows.range(&numeric..&negative),
        rows.range(&negative..&both),
        rows.range(&both..),
    ] {
        for _ in 0..per_lane / 2 {
            let Some(first) = lane.next() else { break };
            visit(first);
            let Some(last) = lane.next_back() else { break };
            visit(last);
        }
    }
}

struct Candidate<'a> {
    group: &'a Group,
    passage: &'a Passage,
    score: f64,
    copies: usize,
    same_group: bool,
    same_scope: bool,
    exact: bool,
    typed: bool,
    changed: bool,
    negation: bool,
}

fn rank(a: &Candidate<'_>, b: &Candidate<'_>) -> std::cmp::Ordering {
    b.same_group
        .cmp(&a.same_group)
        .then_with(|| b.same_scope.cmp(&a.same_scope))
        .then_with(|| b.exact.cmp(&a.exact))
        .then_with(|| b.score.total_cmp(&a.score))
        .then_with(|| a.passage.path.cmp(&b.passage.path))
        .then_with(|| a.passage.bytes.start.cmp(&b.passage.bytes.start))
        .then_with(|| a.passage.bytes.end.cmp(&b.passage.bytes.end))
}

fn shortlist(mut pool: Vec<Candidate<'_>>, limit: usize) -> Vec<Candidate<'_>> {
    let mut chosen = Vec::new();
    // Always retain the strongest match; reserve one place per other signal
    // only when it isn't already represented. Fill the rest by lexical score.
    let priorities: [fn(&Candidate<'_>) -> bool; 4] =
        [|_| true, |c| c.typed, |c| c.changed, |c| c.negation];
    for wanted in priorities {
        if chosen.len() == limit || chosen.iter().any(wanted) {
            continue;
        }
        if let Some((i, _)) = pool
            .iter()
            .enumerate()
            .filter(|(_, c)| wanted(c))
            .min_by(|(_, a), (_, b)| rank(a, b))
        {
            chosen.push(pool.swap_remove(i));
        }
    }
    let remaining = limit - chosen.len();
    if pool.len() > remaining {
        pool.select_nth_unstable_by(remaining, rank);
        pool.truncate(remaining);
    }
    chosen.extend(pool);
    chosen.sort_unstable_by(rank);
    chosen
}

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub(super) struct Token<'a> {
    word: Cow<'a, str>,
    bytes: Range<usize>,
}

// Capture offsets before NFC, case folding and operator normalization change byte lengths.
pub(super) fn tokenize(text: &str) -> Vec<Token<'_>> {
    let is_word = |c: char| c.is_alphanumeric() || ".,-/:+'’–−".contains(c) || is_combining_mark(c);
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if matches!(c, '<' | '>') {
            chars.next_if(|&(_, next)| next == '=');
        } else if is_word(c) {
            while chars.next_if(|&(_, next)| is_word(next)).is_some() {}
        } else if !matches!(c, '≤' | '≥') {
            continue;
        }
        let end = chars.peek().map_or(text.len(), |&(i, _)| i);
        let raw = text[start..end].trim_end_matches(['.', ',', ':', '\'', '’']);
        let word = raw.trim_start_matches([':', '\'', '’']);
        if word.is_empty() {
            continue;
        }
        let end = start + raw.len();
        let bytes = end - word.len()..end;
        let word = match word {
            ">=" => Cow::Borrowed("≥"),
            "<=" => Cow::Borrowed("≤"),
            _ if word.is_ascii() && !word.bytes().any(|b| b.is_ascii_uppercase()) => {
                Cow::Borrowed(word)
            }
            _ => Cow::Owned(
                word.nfc()
                    .flat_map(char::to_lowercase)
                    .map(|c| if c == '’' { '\'' } else { c })
                    .collect(),
            ),
        };
        tokens.push(Token { word, bytes });
    }
    tokens
}

pub(super) fn sentences<'a>(
    text: &'a str,
    tokens: &'a [Token<'a>],
) -> impl Iterator<Item = &'a [Token<'a>]> {
    tokens.chunk_by(move |a, b| {
        let gap = &text[a.bytes.end..b.bytes.start];
        !gap.contains(['!', '?'])
            && (!gap.contains('.')
                || matches!(
                    a.word.as_ref(),
                    "f.eks" | "bl.a" | "e.g" | "i.e" | "dr" | "mr" | "nr"
                ))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Bound {
    Value,
    Exact,
    Above,
    Below,
    Minimum,
    Maximum,
}

pub(super) struct Duration {
    pub bound: Bound,
    pub seconds: u64,
    pub label: String,
    pub bytes: Range<usize>,
}

impl Duration {
    pub fn compact(&self) -> String {
        let op = match self.bound {
            Bound::Value => "",
            Bound::Exact => "= ",
            Bound::Above => "> ",
            Bound::Below => "< ",
            Bound::Minimum => ">= ",
            Bound::Maximum => "<= ",
        };
        format!("{op}{}", self.label)
    }

    pub fn includes(&self, seconds: u64) -> bool {
        match self.bound {
            Bound::Value | Bound::Exact => seconds == self.seconds,
            Bound::Above => seconds > self.seconds,
            Bound::Below => seconds < self.seconds,
            Bound::Minimum => seconds >= self.seconds,
            Bound::Maximum => seconds <= self.seconds,
        }
    }

    pub fn description(&self) -> String {
        let operator = match self.bound {
            Bound::Value => "",
            Bound::Exact => "exactly ",
            Bound::Above => "more than ",
            Bound::Below => "less than ",
            Bound::Minimum => "at least ",
            Bound::Maximum => "at most ",
        };
        format!("{operator}{}", self.label)
    }
}

// Only bind a lone whole-number duration. Don't pair unrelated quantities,
// strip a sign, or mistake the tail of a date, fraction or range for a value.
fn duration(words: &[&str], tokens: &[Token<'_>]) -> Option<Duration> {
    let mut numbers = words
        .iter()
        .enumerate()
        .filter(|(_, w)| w.contains(|c: char| c.is_numeric()));
    let (i, &number) = numbers.next()?;
    if numbers.next().is_some() {
        return None;
    }
    let end = number
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(number.len());
    let count = number[..end].parse::<u64>().ok()?;
    let (unit, mut after) = match &number[end..] {
        "" => (*words.get(i + 1)?, i + 2),
        suffix => (suffix.strip_prefix('-').unwrap_or(suffix), i + 1),
    };
    let (factor, noun) = match unit {
        "second" | "seconds" | "sec" | "s" | "sekund" | "sekunder" | "sek" => (1, "second"),
        "minute" | "minutes" | "min" | "minutt" | "minutter" => (60, "minute"),
        "hour" | "hours" | "h" | "time" | "timer" => (3600, "hour"),
        "day" | "days" | "d" | "dag" | "dager" | "døgn" => (86400, "day"),
        _ => return None,
    };
    let seconds = count.checked_mul(factor)?;
    let (bound, prefix) = match &words[..i] {
        [.., "no" | "not", "more", "than"] | [.., "ikke", "mer", "enn"] => (Bound::Maximum, 3),
        [.., "no" | "not", "less", "than"] | [.., "ikke", "mindre", "enn"] => (Bound::Minimum, 3),
        [.., "at", "most"] | [.., "up", "to"] => (Bound::Maximum, 2),
        [.., "at", "least"] => (Bound::Minimum, 2),
        [.., "less", "than"] | [.., "mindre", "enn"] => (Bound::Below, 2),
        [.., "more", "than"] | [.., "mer" | "flere", "enn"] => (Bound::Above, 2),
        [.., "minimum" | "minst" | "≥"] => (Bound::Minimum, 1),
        [.., "maximum" | "maks" | "høyst" | "maksimalt" | "≤"] => (Bound::Maximum, 1),
        [.., "over" | ">"] => (Bound::Above, 1),
        [.., "under" | "<"] => (Bound::Below, 1),
        [.., "exactly" | "nøyaktig" | "akkurat"] => (Bound::Exact, 1),
        _ if words[after..].starts_with(&["or", "more"]) => {
            after += 2;
            (Bound::Minimum, 0)
        }
        _ if words[after..].starts_with(&["or", "less"]) => {
            after += 2;
            (Bound::Maximum, 0)
        }
        _ => (Bound::Value, 0),
    };
    Some(Duration {
        bound,
        seconds,
        label: format!("{count} {noun}{}", if count == 1 { "" } else { "s" }),
        bytes: tokens[i - prefix].bytes.start..tokens[after - 1].bytes.end,
    })
}

const IGNORE: &[&str] = &[
    "a", "an", "the", "is", "are", "be", "was", "were", "do", "does", "can", "must", "shall", "en",
    "et", "ei", "den", "det", "er", "var", "være", "kan", "skal", "må",
];
const GENERIC: &[&str] = &[
    "in",
    "on",
    "to",
    "for",
    "of",
    "by",
    "from",
    "if",
    "and",
    "or",
    "when",
    "than",
    "at",
    "with",
    "within",
    "as",
    "after",
    "before",
    "policy",
    "rule",
    "rules",
    "observed",
    "observation",
    "measured",
    "i",
    "på",
    "til",
    "av",
    "fra",
    "hvis",
    "og",
    "eller",
    "når",
    "med",
    "som",
    "etter",
    "før",
    "regel",
    "regler",
    "observert",
    "målt",
    "<duration>",
];

pub(super) struct Wording<'a> {
    pub terms: BTreeSet<&'a str>,
    pub shape: Vec<&'a str>,
    pub negations: usize,
    pub negation: Option<Range<usize>>,
    pub duration: Option<Duration>,
    starts: Vec<usize>,
    end: usize,
}

impl<'a> Wording<'a> {
    // Keep the action and the time anchor, but allow deadline phrases to move.
    pub fn reordered_duration(&self, other: &Self) -> bool {
        if self.negations + other.negations != 0 || self.changed_clause(other).is_some() {
            return false;
        }
        let signature = |w: &Self| {
            let mut words = w
                .shape
                .iter()
                .copied()
                .filter_map(|word| match word {
                    "har" | "innen" | "til" | "å" | "av" | "for" | "dagen" | "ble" => None,
                    "mottatt" | "mottok" => Some("mottak"),
                    // A definite noun may repeat the object in a relative clause.
                    _ if word
                        .strip_suffix('n')
                        .is_some_and(|stem| stem.ends_with('e') && w.terms.contains(stem)) =>
                    {
                        None
                    }
                    _ => Some(word),
                })
                .collect::<Vec<_>>();
            words.sort_unstable();
            words
        };
        signature(self) == signature(other)
            && self.shape.windows(2).any(|pair| {
                pair.iter().all(|w| self.terms.contains(w))
                    && other.shape.windows(2).any(|p| p == pair)
            })
    }

    pub fn new(tokens: &'a [Token<'_>]) -> Self {
        let words: Vec<_> = tokens
            .iter()
            .map(|token| match token.word.as_ref() {
                "includes" => "include",
                "excludes" => "exclude",
                word => word,
            })
            .collect();
        let duration = duration(&words, tokens);
        let mut negations = 0;
        let mut negation = None;
        let mut shape = Vec::new();
        let mut starts = Vec::new();
        for (word, token) in words.into_iter().zip(tokens) {
            let start = token.bytes.start;
            if let Some(d) = &duration
                && d.bytes.contains(&start)
            {
                if d.bytes.start == start {
                    shape.push("<duration>");
                    starts.push(start);
                }
            } else if matches!(
                word,
                "no" | "not"
                    | "dont"
                    | "never"
                    | "cannot"
                    | "without"
                    | "ikke"
                    | "aldri"
                    | "ingen"
                    | "uten"
            ) || word.ends_with("n't")
            {
                negations += 1;
                negation = Some(token.bytes.clone());
            } else if !IGNORE.contains(&word) {
                shape.push(word);
                starts.push(start);
            }
        }
        let terms = shape
            .iter()
            .copied()
            .filter(|w| {
                !GENERIC.contains(w)
                    && w.chars().any(char::is_alphabetic)
                    && !w.chars().any(char::is_numeric)
            })
            .collect();
        Self {
            terms,
            shape,
            starts,
            end: tokens.last().map_or(0, |t| t.bytes.end),
            negations,
            negation,
            duration,
        }
    }

    // A later sentence may contain an unrelated negation. Only narrow to a
    // complete opening clause when the other passage matches it in full.
    pub fn opposing_opening(
        &self,
        tokens: &'a [Token<'_>],
        text: &str,
        short: &Wording<'_>,
    ) -> Option<Self> {
        if short.terms.len() < 4
            || self.shape.len() <= short.shape.len()
            || !self.shape.starts_with(&short.shape)
        {
            return None;
        }
        let end = tokens
            .iter()
            .position(|t| text[t.bytes.end..].starts_with([',', '.', ';', '!', '?']))?;
        let opening = Self::new(&tokens[..=end]);
        (opening.shape == short.shape && opening.negations + short.negations == 1)
            .then_some(opening)
    }

    fn clause(&self, exception: bool) -> Option<&[&str]> {
        let index = self
            .shape
            .iter()
            .enumerate()
            .find(|&(i, word)| {
                if exception {
                    matches!(
                        *word,
                        "except" | "unless" | "excluding" | "unntatt" | "unntak" | "bortsett"
                    ) || self.shape[i..].starts_with(&["med", "mindre"])
                } else {
                    matches!(*word, "or" | "alternatively" | "eller" | "alternativt")
                }
            })?
            .0;
        Some(&self.shape[index..])
    }

    pub fn clause_span(&self, exception: bool, text: &str) -> Option<Range<usize>> {
        let clause = self.clause(exception)?;
        let punctuation = text[self.end..]
            .find(char::is_whitespace)
            .unwrap_or(text.len() - self.end);
        Some(self.starts[self.shape.len() - clause.len()]..self.end + punctuation)
    }

    pub fn changed_clause(&self, other: &Self) -> Option<&'static str> {
        let changed = |exception| match (self.clause(exception), other.clause(exception)) {
            (Some(a), Some(b)) => a != b && self.terms != other.terms,
            (a, b) => a.is_some() != b.is_some(),
        };
        if changed(true) {
            Some("exception")
        } else if changed(false) {
            Some("alternative trigger")
        } else {
            None
        }
    }
}

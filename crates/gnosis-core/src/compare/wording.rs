use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub(super) struct Token<'a> {
    word: Cow<'a, str>,
    bytes: Range<usize>,
    /// Punctuation, a table cell or a list item ends after this token.
    pause: bool,
    /// A table cell or a list item ends after this token.
    cell: bool,
    /// Only a space or two separate this token from the next, as in "10 000".
    spaced: bool,
}

// Capture offsets before NFC, case folding and operator normalization change byte lengths.
pub(super) fn tokenize(text: &str) -> Vec<Token<'_>> {
    let is_word =
        |c: char| c.is_alphanumeric() || ".,-/:+'’–−_%€$£".contains(c) || is_combining_mark(c);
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
            _ if word.is_ascii() => Cow::Owned(word.to_ascii_lowercase()),
            _ => Cow::Owned(
                word.nfc()
                    .flat_map(char::to_lowercase)
                    .map(|c| if c == '’' { '\'' } else { c })
                    .collect(),
            ),
        };
        tokens.push(Token {
            word,
            bytes,
            pause: false,
            cell: false,
            spaced: false,
        });
    }
    for i in 0..tokens.len() {
        let end = tokens.get(i + 1).map_or(text.len(), |t| t.bytes.start);
        let gap = &text[tokens[i].bytes.end..end];
        tokens[i].pause = gap.contains([',', ';', ':', '(', ')', '|', '.', '!', '?']);
        tokens[i].cell = gap.contains('|');
        tokens[i].spaced =
            !gap.is_empty() && gap.len() <= 3 && gap.chars().all(char::is_whitespace);
    }
    tokens
}

/// Distinct sentences, compared by their words.
pub(super) fn distinct<'a>(
    sentences: impl Iterator<Item = &'a [Token<'a>]>,
) -> impl Iterator<Item = &'a [Token<'a>]> {
    let mut seen = HashSet::new();
    sentences.filter(move |s| seen.insert(s.iter().map(|t| t.word.as_ref()).collect::<Vec<_>>()))
}

/// Whole numbers written in a heading.
pub(super) fn heading_numbers(heading: &str) -> BTreeSet<u64> {
    heading
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect()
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

/// What a number measures. Only quantities with the same measure compare;
/// calendar months and years don't convert to seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Measure {
    Seconds,
    Months,
    /// An amount of money in a currency, by code.
    Money(&'static str),
    Percent,
    /// A day of the year, as month * 100 + day.
    Date,
    /// A counted unit such as "working days" or "skoledager".
    Count(String),
}

impl Measure {
    /// Lengths of time compare with each other, whatever the unit,
    /// including counted days such as "working days" or "skoledager".
    pub fn comparable(&self, other: &Self) -> bool {
        let time = |m: &Self| match m {
            Self::Seconds | Self::Months => true,
            Self::Count(unit) => ["day", "dag", "uke", "week", "time", "hour"]
                .iter()
                .any(|end| unit.ends_with(end)),
            _ => false,
        };
        self == other || time(self) && time(other)
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Seconds | Self::Months => "duration",
            Self::Date => "date",
            _ => "quantity",
        }
    }
}

pub(super) struct Quantity {
    pub bound: Bound,
    pub measure: Measure,
    /// Seconds, months, cents, percent, month * 100 + day, or a count.
    pub amount: u64,
    pub label: String,
    /// The number as written.
    pub count: u64,
    pub bytes: Range<usize>,
    /// Part of a name such as "12-month regime", "30-dagersregelen" or
    /// "12 måneders karens": the number says which one, not how much.
    pub named: bool,
    /// Index of the word after the quantity.
    end: usize,
}

impl Quantity {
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

    pub fn seconds(&self) -> Option<u64> {
        (self.measure == Measure::Seconds).then_some(self.amount)
    }

    pub fn months(&self) -> Option<u64> {
        (self.measure == Measure::Months).then_some(self.amount)
    }

    /// Comparable units within a factor of 30: "24 hours" and "1 hour" may
    /// disagree, "18 years" and "3 school days" measure different things.
    pub fn plausible(&self, other: &Self) -> bool {
        if !self.measure.comparable(&other.measure) {
            return false;
        }
        let days = |q: &Self| match &q.measure {
            Measure::Seconds => Some(q.amount as f64 / 86_400.0),
            Measure::Months => Some(q.amount as f64 * 30.0),
            Measure::Count(_) => Some(q.count as f64),
            _ => None,
        };
        match (days(self), days(other)) {
            (Some(x), Some(y)) if x > 0.0 && y > 0.0 => x.max(y) / x.min(y) <= 30.0,
            _ => true,
        }
    }

    /// The same value in the same measure, regardless of the bound.
    pub fn same_value(&self, other: &Self) -> bool {
        self.measure == other.measure && self.amount == other.amount
    }

    /// The values or bounds give a different answer somewhere. A bare value
    /// against a bound on the same value ("90 days" vs "at least 90 days")
    /// is unclear rather than different.
    pub fn differs(&self, other: &Self) -> bool {
        // "3 school days" and "3 days" differ in wording, not in number.
        let counted =
            matches!(self.measure, Measure::Count(_)) != matches!(other.measure, Measure::Count(_));
        if counted && self.count == other.count {
            return false;
        }
        if !self.same_value(other) {
            return true;
        }
        self.bound != Bound::Value
            && other.bound != Bound::Value
            && (self.includes(self.amount) != other.includes(self.amount)
                || self.includes(self.amount.saturating_add(1))
                    != other.includes(self.amount.saturating_add(1))
                || self.includes(self.amount.saturating_sub(1))
                    != other.includes(self.amount.saturating_sub(1)))
    }

    /// Whether a value in the same measure satisfies this bound.
    pub fn includes(&self, amount: u64) -> bool {
        match self.bound {
            Bound::Value | Bound::Exact => amount == self.amount,
            Bound::Above => amount > self.amount,
            Bound::Below => amount < self.amount,
            Bound::Minimum => amount >= self.amount,
            Bound::Maximum => amount <= self.amount,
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

fn unit(word: &str) -> Option<(Measure, u64, &'static str)> {
    use Measure::{Money, Months, Percent, Seconds};
    Some(match word {
        "second" | "seconds" | "sec" | "secs" | "s" | "sekund" | "sekunder" | "sek" => {
            (Seconds, 1, "second")
        }
        "minute" | "minutes" | "min" | "mins" | "minutt" | "minutter" => (Seconds, 60, "minute"),
        "hour" | "hours" | "h" | "hr" | "hrs" | "time" | "timer" => (Seconds, 3600, "hour"),
        "day" | "days" | "d" | "dag" | "dager" | "døgn" => (Seconds, 86_400, "day"),
        "week" | "weeks" | "wk" | "wks" | "uke" | "uker" => (Seconds, 604_800, "week"),
        "month" | "months" | "mnd" | "mnds" | "md" | "mth" | "mths" | "måned" | "måneder" => {
            (Months, 1, "month")
        }
        "year" | "years" | "yr" | "yrs" | "år" => (Months, 12, "year"),
        "%" | "percent" | "prosent" | "pct" => (Percent, 1, "%"),
        _ => {
            let code = currency(word)?;
            (Money(code), 1, code)
        }
    })
}

fn currency(word: &str) -> Option<&'static str> {
    Some(match word {
        "kr" | "nok" | "kroner" | "kr." | ",-" => "NOK",
        "eur" | "euro" | "euros" | "€" => "EUR",
        "usd" | "dollar" | "dollars" | "$" => "USD",
        "gbp" | "£" | "pound" | "pounds" => "GBP",
        "dkk" => "DKK",
        "chf" => "CHF",
        _ => return None,
    })
}

const MONTHS: [[&str; 2]; 12] = [
    ["january", "januar"],
    ["february", "februar"],
    ["march", "mars"],
    ["april", "april"],
    // English "may" is usually a verb.
    ["mai", "mai"],
    ["june", "juni"],
    ["july", "juli"],
    ["august", "august"],
    ["september", "september"],
    ["october", "oktober"],
    ["november", "november"],
    ["december", "desember"],
];

fn month(word: &str) -> Option<u64> {
    let i = MONTHS.iter().position(|names| names.contains(&word))?;
    Some(i as u64 + 1)
}

// "working days", "business days": a qualified unit is its own measure.
const QUALIFIED: &[&str] = &[
    "working",
    "business",
    "calendar",
    "school",
    "banking",
    "consecutive",
    "full",
];

// "30-day", "30-day-rule", "30 dagers", "30-dagersregelen", "6-månedersfristen".
// Returns whether the unit names something rather than measures it.
fn unit_or_compound(word: &str) -> Option<(Measure, u64, &'static str, bool)> {
    if let Some((measure, factor, noun)) = unit(word) {
        return Some((measure, factor, noun, false));
    }
    if let Some((head, _)) = word.split_once('-')
        && let Some((measure, factor, noun)) = unit(head)
    {
        return Some((measure, factor, noun, true));
    }
    let genitive = [
        ("sekunders", "s"),
        ("minutters", "min"),
        ("timers", "h"),
        ("dagers", "d"),
        ("døgns", "d"),
        ("ukers", "uke"),
        ("måneders", "mnd"),
        ("mnds", "mnd"),
        ("års", "år"),
    ];
    let (_, base) = genitive.iter().find(|(stem, _)| word.starts_with(stem))?;
    let (measure, factor, noun) = unit(base)?;
    Some((measure, factor, noun, true))
}

fn compound_count(word: &str) -> Option<String> {
    let stems = [
        ("dager", "dag"),
        ("dag", "dag"),
        ("uker", "uke"),
        ("uke", "uke"),
        ("timer", "time"),
    ];
    let (stem, base) = stems.iter().find(|(stem, _)| word.ends_with(stem))?;
    let head = &word[..word.len() - stem.len()];
    (head.chars().count() >= 3 && head.chars().all(char::is_alphabetic))
        .then(|| format!("{head}{base}"))
}

// Parse a whole number, joining space-separated thousands ("10 000").
fn whole(words: &[&str], tokens: &[Token<'_>], i: usize) -> Option<(u64, &'static str, usize)> {
    let number = words[i];
    let end = number
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(number.len());
    let mut count = number[..end].parse::<u64>().ok()?;
    let mut next = i + 1;
    if end == number.len() {
        while let Some(group) = words.get(next)
            && group.len() == 3
            && group.bytes().all(|b| b.is_ascii_digit())
            && tokens[next - 1].spaced
        {
            count = count.checked_mul(1000)?.checked_add(group.parse().ok()?)?;
            next += 1;
        }
    }
    let suffix = &number[end..];
    // Keep the static suffix kinds we accept: none, a hyphen word, or a unit.
    let kind = match suffix {
        "" => "",
        _ if suffix.starts_with('-') => "-",
        _ => "unit",
    };
    Some((count, kind, next))
}

// Bind whole numbers to a unit. Don't strip a sign, or mistake the tail of
// an ISO date, fraction or range for a value. Other numbers are left alone.
fn quantity_at(words: &[&str], tokens: &[Token<'_>], i: usize, floor: usize) -> Option<Quantity> {
    let number = words[i];
    // "€25", "$100"
    if let Some(rest) = number.strip_prefix(['€', '$', '£'])
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        let code = currency(&number[..number.len() - rest.len()])?;
        return Some(Quantity {
            bound: Bound::Value,
            measure: Measure::Money(code),
            amount: rest.parse().ok()?,
            label: format!("{rest} {code}"),
            count: rest.parse().ok()?,
            bytes: tokens[i].bytes.clone(),
            named: false,
            end: i + 1,
        });
    }
    if !number.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    // The second group of "10 000" belongs to the first.
    if i > floor
        && number.len() == 3
        && words[i - 1].bytes().all(|b| b.is_ascii_digit())
        && tokens[i - 1].spaced
    {
        return None;
    }
    let (count, kind, next) = whole(words, tokens, i)?;
    let digits = number
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(number.len());
    let suffix = &number[digits..];
    let mut start = i;
    let mut named = false;
    let mut written = None;
    let (measure, factor, noun, mut after) = match kind {
        "" => {
            let word = words.get(next).copied().unwrap_or_default();
            if let Some(m) = month(word) {
                (Measure::Date, 0, MONTHS[m as usize - 1][0], next + 1)
            } else if let Some((measure, factor, noun, name)) = unit_or_compound(word) {
                named = name;
                (measure, factor, noun, next + 1)
            } else if QUALIFIED.contains(&word)
                && let Some((Measure::Seconds, _, noun)) = words.get(next + 1).and_then(|w| unit(w))
            {
                let unit = format!("{word} {noun}");
                (Measure::Count(unit), 1, "", next + 2)
            } else if let Some(unit) = compound_count(word) {
                written = Some(word);
                (Measure::Count(unit), 1, "", next + 1)
            } else if i > floor
                && let Some(code) = currency(words[i - 1])
            {
                start = i - 1;
                (Measure::Money(code), 1, code, next)
            } else {
                return None;
            }
        }
        _ => {
            let suffix = suffix.strip_prefix('-').unwrap_or(suffix);
            let (measure, factor, noun, name) = unit_or_compound(suffix)?;
            // "30-day" describes a length; "30-dagersregelen" names a rule.
            named = name || suffix.contains('-');
            (measure, factor, noun, i + 1)
        }
    };
    let amount = match &measure {
        Measure::Date => {
            let month = month(words[next])?;
            let days = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
            if count == 0 || count > days[month as usize - 1] {
                return None;
            }
            month * 100 + count
        }
        _ => count.checked_mul(factor)?,
    };
    // Beyond any real policy value; likely an identifier or a typo.
    if amount > 1_000_000_000_000_000 {
        return None;
    }
    let (bound, prefix) = match &words[floor..start] {
        [.., "no" | "not", "more" | "longer" | "later", "than"]
        | [.., "ikke", "mer" | "lengre" | "senere", "enn"] => (Bound::Maximum, 3),
        [.., "no" | "not", "less" | "fewer" | "shorter", "than"]
        | [.., "ikke", "mindre" | "færre" | "kortere", "enn"] => (Bound::Minimum, 3),
        [.., "at", "most" | "latest"] | [.., "up", "to"] | [.., "no", "later"] => {
            (Bound::Maximum, 2)
        }
        [.., "fra", "og", "med"] => (Bound::Minimum, 3),
        [.., "til", "og", "med"] => (Bound::Maximum, 3),
        [.., "at", "least"] => (Bound::Minimum, 2),
        [
            ..,
            "less" | "fewer" | "shorter" | "lower" | "earlier",
            "than",
        ]
        | [
            ..,
            "mindre" | "færre" | "kortere" | "lavere" | "tidligere",
            "enn",
        ] => (Bound::Below, 2),
        [
            ..,
            "more" | "longer" | "later" | "greater" | "higher",
            "than",
        ]
        | [.., "mer" | "flere" | "lengre" | "senere" | "høyere", "enn"] => (Bound::Above, 2),
        [.., "minimum" | "minst" | "≥"] => (Bound::Minimum, 1),
        [
            ..,
            "maximum" | "maks" | "høyst" | "maksimalt" | "inntil" | "opptil" | "senest" | "within"
            | "innen" | "≤",
        ] => (Bound::Maximum, 1),
        [
            ..,
            "over" | "above" | "exceeding" | "exceeds" | "overstiger" | ">",
        ] => (Bound::Above, 1),
        [.., "under" | "below" | "<"] => (Bound::Below, 1),
        [.., "exactly" | "nøyaktig" | "akkurat"] => (Bound::Exact, 1),
        _ if words[after..].starts_with(&["or", "more"])
            || words[after..].starts_with(&["or", "longer"])
            || words[after..].starts_with(&["or", "above"])
            || words[after..].starts_with(&["eller", "mer"])
            || words[after..].starts_with(&["eller", "mer."])
            || words[after..].starts_with(&["eller", "lengre"])
            || words[after..].starts_with(&["eller", "over"]) =>
        {
            after += 2;
            (Bound::Minimum, 0)
        }
        _ if words[after..].starts_with(&["or", "less"])
            || words[after..].starts_with(&["or", "fewer"])
            || words[after..].starts_with(&["or", "shorter"])
            || words[after..].starts_with(&["or", "below"])
            || words[after..].starts_with(&["eller", "mindre"])
            || words[after..].starts_with(&["eller", "kortere"])
            || words[after..].starts_with(&["eller", "under"]) =>
        {
            after += 2;
            (Bound::Maximum, 0)
        }
        _ => (Bound::Value, 0),
    };
    let label = match (&measure, noun) {
        _ if written.is_some() => format!("{count} {}", written.unwrap_or_default()),
        (Measure::Months, "year") if amount % 12 == 0 => plural(amount / 12, "year"),
        (Measure::Months, _) => plural(amount, "month"),
        (Measure::Money(code), _) => format!("{count} {code}"),
        (Measure::Percent, _) => format!("{count}%"),
        (Measure::Date, name) => format!("{count} {name}"),
        (Measure::Count(unit), _) if unit.contains(' ') => plural(count, unit),
        (Measure::Count(unit), _) => format!("{count} {unit}"),
        _ => plural(count, noun),
    };
    Some(Quantity {
        bound,
        measure,
        amount,
        label,
        count,
        bytes: tokens[start - prefix].bytes.start..tokens[after - 1].bytes.end,
        named,
        end: after,
    })
}

fn plural(count: u64, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn quantities(words: &[&str], tokens: &[Token<'_>]) -> Vec<Quantity> {
    let mut found: Vec<Quantity> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let floor = found.last().map_or(0, |d| d.end);
        match quantity_at(words, tokens, i, floor) {
            Some(d) => {
                i = d.end;
                found.push(d);
            }
            None => i += 1,
        }
    }
    found
}

const IGNORE: &[&str] = &[
    "a", "an", "the", "is", "are", "be", "was", "were", "do", "does", "can", "must", "shall", "en",
    "et", "ei", "den", "det", "er", "var", "være", "kan", "skal", "må",
];
// Function words: kept in the sentence shape, never evidence of shared meaning.
const STOPWORDS: &[&str] = &[
    "which", "that", "who", "this", "these", "those", "it", "its", "they", "their", "them",
    "there", "will", "would", "should", "could", "may", "might", "has", "have", "had", "been",
    "any", "all", "each", "every", "also", "only", "then", "than", "into", "per", "about", "de",
    "dem", "deres", "denne", "dette", "disse", "har", "hadde", "blir", "ble", "vil", "kunne",
    "skulle", "bør", "alle", "hver", "hvert", "også", "bare", "at", "om", "seg", "sin", "sitt",
    "sine", "da", "så", "men", "per", "ved", "hos", "mot", "mellom", "enn",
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
    "se",
    "see",
    "jf",
    "cf",
    "<duration>",
];

// Words after "or" that qualify a bound rather than add a condition.
const QUALIFIERS: &[&str] = &[
    "more",
    "less",
    "later",
    "earlier",
    "longer",
    "shorter",
    "fewer",
    "higher",
    "lower",
    "above",
    "below",
    "greater",
    "sooner",
    "after",
    "before",
    "mer",
    "mindre",
    "senere",
    "tidligere",
    "lengre",
    "kortere",
    "flere",
    "færre",
    "høyere",
    "lavere",
    "over",
    "under",
    "etter",
    "før",
];

// Table cells and single letters (RACI codes, variables) are not shared meaning.
const CELLS: &[&str] = &["ja", "nei", "yes", "n/a", "na", "tbd", "ok"];

/// The same wording around both values except one or two words in the same
/// places: one template applied to different subjects, such as "Primary
/// caregivers get 16 weeks" and "Secondary caregivers get 4 weeks".
fn parallel(x: &[Vec<String>; 2], y: &[Vec<String>; 2]) -> bool {
    let mut differ = 0;
    let mut same = 0;
    for (a, b) in x.iter().zip(y) {
        if a.len() != b.len() {
            return false;
        }
        for (p, q) in a.iter().zip(b) {
            if p == q {
                same += 1;
            } else {
                differ += 1;
            }
        }
    }
    (1..=2).contains(&differ) && same >= 2 && differ < same
}

/// Strip common English and Norwegian inflections, for matching only.
fn stem(word: &str) -> String {
    let suffixes = [
        "'s", "ies", "es", "s", "ed", "ene", "ane", "ere", "er", "en", "et", "e",
    ];
    for suffix in suffixes {
        if let Some(head) = word.strip_suffix(suffix)
            && head.chars().count() >= 4
            && !(suffix == "s" && head.ends_with('s'))
        {
            return if suffix == "ies" {
                format!("{head}y")
            } else {
                head.to_owned()
            };
        }
    }
    word.to_owned()
}

// Looked up for every word of every comparison: FNV-1a is much faster than
// the default hasher for short words, and these sets are fixed.
#[derive(Default)]
struct Fnv(u64);

impl std::hash::Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut hash = if self.0 == 0 {
            0xcbf2_9ce4_8422_2325
        } else {
            self.0
        };
        for &byte in bytes {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        self.0 = hash;
    }
}

type Words = HashSet<&'static str, std::hash::BuildHasherDefault<Fnv>>;
static NOT_CONTENT: LazyLock<Words> = LazyLock::new(|| {
    GENERIC
        .iter()
        .chain(STOPWORDS)
        .chain(CELLS)
        .copied()
        .collect()
});
static IGNORED: LazyLock<Words> = LazyLock::new(|| IGNORE.iter().copied().collect());

fn content(word: &str) -> bool {
    !NOT_CONTENT.contains(word)
        && word.chars().any(char::is_alphabetic)
        && !word.chars().any(char::is_numeric)
        && word.chars().nth(1).is_some()
}

pub(super) struct Wording<'a> {
    pub terms: BTreeSet<&'a str>,
    pub shape: Vec<&'a str>,
    /// Whether a pause follows each word of `shape`.
    pauses: Vec<bool>,
    /// Table cell or list item of each word of `shape`.
    cells: Vec<usize>,
    /// The words come from a table row, whose first cell is its key.
    pub row: bool,
    /// End of each word of `shape` in the text.
    ends: Vec<usize>,
    pub negations: usize,
    pub negation: Option<Range<usize>>,
    pub quantities: Vec<Quantity>,
    /// Position of each quantity in `shape`.
    slots: Vec<usize>,
    /// Identifiers and ISO dates such as "K3-5" or "2026-01-20".
    pub numbers: BTreeSet<&'a str>,
    /// Years such as "2026".
    pub years: BTreeSet<&'a str>,
    starts: Vec<usize>,
}

impl<'a> Wording<'a> {
    pub fn new(tokens: &'a [Token<'_>]) -> Self {
        let words: Vec<_> = tokens
            .iter()
            .map(|token| match token.word.as_ref() {
                "includes" => "include",
                "excludes" => "exclude",
                word => word,
            })
            .collect();
        let quantities = quantities(&words, tokens);
        let mut negations = 0;
        let mut negation = None;
        let mut shape = Vec::new();
        let mut starts = Vec::new();
        let mut pauses: Vec<bool> = Vec::new();
        let mut ends: Vec<usize> = Vec::new();
        let mut cells: Vec<usize> = Vec::new();
        let mut cell = 0;
        let mut numbers = BTreeSet::new();
        let mut years = BTreeSet::new();
        let mut slots = Vec::new();
        for (word, token) in words.into_iter().zip(tokens) {
            let start = token.bytes.start;
            let before = shape.len();
            if let Some(d) = quantities.iter().find(|d| d.bytes.contains(&start)) {
                if d.bytes.start == start {
                    slots.push(shape.len());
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
            } else if !IGNORED.contains(word) {
                if word.len() == 4
                    && word
                        .parse::<u16>()
                        .is_ok_and(|y| (1900..=2100).contains(&y))
                {
                    years.insert(word);
                } else if word.chars().any(char::is_numeric)
                    && !word.chars().all(|c| c.is_ascii_digit())
                {
                    numbers.insert(word);
                }
                shape.push(word);
                starts.push(start);
            }
            if shape.len() > before {
                pauses.push(token.pause);
                ends.push(token.bytes.end);
                cells.push(cell);
            } else if let (Some(pause), Some(end)) = (pauses.last_mut(), ends.last_mut()) {
                // A negation or a later word of a duration joins the previous word.
                *pause |= token.pause;
                *end = (*end).max(token.bytes.end);
            }
            cell += usize::from(token.cell);
        }
        let terms = shape.iter().copied().filter(|w| content(w)).collect();
        Self {
            terms,
            shape,
            pauses,
            ends,
            cells,
            row: false,
            starts,
            negations,
            negation,
            quantities,
            slots,
            numbers,
            years,
        }
    }

    // Up to four words before and after a quantity in the same table cell or
    // list item, lightly stemmed, nearest first. Single letters count here:
    // "Student E" and "Student F" are different cases.
    fn window(&self, q: usize) -> [Vec<String>; 2] {
        let slot = self.slots[q];
        let cell = self.cells[slot];
        let first = self.cells.iter().position(|&c| c == cell).unwrap_or(slot);
        let last = self.cells.iter().rposition(|&c| c == cell).unwrap_or(slot);
        let near = |words: &mut dyn Iterator<Item = &&str>| {
            words
                .filter(|w| content(w) || w.len() == 1 && w.chars().all(char::is_alphabetic))
                .take(4)
                .map(|w| stem(w))
                .collect::<Vec<_>>()
        };
        let mut before = near(&mut self.shape[first..slot].iter().rev());
        // In a table row the first cell names what every value is about.
        if self.row && cell != 0 {
            let key = self.cells.iter().position(|&c| c != 0).unwrap_or(0);
            before.extend(near(&mut self.shape[..key].iter()));
        }
        [before, near(&mut self.shape[slot + 1..=last].iter())]
    }

    /// Pair quantities that measure the same thing: in the same sentence
    /// structure, or with comparable units and most of the words around them
    /// in common. Each quantity pairs at most once.
    /// `titles` holds the numbers in each side's heading: values that title
    /// their own pages ("Karens 3 måneder", "Karens 12 måneder") name topics.
    pub fn paired<'s>(
        &'s self,
        other: &'s Self,
        titles: [&BTreeSet<u64>; 2],
    ) -> Vec<(&'s Quantity, &'s Quantity)> {
        let (xs, ys) = (&self.quantities, &other.quantities);
        // Two pages titled by their own values, such as "3-month grace" and
        // "12-month grace", are about different things. A number in only one
        // heading is the claim itself and still compares.
        let titled = |x: &Quantity, y: &Quantity| {
            x.count != y.count
                && titles[0].contains(&x.count)
                && titles[1].contains(&y.count)
                && !titles[0].contains(&y.count)
                && !titles[1].contains(&x.count)
        };
        // The same structure, or one value each among the same words.
        let positional = self.shape == other.shape && xs.len() == ys.len()
            || xs.len() == 1 && ys.len() == 1 && !xs[0].named && self.terms == other.terms;
        if positional && xs.iter().zip(ys).all(|(x, y)| x.plausible(y)) {
            if (0..xs.len()).any(|i| parallel(&self.window(i), &other.window(i))) {
                return vec![];
            }
            return xs.iter().zip(ys).filter(|(x, y)| !titled(x, y)).collect();
        }
        // Long lists of values pair only by position; matching every value
        // with every other would cost more than it finds.
        if xs.len() * ys.len() > 4096 {
            return vec![];
        }
        let windows: Vec<_> = (0..ys.len()).map(|j| other.window(j)).collect();
        let mut options = vec![];
        for (i, x) in xs.iter().enumerate() {
            let left = self.window(i);
            let left_words: BTreeSet<_> = left.iter().flatten().filter(|w| w.len() > 1).collect();
            for (j, y) in ys.iter().enumerate() {
                let right = &windows[j];
                // One template, different subjects: no value here competes.
                if parallel(&left, right) {
                    return vec![];
                }
                if x.named || y.named || titled(x, y) || !x.plausible(y) {
                    continue;
                }
                let right_words: BTreeSet<_> =
                    right.iter().flatten().filter(|w| w.len() > 1).collect();
                let shared = left_words.intersection(&right_words).count();
                let smaller = left_words.len().min(right_words.len());
                if shared * 2 >= smaller && shared >= smaller.clamp(1, 3) {
                    // Prefer the value whose nearest words match.
                    let near = (0..2)
                        .map(|side| {
                            let (a, b) = (&left[side], &right[side]);
                            a.iter()
                                .take(2)
                                .filter(|w| b.iter().take(2).any(|v| v == *w))
                                .count()
                        })
                        .sum::<usize>();
                    options.push((std::cmp::Reverse((shared, near)), i, j));
                }
            }
        }
        options.sort_unstable();
        let (mut used_x, mut used_y, mut pairs) = (BTreeSet::new(), BTreeSet::new(), vec![]);
        for (_, i, j) in options {
            if !used_x.contains(&i) && !used_y.contains(&j) {
                used_x.insert(i);
                used_y.insert(j);
                pairs.push((i, j));
            }
        }
        pairs.sort_unstable();
        pairs
            .into_iter()
            .map(|(i, j)| (&self.quantities[i], &other.quantities[j]))
            .collect()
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

    /// The first alternative or exception and the words up to the next
    /// pause: `[start, end)` in `shape`. "or later", "or more" and "3 or 12"
    /// qualify or list values; they don't add a condition.
    fn clause(&self, exception: bool) -> Option<Range<usize>> {
        let start = self.shape.iter().enumerate().position(|(i, word)| {
            let next = self.shape.get(i + 1).copied().unwrap_or_default();
            if exception {
                matches!(
                    *word,
                    "except" | "unless" | "excluding" | "unntatt" | "unntak" | "bortsett"
                ) || self.shape[i..].starts_with(&["med", "mindre"])
            } else {
                matches!(*word, "or" | "alternatively" | "eller" | "alternativt")
                    && !QUALIFIERS.contains(&next)
                    && !next.starts_with(|c: char| c.is_ascii_digit())
                    && next != "<duration>"
            }
        })?;
        // "or" may end a list item or a cell; the alternative follows it.
        let end = (start + 1..self.shape.len())
            .find(|&i| self.pauses[i])
            .map_or(self.shape.len(), |i| i + 1);
        Some(start..end)
    }

    /// The clause in the text, with its closing punctuation.
    pub fn clause_span(&self, exception: bool, text: &str) -> Option<Range<usize>> {
        let clause = self.clause(exception)?;
        let end = self.ends[clause.end - 1];
        let tail = text[end..]
            .find(|c: char| !matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')'))
            .unwrap_or(text.len() - end);
        Some(self.starts[clause.start]..end + tail)
    }

    /// An alternative or exception counts only when it adds wording that the
    /// other side lacks and everything around it lines up. A list such as
    /// "A, B or C" against "A | B | C" adds nothing.
    /// `anchor` is the least number of content words or durations that must
    /// line up outside the clause; use 2 for a sentence of a longer passage.
    pub fn changed_clause(&self, other: &Self, anchor: usize) -> Option<&'static str> {
        let weight = |words: &[&str]| {
            words
                .iter()
                .filter(|w| content(w) || **w == "<duration>")
                .count()
        };
        let changed = |exception| {
            let (x, y) = (self.clause(exception), other.clause(exception));
            if x.is_none() && y.is_none() {
                return false;
            }
            let words = |w: &Self, at: &Option<Range<usize>>| -> BTreeSet<&'a str> {
                at.as_ref().map_or(BTreeSet::new(), |r| {
                    w.shape[r.clone()]
                        .iter()
                        .copied()
                        .filter(|t| content(t))
                        .collect()
                })
            };
            let (cx, cy) = (words(self, &x), words(other, &y));
            let adds = |c: &BTreeSet<&str>, o: &Self| c.iter().any(|t| !o.terms.contains(t));
            if cx == cy || !adds(&cx, other) && !adds(&cy, self) {
                return false;
            }
            let rest = |w: &Self, at: &Option<Range<usize>>| -> Vec<&'a str> {
                let r = at.clone().unwrap_or(w.shape.len()..w.shape.len());
                w.shape[..r.start]
                    .iter()
                    .chain(&w.shape[r.end..])
                    .copied()
                    .collect::<Vec<_>>()
            };
            // The words the clause qualifies, just before it (or just after
            // an opening clause), must be on the other side too.
            let anchored = |w: &Self, at: &Option<Range<usize>>, o: &[&str]| {
                let Some(r) = at else { return true };
                let (before, after) = (&w.shape[..r.start], &w.shape[r.end..]);
                let near = if before.is_empty() { after } else { before };
                weight(near) != 0
                    && near
                        .iter()
                        .filter(|t| content(t) || **t == "<duration>")
                        .all(|t| o.contains(t))
            };
            let (p, q) = (rest(self, &x), rest(other, &y));
            if weight(&p).min(weight(&q)) < anchor
                || !anchored(self, &x, &q)
                || !anchored(other, &y, &p)
            {
                return false;
            }
            if p == q {
                return true;
            }
            let terms = |words: &[&'a str]| {
                words
                    .iter()
                    .copied()
                    .filter(|w| content(w))
                    .collect::<BTreeSet<&str>>()
            };
            let (p, q) = (terms(&p), terms(&q));
            let shared = p.intersection(&q).count();
            shared >= 2 && shared * 4 >= 3 * p.len().max(q.len())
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

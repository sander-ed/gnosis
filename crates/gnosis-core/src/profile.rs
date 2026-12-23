//! Optional workspace policy and advisory OKF lifecycle checks. Neither is
//! part of the plain OKF structural validator.

use std::collections::{BTreeMap, BTreeSet};

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;

use crate::{Diagnostic, Document, Severity, parse, paths};

mod date;
pub use date::utc_date;

/// Rules apply only to the named concept types, never to unknown types.
pub type Profile = BTreeMap<String, Rule>;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    pub fields: Vec<String>,
    pub sections: Vec<String>,
}

fn absent(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Sequence(items) => items.is_empty(),
        _ => false,
    }
}

fn headings(body: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let options = Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES;
    let mut events = Parser::new_ext(body, options);
    while let Some(event) = events.next() {
        if !matches!(event, Event::Start(Tag::Heading { .. })) {
            continue;
        }
        let mut text = String::new();
        for event in events.by_ref() {
            match event {
                Event::Text(t) | Event::Code(t) => text.push_str(&t),
                Event::SoftBreak | Event::HardBreak => text.push(' '),
                Event::End(TagEnd::Heading(_)) => break,
                _ => {}
            }
        }
        names.insert(text.trim().to_owned());
    }
    names
}

fn replacement(fields: &Value) -> Option<&str> {
    fields["superseded_by"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && fields["status"] == "deprecated")
}

/// Check one concept at a caller-supplied UTC date (`YYYY-MM-DD`). Malformed
/// documents, reserved files and untyped notes are handled by `crate::lint`.
pub fn check(path: &str, bytes: &[u8], profile: &Profile, today: &str) -> Vec<Diagnostic> {
    review(path, bytes, profile, today, |_| {})
}

fn review(
    path: &str,
    bytes: &[u8],
    profile: &Profile,
    today: &str,
    visit: impl FnOnce(&Document<'_>),
) -> Vec<Diagnostic> {
    let mut findings = vec![];
    if !path.ends_with(".md")
        || path.split('/').any(|name| name.starts_with('.'))
        || matches!(path.rsplit('/').next(), Some("index.md" | "log.md"))
    {
        return findings;
    }
    let Ok(doc) = parse(path, bytes) else {
        return findings;
    };
    let fields = &doc.fields;
    let Some(kind) = fields["type"].as_str().filter(|s| !s.trim().is_empty()) else {
        return findings;
    };
    visit(&doc);
    let mut report = |severity, code, bytes, message| {
        findings.push(Diagnostic {
            path: path.into(),
            bytes,
            severity,
            code,
            message,
        });
    };
    // Once a project declares its types, an undeclared one is usually a typo.
    if !profile.is_empty() && !profile.contains_key(kind) {
        let declared: Vec<_> = profile.keys().map(String::as_str).collect();
        let hint = declared
            .iter()
            .find(|name| name.eq_ignore_ascii_case(kind))
            .map_or_else(
                || {
                    format!(
                        "Declared: {}. Add [schema.{kind:?}] to allow it.",
                        declared.join(", ")
                    )
                },
                |name| format!("Did you mean {name:?}?"),
            );
        report(
            Severity::Warning,
            "schema.unknown-type",
            0..doc.offset,
            format!("Type {kind:?} is not declared in gnosis.toml. {hint}"),
        );
    }
    if let Some(rule) = profile.get(kind) {
        for field in &rule.fields {
            let value = fields
                .get(field.as_str())
                .unwrap_or_else(|| field.split('.').fold(fields, |v, key| &v[key]));
            if absent(value) || value.as_mapping().is_some_and(|map| map.is_empty()) {
                report(
                    Severity::Error,
                    "schema.missing-field",
                    0..doc.offset,
                    format!("Workspace schema for {kind:?} requires nonempty field {field:?}."),
                );
            }
        }
        if !rule.sections.is_empty() {
            let names = headings(doc.body);
            for section in &rule.sections {
                if !names.contains(section) {
                    report(
                        Severity::Error,
                        "schema.missing-section",
                        doc.offset..doc.offset,
                        format!("Workspace schema for {kind:?} requires heading {section:?}."),
                    );
                }
            }
        }
    }
    let mut warn = |code, message| report(Severity::Warning, code, 0..doc.offset, message);
    if let Some(target) = replacement(fields) {
        warn(
            "lineage.superseded",
            format!("Deprecated; superseded_by points to {target:?}."),
        );
    } else if !absent(&fields["superseded_by"]) {
        warn(
            "lineage.invalid-replacement",
            "superseded_by requires a path and status: deprecated; not following it.".into(),
        );
    }
    let sources = &fields["sources"];
    if !absent(sources) {
        let entries = sources
            .as_sequence()
            .map_or(std::slice::from_ref(sources), Vec::as_slice);
        for (i, entry) in entries.iter().enumerate() {
            if entry["resource"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
            {
                warn(
                    "lineage.missing-source",
                    format!("sources[{i}] has no nonempty resource."),
                );
            }
        }
    }
    let stale = &fields["stale_after"];
    if !absent(stale) {
        match stale.as_str().and_then(|s| date::due(s, today)) {
            Some(true) => warn(
                "recency.review-due",
                format!(
                    "Review due (stale_after: {}); this does not mean the content is false.",
                    stale.as_str().unwrap()
                ),
            ),
            None => warn(
                "recency.invalid-date",
                "Malformed stale_after; review date unknown. Use a date or RFC 3339 timestamp."
                    .into(),
            ),
            Some(false) => {}
        }
    }
    findings
}

/// Track only concept names and declared local replacement edges, not bodies.
#[derive(Default)]
pub struct Lineage<'a> {
    concepts: BTreeSet<&'a str>,
    replacements: BTreeMap<&'a str, (String, usize)>,
}

impl<'a> Lineage<'a> {
    /// Like `check`, also collecting the facts needed for `finish`.
    pub fn check(
        &mut self,
        path: &'a str,
        bytes: &[u8],
        profile: &Profile,
        today: &str,
        legacy: bool,
        contains: impl Fn(&str) -> bool,
    ) -> Vec<Diagnostic> {
        review(path, bytes, profile, today, |doc| {
            self.concepts.insert(path);
            if let Some(uri) = replacement(&doc.fields)
                && let Some(target) = paths::resolve(path, uri, legacy, &contains)
                && contains(&target)
            {
                self.replacements.insert(path, (target, doc.offset));
            }
        })
    }

    pub fn finish(self) -> Vec<Diagnostic> {
        let mut findings = vec![];
        let mut warn = |path: &str, offset, code, message| {
            findings.push(Diagnostic {
                path: path.into(),
                bytes: 0..offset,
                severity: Severity::Warning,
                code,
                message,
            });
        };
        let mut visited = BTreeSet::new();
        for &start in self.replacements.keys() {
            let mut chain = vec![];
            let mut current = start;
            while let Some((next, offset)) = self.replacements.get(current) {
                if !visited.insert(current) {
                    if let Some(i) = chain.iter().position(|&path| path == current) {
                        for &path in &chain[i..] {
                            warn(
                                path,
                                self.replacements[path].1,
                                "lineage.replacement-cycle",
                                "superseded_by forms a cycle; no final replacement.".into(),
                            );
                        }
                    }
                    break;
                }
                if !self.concepts.contains(next.as_str()) {
                    warn(
                        current,
                        *offset,
                        "lineage.invalid-replacement",
                        format!("superseded_by points to {next:?}, not a concept."),
                    );
                    break;
                }
                chain.push(current);
                current = next;
            }
        }
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_opted_in_types_require_fields_and_real_headings() {
        let profile = Profile::from([(
            "Rule".into(),
            Rule {
                fields: vec!["title".into(), "audit.enabled".into(), "tags".into()],
                sections: vec!["Vilkår".into(), "Examples".into()],
            },
        )]);
        let input = "---\r\ntype: Rule\r\ntitle: '  '\r\naudit: {enabled: false}\r\ntags: []\r\n---\r\n\
                     ## **Vilkår**\r\n```md\r\n# Examples\r\n```\r\n";
        assert!(crate::lint(None, [("a.md", input.as_bytes())].into_iter(), |_| true).is_empty());
        let issues = check("a.md", input.as_bytes(), &profile, "2026-06-01");
        assert_eq!(issues.len(), 3);
        assert!(issues.iter().all(|d| d.severity == Severity::Error));
        assert!(issues[0].message.contains("title"));
        assert!(issues[1].message.contains("tags"));
        assert_eq!(issues[2].code, "schema.missing-section");
        assert_eq!(issues[2].bytes.start, input.find("##").unwrap());
        let custom = check("a.md", b"---\ntype: rule\n---", &profile, "2026-06-01");
        assert_eq!(custom[0].code, "schema.unknown-type");
        assert!(custom[0].message.contains("Did you mean \"Rule\""));
        assert_eq!(custom[0].severity, Severity::Warning);
        for (path, text) in [
            ("index.md", input),
            (".hidden/x.md", input),
            ("a.md", "---\ntype: ["),
        ] {
            assert!(check(path, text.as_bytes(), &profile, "2026-06-01").is_empty());
        }
    }

    #[test]
    fn review_dates_and_incomplete_sources_are_advisory_not_verdicts() {
        let inspect = |fields: &str| {
            let input = format!("---\ntype: Novel\n{fields}\n---");
            check("a.md", input.as_bytes(), &Profile::new(), "2026-06-01")
        };
        let issues =
            inspect("stale_after: 2026-06-01\nsources: [{id: missing}, {resource: 'all orders'}]");
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().all(|d| d.severity == Severity::Warning));
        assert_eq!(issues[0].code, "lineage.missing-source");
        assert_eq!(issues[1].code, "recency.review-due");
        assert!(issues[1].message.contains("does not mean"));
        assert_eq!(
            inspect("stale_after: yesterday")[0].code,
            "recency.invalid-date"
        );
        assert!(inspect("stale_after: 2026-06-02").is_empty());
        assert!(inspect("stale_after: null\ngenerated: {at: 1990-01-01}").is_empty());
    }
}

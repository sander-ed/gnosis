//! In-memory pack metadata and structural checks for OKF Markdown bundles.

use std::ops::Range;

use anyhow::{Context, Result, anyhow, ensure};
use pulldown_cmark::{Event, Options, Parser, Tag};
use serde::Serialize;
use serde_yaml_ng::{Mapping, Value};

pub mod compare;
pub mod concept;
pub mod passage;
mod paths;
pub mod profile;
pub mod search;

#[derive(Debug, Serialize)]
pub struct PackInfo {
    pub owner: String,
    pub title: String,
    pub description: String,
}

/// Read the Gnosis publication metadata, not a requirement for general OKF linting.
pub fn inspect_index(bytes: &[u8]) -> Result<PackInfo> {
    let index = parse("index.md", bytes).map_err(|d| anyhow!(d.message))?;
    let text = |key: &str| index.fields[key].as_str().unwrap_or_default();
    let owner = text("x-gnosis-owner");
    ensure!(
        !owner.trim().is_empty(),
        "index.md needs a nonempty x-gnosis-owner"
    );
    Ok(PackInfo {
        owner: owner.into(),
        title: text("title").into(),
        description: text("description").into(),
    })
}

/// Create a new index. Existing documents are never serialized by the linter.
pub fn render_index(name: &str, owner: &str, description: &str) -> Result<String> {
    ensure!(!owner.trim().is_empty(), "x-gnosis-owner cannot be empty");
    ensure!(
        !name.trim().is_empty() && !name.contains(['\r', '\n']),
        "index heading must be a nonempty single line"
    );
    let mut fields = Mapping::new();
    for (key, value) in [
        ("okf_version", "0.3"),
        ("title", name),
        ("x-gnosis-owner", owner),
        ("description", description),
    ] {
        fields.insert(Value::from(key), Value::from(value));
    }
    let yaml = serde_yaml_ng::to_string(&fields).context("encoding index metadata")?;
    Ok(format!("---\n{yaml}---\n# {name}\n"))
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub path: String,
    /// Half-open byte range in the supplied file, including any CRLFs.
    pub bytes: Range<usize>,
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
}

struct Document<'a> {
    fields: Value,
    body: &'a str,
    offset: usize,
}

fn parse<'a>(path: &str, bytes: &'a [u8]) -> Result<Document<'a>, Diagnostic> {
    let error = |code, bytes, message| Diagnostic {
        path: path.into(),
        bytes,
        severity: Severity::Error,
        code,
        message,
    };
    let text = std::str::from_utf8(bytes).map_err(|e| {
        let start = e.valid_up_to();
        let end = e.error_len().map_or(bytes.len(), |len| start + len);
        error("okf.utf8", start..end, e.to_string())
    })?;
    // Editors on Windows often save a byte order mark before the frontmatter.
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let text = &text[bom..];
    let mut lines = text.split_inclusive('\n');
    let fence = |line: &str| matches!(line, "---\n" | "---\r\n" | "---");
    let first = lines.next().unwrap_or_default();
    if !fence(first) {
        return Ok(Document {
            fields: Value::Null,
            body: text,
            offset: bom,
        });
    }
    let start = first.len();
    let mut end = start;
    for line in lines {
        if !fence(line) {
            end += line.len();
            continue;
        }
        let offset = end + line.len();
        let fields: Value = serde_yaml_ng::from_str(&text[start..end])
            .map_err(|e| error("okf.yaml", bom + start..bom + end, e.to_string()))?;
        if !fields.is_mapping() {
            return Err(error(
                "okf.mapping",
                0..bom + offset,
                "Frontmatter must be a YAML mapping.".into(),
            ));
        }
        return Ok(Document {
            fields,
            body: &text[offset..],
            offset: bom + offset,
        });
    }
    Err(error(
        "okf.yaml",
        0..bom + text.len(),
        "Unterminated YAML frontmatter.".into(),
    ))
}

// Bundles skip hidden entries, so a link to one never resolves.
fn missing_message(subject: &str, target: &str) -> String {
    if target.split('/').any(|part| part.starts_with('.')) {
        format!("{subject} points to hidden entry {target:?}, which bundles leave out.")
    } else {
        format!("{subject} points to missing bundle entry {target:?}.")
    }
}

/// Supply all Markdown files, including the root index, in diagnostic order.
/// `contains` receives normalized, bundle-relative `/` paths for files or directories.
pub fn lint<'a>(
    root_index: Option<&[u8]>,
    documents: impl Iterator<Item = (&'a str, &'a [u8])>,
    contains: impl Fn(&str) -> bool,
) -> Vec<Diagnostic> {
    let mut index = root_index.map(|bytes| parse("index.md", bytes));
    let fallback = match &index {
        None => true,
        Some(Ok(doc)) => paths::legacy_version(&doc.fields["okf_version"]),
        Some(Err(_)) => false,
    };
    let mut findings = Vec::new();
    for (path, bytes) in documents {
        if !path.ends_with(".md") || path.split('/').any(|name| name.starts_with('.')) {
            continue;
        }
        let parsed = match path {
            "index.md" => index.take().unwrap_or_else(|| parse(path, bytes)),
            _ => parse(path, bytes),
        };
        let doc = match parsed {
            Ok(doc) => doc,
            Err(error) => {
                findings.push(error);
                continue;
            }
        };
        let mut report = |severity, code, bytes, message| {
            findings.push(Diagnostic {
                path: path.into(),
                bytes,
                severity,
                code,
                message,
            })
        };
        let header = 0..doc.offset;
        if matches!(path.rsplit('/').next(), Some("index.md" | "log.md")) {
            if path != "index.md" && doc.offset != 0 {
                report(
                    Severity::Error,
                    "okf.reserved",
                    header,
                    "Only the root index may have frontmatter among reserved files.".into(),
                );
            }
        } else {
            if doc.fields["type"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
            {
                report(
                    Severity::Warning,
                    "okf.untyped",
                    header,
                    "Skipped non-concept: no nonempty string type.".into(),
                );
                continue;
            }
            if let Some(status) = doc.fields.get("status")
                && !status.is_null()
                && !matches!(status.as_str(), Some("draft" | "stable" | "deprecated"))
            {
                report(
                    Severity::Warning,
                    "okf.status",
                    header.clone(),
                    format!(
                        "Unknown status {}; readers treat it as not current. Use draft, stable or deprecated.",
                        serde_yaml_ng::to_string(status).unwrap_or_default().trim()
                    ),
                );
            }
            for (key, uri) in paths::fields(&doc.fields) {
                if let Some(target) = paths::missing(path, uri, fallback, &contains) {
                    report(
                        Severity::Warning,
                        "okf.unresolved-path",
                        header.clone(),
                        missing_message(key, &target),
                    );
                }
            }
        }
        let options = Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES;
        for (event, span) in Parser::new_ext(doc.body, options).into_offset_iter() {
            if let Event::Start(Tag::Link { dest_url, .. }) = event
                && let Some(target) = paths::missing(path, &dest_url, false, &contains)
            {
                report(
                    Severity::Warning,
                    "okf.unresolved-link",
                    doc.offset + span.start..doc.offset + span.end,
                    missing_message("Link", &target),
                );
            }
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_round_trips_free_text_and_requires_an_owner() {
        let owner = "Team: Data #2";
        let description = "false\n---\n# not a heading";
        let index = render_index("metrics", owner, description).unwrap();
        assert!(index.ends_with("---\n# metrics\n"));
        let info = inspect_index(index.as_bytes()).unwrap();
        assert_eq!(info.owner, owner);
        assert_eq!(info.title, "metrics");
        assert_eq!(info.description, description);
        assert!(inspect_index(b"---\nx-gnosis-owner: '  '\n---").is_err());
        assert!(render_index("metrics", "", "").is_err());
    }

    #[test]
    fn reports_structural_errors_in_file_order_and_skips_non_concepts() {
        let docs = [
            (".hidden/a.md", b"\xff".as_slice()),
            ("a.md", b"[ignored](missing.md)"),
            ("b.md", b"---\ntype: A\ntype: B\n---"),
            ("c.md", b"abc\xff"),
            ("d/index.md", b"---\ntitle: Nested\n---"),
            ("log.md", b"---\ntype: History\n---"),
        ];
        let issues = lint(None, docs.into_iter(), |_| panic!("unexpected lookup"));
        let codes: Vec<_> = issues.iter().map(|d| d.code).collect();
        assert_eq!(
            codes,
            [
                "okf.untyped",
                "okf.yaml",
                "okf.utf8",
                "okf.reserved",
                "okf.reserved"
            ]
        );
        assert_eq!(issues[0].severity, Severity::Warning);
        assert!(issues[1..].iter().all(|d| d.severity == Severity::Error));
        assert_eq!(issues[2].bytes, 3..4);
    }

    #[test]
    fn only_okf_lifecycle_statuses_count_as_known() {
        let check = |status: &str| {
            let text = format!("---\ntype: Rule\n{status}\n---\nText.");
            lint(None, [("a.md", text.as_bytes())].into_iter(), |_| true)
                .into_iter()
                .map(|d| d.code)
                .collect::<Vec<_>>()
        };
        for ok in [
            "status: draft",
            "status: stable",
            "status: deprecated",
            "status:",
            "",
        ] {
            assert!(check(ok).is_empty(), "{ok}");
        }
        assert_eq!(check("status: Stable"), ["okf.status"]);
        assert_eq!(check("status: [final]"), ["okf.status"]);
    }

    #[test]
    fn a_byte_order_mark_keeps_frontmatter_and_original_offsets() {
        let text = "\u{feff}---\ntype: Rule\nx-gnosis-owner: Team\n---\n[gone](x.md)";
        let issues = lint(None, [("a.md", text.as_bytes())].into_iter(), |_| false);
        assert_eq!(issues.len(), 1);
        assert_eq!(&text[issues[0].bytes.clone()], "[gone](x.md)");
        assert_eq!(inspect_index(text.as_bytes()).unwrap().owner, "Team");
        let note = "---\ntype: Note\n---\n[h](.notes/x.md)";
        let hidden = lint(None, [("a.md", note.as_bytes())].into_iter(), |_| false);
        assert!(hidden[0].message.contains("hidden"));
    }

    #[test]
    fn links_use_original_byte_ranges_and_only_look_up_local_paths() {
        let text = "---\r\ntype: Événement\r\nextra: {future: 1}\r\n---\r\n\
                    Ø [ok](../a%20b.md#part) [root](/a%20b.md) [web](https://example.org) \
                    [outside](%2e%2e/../secret) [remote](//example.org) \
                    `[code](hidden.md)` [broken](missing.md)";
        let issues = lint(None, [("dir/doc.md", text.as_bytes())].into_iter(), |p| {
            assert!(matches!(p, "a b.md" | "dir/missing.md"));
            p == "a b.md"
        });
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "okf.unresolved-link");
        assert_eq!(&text[issues[0].bytes.clone()], "[broken](missing.md)");
    }

    #[test]
    fn only_legacy_path_fields_retry_at_root_even_when_index_sorts_last() {
        let text = b"---\ntype: Metric\nsources: {resource: data.csv}\n---\n[link](data.csv)";
        let check = |index: &[u8]| {
            let docs = [("a/doc.md", text.as_slice()), ("index.md", index)];
            lint(Some(index), docs.into_iter(), |p| p == "data.csv")
                .into_iter()
                .map(|d| d.code)
                .collect::<Vec<_>>()
        };
        let old = b"---\nokf_version: 0.2\n---";
        let current = render_index("demo", "Team", "").unwrap();
        assert_eq!(check(old), ["okf.unresolved-link"]);
        assert_eq!(
            check(current.as_bytes()),
            ["okf.unresolved-path", "okf.unresolved-link"]
        );
    }
}

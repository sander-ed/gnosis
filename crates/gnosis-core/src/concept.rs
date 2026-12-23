use anyhow::{Result, ensure};
use percent_encoding::{CONTROLS, utf8_percent_encode};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::Serialize;

use crate::{Diagnostic, parse, paths};

pub fn template(kind: &str, title: &str, body: &str) -> Result<String> {
    let mut yaml = String::new();
    for (key, value) in [("type", kind), ("title", title), ("status", "draft")] {
        ensure!(
            !value.trim().is_empty() && !value.contains(char::is_control),
            "{key} must be nonempty text on one line, without tabs or other control characters"
        );
        yaml += &format!("{key}: {}\n", scalar(value));
    }
    Ok(format!(
        "---\n{yaml}---\n# {}\n\n{}\n",
        heading(title),
        body.trim_end()
    ))
}

/// Packs are read without Gnosis too, so stay a string for YAML 1.1 readers.
fn scalar(value: &str) -> String {
    let plain = value.starts_with(char::is_alphabetic)
        && !value.ends_with(' ')
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || " -_./".contains(c))
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "y" | "n" | "yes" | "no" | "on" | "off" | "true" | "false" | "null"
        );
    if plain {
        return value.into();
    }
    let mut quoted = String::from('"');
    for c in value.chars() {
        match c {
            '\\' | '"' => quoted.extend(['\\', c]),
            // YAML 1.1 breaks lines at U+2028/9; the rest are a BOM and noncharacters.
            '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}' => {
                quoted += &format!("\\u{:04X}", c as u32);
            }
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// A title is text, so it must not become a link, emphasis or HTML. A lone or
/// final `#` would otherwise read as a closing sequence.
fn heading(title: &str) -> String {
    let mut escaped = String::new();
    for (i, c) in title.char_indices() {
        if "\\[]*_`<>".contains(c) || (c == '#' && (i == 0 || i + 1 == title.len())) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

pub fn index_entry(path: &str, document: &[u8]) -> Result<String, Diagnostic> {
    let doc = parse(path, document)?;
    let title = doc.fields["title"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(path)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    const ESCAPE: &percent_encoding::AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'#')
        .add(b'%')
        .add(b'(')
        .add(b')')
        .add(b'?');
    let dest = utf8_percent_encode(path, ESCAPE);
    Ok(format!("- [{title}]({dest})"))
}

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reference {
    pub from: String,
    pub relation: &'static str,
    pub to: String,
}

pub struct PackLink {
    pub pack: String,
    pub target: String,
    pub span: std::ops::Range<usize>,
    pub label: String,
}

/// Resolve relative Markdown links in the virtual directory containing all packs.
pub fn pack_links(pack: &str, path: &str, bytes: &[u8]) -> Result<Vec<PackLink>, Diagnostic> {
    let doc = parse(path, bytes)?;
    let source = format!("{pack}/{path}");
    let mut links = Vec::new();
    let options = Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES;
    let parser = Parser::new_ext(doc.body, options);
    let definitions = parser
        .reference_definitions()
        .iter()
        .map(|(id, def)| (id.to_owned(), def.span.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut events = parser.into_offset_iter();
    while let Some((event, span)) = events.next() {
        let Event::Start(Tag::Link { dest_url, id, .. }) = event else {
            continue;
        };
        if dest_url.starts_with('/') {
            continue;
        }
        let Some(resolved) = paths::resolve(&source, &dest_url, false, &|_| false) else {
            continue;
        };
        let Some((name, target)) = resolved.split_once('/') else {
            continue;
        };
        if pack == name {
            continue;
        }
        let mut label = String::new();
        for (inner, _) in events.by_ref() {
            match inner {
                Event::End(TagEnd::Link) => break,
                Event::Text(text) | Event::Code(text) => {
                    for c in text.chars() {
                        if "\\[]<>`*_".contains(c) {
                            label.push('\\');
                        }
                        label.push(c);
                    }
                }
                Event::SoftBreak | Event::HardBreak => label.push(' '),
                _ => {}
            }
        }
        if !id.is_empty()
            && let Some(def) = definitions.get(id.as_ref())
        {
            links.push(PackLink {
                pack: name.into(),
                target: target.into(),
                span: doc.offset + def.start..doc.offset + def.end,
                label: String::new(),
            });
        }
        links.push(PackLink {
            pack: name.into(),
            target: target.into(),
            span: doc.offset + span.start..doc.offset + span.end,
            label,
        });
    }
    links.sort_by_key(|link| link.span.start);
    links.dedup_by_key(|link| link.span.start);
    Ok(links)
}

/// Only declared relations count as lineage. Never follow a URL or infer
/// authority from a mention or a high retrieval score.
pub fn references(
    path: &str,
    bytes: &[u8],
    legacy: bool,
    contains: impl Fn(&str) -> bool,
) -> Result<Vec<Reference>, Diagnostic> {
    let doc = parse(path, bytes)?;
    let mut edges = vec![];
    let mut add = |relation, uri: &str, fallback| {
        let to = paths::resolve(path, uri, fallback, &contains).unwrap_or_else(|| uri.into());
        if !uri.starts_with('#') && !uri.is_empty() {
            edges.push(Reference {
                from: path.into(),
                relation,
                to,
            });
        }
    };
    for (key, uri) in paths::fields(&doc.fields) {
        add(key, uri, legacy);
    }
    for event in Parser::new_ext(doc.body, Options::ENABLE_TABLES) {
        if let Event::Start(Tag::Link { dest_url, .. }) = event {
            add("link", &dest_url, false);
        }
    }
    edges.sort();
    edges.dedup();
    Ok(edges)
}

pub fn legacy_paths(index: &[u8]) -> Result<bool, Diagnostic> {
    parse("index.md", index).map(|doc| paths::legacy_version(&doc.fields["okf_version"]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_attribution_from_navigation_and_replacement() {
        let input = b"---\ntype: Rule\nstatus: deprecated\nsuperseded_by: new.md\nsources: {resource: ../data.csv}\n---\n[read](new.md#why) [again](new.md)";
        let edges = references("rules/old.md", input, false, |_| true).unwrap();
        assert_eq!(edges.len(), 3);
        assert_eq!(edges[0].to, "rules/new.md");
        assert_eq!(edges[1].to, "data.csv");
        assert_eq!(edges[2].relation, "superseded_by");
    }

    #[test]
    fn templates_keep_titles_as_text_and_quote_ambiguous_yaml() {
        let title = r"He said [x](y) *b* _c_ `d` <e> \ #";
        let doc = template("Rule", title, "Body.").unwrap();
        assert!(doc.contains("\n# He said \\[x\\](y) \\*b\\* \\_c\\_ \\`d\\` \\<e\\> \\\\ \\#\n"));
        assert!(
            references("a.md", doc.as_bytes(), false, |_| true)
                .unwrap()
                .is_empty()
        );
        for plain in ["Retention policy", "Risk Rule", "v1.2 rules/a_b"] {
            let doc = template("Rule", plain, "").unwrap();
            assert!(doc.contains(&format!("\ntitle: {plain}\n")), "{doc}");
        }
        assert!(
            template("Rule", "Default", "")
                .unwrap()
                .starts_with("---\ntype: Rule\ntitle: Default\nstatus: draft\n---\n# Default\n")
        );
        for odd in [
            "yes",
            "No",
            "OFF",
            "y",
            "null",
            "~",
            "2026-01-01",
            "-x",
            "+1",
            ".5",
            "a: b",
            "a #b",
            "x\"y\\z",
            "#",
            "[x]",
            "*",
            "line\u{2028}break",
            "end ",
        ] {
            let doc = template(odd, odd, "").unwrap();
            assert!(doc.contains("\ntitle: \""), "{doc}");
            let parsed = parse("a.md", doc.as_bytes()).unwrap();
            assert_eq!(parsed.fields["title"].as_str(), Some(odd));
            assert_eq!(parsed.fields["type"].as_str(), Some(odd));
        }
        let error = template("Rule", "a\tb", "").unwrap_err().to_string();
        assert!(error.contains("one line, without tabs"), "{error}");
    }
}

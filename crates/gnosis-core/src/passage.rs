//! Units of comparison. Offsets always refer to the original Markdown, not the
//! plain text used for retrieval.
use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};

use crate::{Diagnostic, parse};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Passage {
    pub path: String,
    pub heading: String,
    pub bytes: Range<usize>,
    /// One-based line of `bytes.start` in the original file.
    pub line: usize,
    /// A table body row: cells joined by " | ", the first cell is its key.
    pub row: bool,
    pub text: String,
    pub kind: String,
    pub subject: Option<String>,
    pub property: Option<String>,
    pub scope: Option<String>,
    pub effective: Option<String>,
    pub deprecated: bool,
    pub replacement: Option<String>,
}

pub fn extract(path: &str, bytes: &[u8]) -> Result<Vec<Passage>, Diagnostic> {
    if matches!(path.rsplit('/').next(), Some("index.md" | "log.md")) {
        return Ok(vec![]);
    }
    let doc = parse(path, bytes)?;
    let field = |key: &str| {
        doc.fields[key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let Some(kind) = field("type") else {
        return Ok(vec![]);
    };
    let mut unit = Passage {
        path: path.into(),
        kind,
        heading: field("title").unwrap_or_default(),
        bytes: 0..0,
        line: 0,
        row: false,
        text: String::new(),
        subject: field("x-gnosis-subject"),
        property: field("x-gnosis-property"),
        scope: field("x-gnosis-scope"),
        effective: field("x-gnosis-effective"),
        deprecated: doc.fields["status"] == "deprecated",
        replacement: field("superseded_by").filter(|_| doc.fields["status"] == "deprecated"),
    };
    let mut passages = vec![];
    let mut headings: Vec<(u8, String)> = vec![];
    let mut table_header = String::new();
    let mut text = String::new();
    let mut list_depth = 0;
    let mut start = 0;
    // Passages arrive in file order, so count lines incrementally.
    let (mut line, mut counted) = (1, 0);
    let parser = Parser::new_ext(doc.body, Options::ENABLE_TABLES);
    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(Tag::List(_)) => {
                if list_depth == 0 {
                    text.clear();
                    start = range.start;
                }
                list_depth += 1;
            }
            Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::TableHead | Tag::TableRow)
                if list_depth == 0 =>
            {
                text.clear();
                start = range.start;
            }
            Event::Text(t) | Event::Code(t) => text.push_str(&t),
            Event::SoftBreak | Event::HardBreak => text.push(' '),
            Event::End(TagEnd::Item | TagEnd::TableCell) => text.push_str(" | "),
            Event::End(TagEnd::Heading(level)) if list_depth == 0 => {
                headings.retain(|(ancestor, _)| *ancestor < level as u8);
                headings.push((level as u8, text.trim().into()));
                unit.heading = headings
                    .iter()
                    .map(|(_, title)| title.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
            }
            Event::End(TagEnd::TableHead) => {
                table_header = text.trim_end_matches(" | ").to_owned();
            }
            Event::End(end @ (TagEnd::Paragraph | TagEnd::TableRow | TagEnd::List(_))) => {
                if matches!(end, TagEnd::List(_)) {
                    list_depth -= 1;
                }
                if list_depth > 0 {
                    text.push(' ');
                    continue;
                }
                let content = text.trim_end_matches(" | ").trim();
                if content.is_empty() {
                    continue;
                }
                let mut p = unit.clone();
                if end == TagEnd::TableRow {
                    p.heading.push_str(" / ");
                    p.heading.push_str(&table_header);
                    p.row = true;
                }
                p.bytes = doc.offset + start..doc.offset + range.end;
                if p.bytes.start < counted {
                    (line, counted) = (1, 0);
                }
                line += bytes[counted..p.bytes.start]
                    .iter()
                    .filter(|&&b| b == b'\n')
                    .count();
                counted = p.bytes.start;
                p.line = line;
                p.text = content.to_owned();
                passages.push(p);
            }
            _ => {}
        }
    }
    Ok(passages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_scope_table_headers_and_original_utf8_offsets() {
        let input = "---\r\ntype: Rule\r\nx-gnosis-scope: NO\r\n---\r\n# Lån\r\n\
                     ## Frist\r\nSe [vilkår](a.md) for **90** dager.\r\n\r\n\
                     |Produkt|Dager|\r\n|---|---|\r\n|Bil|60|\r\n\r\n```sql\nSELECT 1\n```\n";
        let units = extract("terms.md", input.as_bytes()).unwrap();
        assert_eq!(units.len(), 2);
        assert_eq!(units[0].heading, "Lån / Frist");
        assert_eq!(units[0].text, "Se vilkår for 90 dager.");
        assert!(input[units[0].bytes.clone()].starts_with("Se [vilkår]"));
        assert_eq!((units[0].line, units[0].row), (7, false));
        assert!(units[1].heading.contains("Produkt | Dager"));
        assert_eq!(units[1].scope.as_deref(), Some("NO"));
        assert_eq!(units[1].text, "Bil | 60");
        assert_eq!((units[1].line, units[1].row), (11, true));
    }

    #[test]
    fn keeps_alternative_triggers_together_and_skips_untyped_notes() {
        let text = "- more than 90 days, or\n- unlikely to pay\n";
        assert!(extract("note.md", text.as_bytes()).unwrap().is_empty());
        let input = format!("---\ntype: Rule\n---\n{text}");
        let units = extract("rule.md", input.as_bytes()).unwrap();
        assert_eq!(units.len(), 1);
        assert!(units[0].text.contains("unlikely"));
        assert_eq!(&input[units[0].bytes.clone()], text);
    }
}

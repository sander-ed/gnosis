use std::io::{self, IsTerminal, Write};

use anyhow::{Context, Result, ensure};
use clap::ColorChoice;
use gnosis_core::{Diagnostic, Severity};
use gnosis_workspace::{DraftCheck, Pack, Page};

use crate::report;

#[derive(Clone, Copy)]
pub struct Ui(pub bool);

pub fn count_label(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

pub fn color(choice: ColorChoice, terminal: bool) -> bool {
    match choice {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => {
            terminal
                && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                && std::env::var_os("TERM").is_none_or(|v| v != "dumb")
        }
    }
}

// Metadata and Markdown may come from someone else's repository.
pub fn plain(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

pub fn line(value: &str) -> String {
    plain(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Ui {
    pub fn paint(&self, code: &str, text: &str) -> String {
        if self.0 {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.into()
        }
    }

    pub fn title(&self, text: &str) -> String {
        self.paint("1;36", text)
    }

    pub fn hint(&self, text: &str) {
        if io::stdout().is_terminal() {
            println!("  {}", self.paint("2", text));
        }
    }

    pub fn done(&self, text: &str) {
        let mark = if self.0 { "\x1b[1;32m✓\x1b[0m " } else { "" };
        println!("{mark}{}", line(text));
    }

    fn pack(&self, pack: &Pack) {
        if let Some(error) = &pack.error {
            let note = format!("(invalid: {})", line(error));
            println!("{}  {}", self.title(&pack.name), self.paint("1;31", &note));
            return;
        }
        let origin = pack
            .source
            .as_ref()
            .map(|s| format!("{} ({})", line(&s.git), line(&s.branch)))
            .unwrap_or_else(|| "local".into());
        println!(
            "{}  {}  {}",
            self.title(&pack.name),
            line(&pack.info.owner),
            self.paint("35", &origin)
        );
        if !pack.info.description.is_empty() {
            println!("    {}", line(&pack.info.description));
        }
    }

    pub fn list(&self, packs: &[Pack], home: bool) {
        if home {
            println!(
                "{}  {}\n",
                self.title("gnosis"),
                self.paint("2", env!("CARGO_PKG_VERSION"))
            );
        }
        if packs.is_empty() {
            println!("No packs yet. Create one or bring one in from Git.\n");
            println!(
                "  {}",
                self.title("gnosis create team-rules --owner \"Data Team\"")
            );
            println!("  {}", self.title("gnosis add <repository>"));
        } else {
            for pack in packs {
                self.pack(pack);
            }
            if home {
                let first = packs
                    .iter()
                    .find(|p| p.error.is_none())
                    .unwrap_or(&packs[0]);
                println!(
                    "\n  {}    {}    {}",
                    self.title(&format!("gnosis show {}", first.name)),
                    self.title("gnosis lint"),
                    self.title("gnosis sync --dry-run")
                );
            }
        }
        if home {
            println!("\nTry a review: gnosis demo    More commands: gnosis --help");
        }
    }

    pub fn pick(&self, offers: &[Pack]) -> Result<Vec<String>> {
        ensure!(
            io::stdin().is_terminal() && io::stdout().is_terminal(),
            "specify one or more packs: gnosis add <repository> <pack>..."
        );
        println!("{}", self.title("Available packs"));
        for (i, pack) in offers.iter().enumerate() {
            print!("  {}. ", i + 1);
            self.pack(pack);
        }
        println!("Sync replaces imported files, including local edits.");
        print!("Choose numbers separated by spaces, or Enter to cancel: ");
        io::stdout().flush()?;
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        input
            .split_whitespace()
            .map(|s| {
                let n = s.parse::<usize>().context("expected a pack number")?;
                ensure!((1..=offers.len()).contains(&n), "unknown pack number {n}");
                let pack = &offers[n - 1];
                ensure!(pack.error.is_none(), "pack {} is invalid", pack.name);
                Ok(pack.name.clone())
            })
            .collect()
    }

    pub fn page(&self, page: &Page) {
        if let (Some(origin), Some(revision)) = (&page.source, &page.revision) {
            println!(
                "{}  {} @ {}\n",
                line(&origin.git),
                line(&origin.branch),
                &revision[..12]
            );
        }
        for row in plain(page.markdown.trim_end()).lines() {
            if row.starts_with('#') {
                println!("{}", self.title(row));
            } else {
                println!("{row}");
            }
        }
        if !page.references.is_empty() {
            println!("\n{}", self.title("References"));
        }
        for edge in &page.references {
            let (direction, path) = if edge.from == page.path {
                ("to", &edge.to)
            } else {
                ("from", &edge.from)
            };
            println!(
                "  {} {direction} {}",
                self.paint("35", edge.relation),
                line(path)
            );
        }
    }

    pub fn diagnostics(&self, diagnostics: &[Diagnostic], lines: &[Option<usize>]) {
        for (i, d) in diagnostics.iter().enumerate() {
            let severity = match d.severity {
                Severity::Error => self.paint("1;31", "error"),
                Severity::Warning => self.paint("1;33", "warning"),
            };
            let place = match lines.get(i).copied().flatten() {
                Some(line) => format!("{}:{line}", self::line(&d.path)),
                None => self::line(&d.path),
            };
            println!(
                "{severity} [{}] {place}\n  {}",
                d.code,
                self::line(&d.message)
            );
        }
    }

    pub fn analysis(&self, report: &DraftCheck, lines: &[Option<usize>]) {
        self.diagnostics(&report.diagnostics, lines);
        for f in &report.findings {
            let label = f.relation.replace('_', " ");
            let context = report::context(f);
            if context.is_empty() {
                println!("{}", self.paint("1;35", &label));
            } else {
                println!(
                    "{}  {}",
                    self.paint("1;35", &label),
                    self.paint("2", &context)
                );
            }
            for t in &f.triggers {
                let kind = t.kind.replace('_', " ");
                let a = line(report::value(&t.candidate));
                let b = line(report::value(&t.other));
                if a == b {
                    println!("  {kind}: {a}");
                } else {
                    println!(
                        "  {kind}: {}  |  {}",
                        self.title(&format!("A {a}")),
                        self.paint("1;33", &format!("B {b}"))
                    );
                }
            }
            for (side, p, text) in report::excerpts(f, *self, Some((80, 150))) {
                let color = if side == "A" { "1;36" } else { "1;33" };
                println!(
                    "  {}  {text}\n     {}",
                    self.paint(color, side),
                    self.paint("2", &report::location(report, p))
                );
            }
            if f.copies > 1 {
                println!("  {} occurrences in this group", f.copies);
            }
            println!();
        }
        let c = &report.coverage;
        if c.findings != 0 {
            println!(
                "{}: {}",
                count_label(c.findings, "finding"),
                report::summary(report)
            );
        }
        println!(
            "{} in {} | {}",
            count_label(c.documents, "document"),
            count_label(c.packs.len(), "pack"),
            count_label(c.compared, "comparison"),
        );
        if let Some(note) = report::limited(report) {
            println!("{}", self.paint("1;33", &note));
        }
        println!("Experimental · wording only · no match does not imply agreement");
    }
}

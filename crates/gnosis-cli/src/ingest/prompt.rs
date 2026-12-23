use std::io::{self, Write};

use anyhow::{Result, ensure};
use gnosis_ingest::{Reply, Response, Session};

use crate::ui::Ui;

fn answer(ui: Ui, label: &str) -> Result<String> {
    print!("{} ", ui.title(label));
    io::stdout().flush()?;
    let mut input = String::new();
    ensure!(
        io::stdin().read_line(&mut input)? > 0,
        "interview paused; resume with the ID above"
    );
    Ok(input.trim_end_matches(['\r', '\n']).to_owned())
}

pub(super) fn ask(s: &Session, mut reply: Reply, ui: Ui) -> Result<Reply> {
    println!();
    match &mut reply.response {
        Response::Clarify(c) => {
            for source in &s.sources {
                println!("Evidence: {:?}", source.path);
            }
            c.expert = answer(ui, "Business expert:")?;
            c.intent = answer(ui, "What should happen, and to whom?")?;
            c.implementation = answer(ui, "What happens today?")?;
            c.boundary = answer(ui, "Give the reader a boundary case (question only):")?;
            c.expected = answer(ui, "Expected answer (hidden from the reader):")?;
        }
        Response::Answer {
            expert,
            answer: value,
        } => {
            *expert = answer(ui, "Business expert:")?;
            *value = answer(ui, "Answer:")?;
        }
        Response::Draft(p) => {
            if let Some(c) = &s.clarification {
                println!(
                    "Intent: {:?}\nObserved: {:?}\nCase: {:?} -> {:?}",
                    c.intent, c.implementation, c.boundary, c.expected
                );
            }
            for exchange in &s.exchanges {
                println!("{:?} -> {:?}", exchange.question, exchange.answer);
            }
            p.author = answer(ui, "Author:")?;
            p.path = answer(ui, "New concept path (e.g. rules/default.md):")?;
            if !p.path.ends_with(".md") {
                p.path.push_str(".md");
            }
            p.kind = answer(ui, "Type [Rule]:")?;
            if p.kind.is_empty() {
                p.kind = "Rule".into();
            }
            p.title = answer(ui, "Title:")?;
            println!("Enter Markdown. Finish with a single . on its own line.");
            loop {
                let row = answer(ui, ">")?;
                if row == "." {
                    break;
                }
                p.body.push_str(&row);
                p.body.push('\n');
            }
        }
        Response::Review(r) => {
            r.reviewer = answer(ui, "Independent reader:")?;
            r.outcome = answer(ui, "What happens in the boundary case?")?;
            r.reasoning = answer(ui, "Why? Address any conflicting evidence:")?;
            r.verdict = answer(ui, "Verdict (pass or revise):")?;
        }
    }
    Ok(reply)
}

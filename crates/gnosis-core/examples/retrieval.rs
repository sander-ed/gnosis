//! `cargo run -p gnosis-core --release --example retrieval -- 10000`
//! Repeat with 100000 and 1000000. For peak RSS use `/usr/bin/time -l`
//! (macOS) or `/usr/bin/time -v` (Linux) on the built executable.

use std::hint::black_box;
use std::time::{Duration, Instant};

use gnosis_core::{passage::Passage, search::Index};

const RULE: &str = "Retail loans default after 90 days.";
const CHANGE: &str = "Retail loans default after 60 days.";

fn passage(path: &str, text: String) -> Passage {
    Passage {
        path: path.into(),
        heading: String::new(),
        bytes: 0..text.len(),
        line: 1,
        row: false,
        text,
        kind: "Rule".into(),
        subject: None,
        property: None,
        scope: None,
        effective: None,
        deprecated: false,
        replacement: None,
    }
}

fn p95(mut run: impl FnMut()) -> Duration {
    let mut times = [Duration::ZERO; 40];
    for t in &mut times {
        let start = Instant::now();
        run();
        *t = start.elapsed();
    }
    times.sort_unstable();
    times[37]
}

fn main() {
    let n = std::env::args()
        .nth(1)
        .map(|s| s.parse().unwrap())
        .unwrap_or(10_000_usize);
    assert!(n > 0);
    let draft = passage("draft", RULE.into());
    for workload in ["unrelated", "common", "duplicates", "near"] {
        let mut index = Index::default();
        let start = Instant::now();
        for i in 0..n {
            let path = format!("pack-{:02}/rule-{i:07}.md", i % 100);
            let text = match workload {
                "unrelated" => format!("Equipment maintenance ticket{i}"),
                "common" => format!("Retail loans default after review by team{i}"),
                "duplicates" => RULE.into(),
                _ => format!("{RULE} Segment {i}"),
            };
            index.replace(&path, vec![passage(&path, text)]);
        }
        let build = start.elapsed();
        let mid = n / 2;
        let path = format!("pack-{:02}/rule-{mid:07}.md", mid % 100);
        let mut edits = ["Retail loans default after 30 days.", CHANGE]
            .into_iter()
            .cycle();
        let edit = p95(|| index.replace(&path, vec![passage(&path, edits.next().unwrap().into())]));
        let found = index
            .query(&draft, 5)
            .hits
            .iter()
            .any(|h| h.passage.path == path);
        println!(
            "{workload} n={n} build={build:?} edit_one_p95={edit:?} recall@5={}/1",
            u8::from(found)
        );
        for k in [16, 32, 64] {
            let query = p95(|| {
                black_box(index.query(&draft, k));
            });
            let result = index.query(&draft, k);
            println!(
                "  k={k} query_p95={query:?} postings={} shortlisted={} truncated={}",
                result.postings_visited,
                result.hits.len(),
                result.truncated
            );
        }
        assert!(found, "missed curated change: {workload}");
    }
}

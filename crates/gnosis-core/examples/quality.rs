//! Offline evaluation. Keep the independently labelled corpus outside the repo.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;

use anyhow::{Context, Result, ensure};
use gnosis_core::{compare, passage, search};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Family {
    id: String,
    language: String,
    draft: String,
    references: Vec<Reference>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    markdown: String,
    judgments: [bool; 2],
    adjudicated: Option<bool>,
}

impl Reference {
    fn expected(&self) -> Result<bool> {
        let [first, second] = self.judgments;
        if first == second {
            ensure!(
                self.adjudicated.is_none_or(|v| v == first),
                "conflicting labels"
            );
            Ok(first)
        } else {
            self.adjudicated.context("unresolved disagreement")
        }
    }
}

fn one(path: &str, text: &str) -> Result<passage::Passage> {
    let mut units = passage::extract(path, text.as_bytes())
        .map_err(|d| anyhow::anyhow!("{path}: {}", d.code))?;
    ensure!(units.len() == 1, "{path}: expected one typed passage");
    Ok(units.pop().unwrap())
}

#[derive(Default)]
struct Metrics {
    families: usize,
    positives: usize,
    retrieved: usize,
    flagged: usize,
    correct: usize,
    clean: usize,
    false_alarms_on_clean: usize,
    truncated: usize,
    abstained: usize,
}

impl Metrics {
    fn evaluate(&mut self, family: &Family) -> Result<()> {
        let draft = one("draft.md", &family.draft)?;
        ensure!(
            family.references.len() > 5,
            "need more than five references for Recall@5"
        );
        let mut index = search::Index::default();
        let mut expected = BTreeSet::new();
        for (i, reference) in family.references.iter().enumerate() {
            let path = format!("ref-{i:08}.md");
            index.replace(&path, vec![one(&path, &reference.markdown)?]);
            if reference.expected()? {
                expected.insert(path);
            }
        }
        ensure!(
            index.passages().count() == family.references.len(),
            "label each distinct group once"
        );
        let result = index.query(&draft, search::CANDIDATE_LIMIT);
        self.families += 1;
        self.truncated += usize::from(result.truncated);
        self.clean += usize::from(expected.is_empty());
        self.positives += expected.len();
        let mut reported = false;
        for (rank, hit) in result.hits.iter().enumerate() {
            let positive = expected.contains(&hit.passage.path);
            self.retrieved += usize::from(rank < 5 && positive);
            if let Some(finding) = compare::compare(&draft, hit.passage) {
                reported = true;
                if finding.relation == "possible_conflict" {
                    self.flagged += 1;
                    self.correct += usize::from(positive);
                    self.false_alarms_on_clean += usize::from(expected.is_empty());
                }
            }
        }
        self.abstained += usize::from(!reported);
        Ok(())
    }

    fn passes(&self) -> bool {
        self.clean > 0
            && self.positives > 0
            && self.flagged > 0
            && self.retrieved * 100 >= 95 * self.positives
            && self.correct * 100 >= 90 * self.flagged
    }
}

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .context("supply a labelled YAML corpus")?;
    let families: Vec<Family> = serde_yaml_ng::from_reader(File::open(path)?)?;
    let mut seen = BTreeSet::new();
    let mut results = BTreeMap::<&str, Metrics>::new();
    for family in &families {
        ensure!(
            matches!(family.language.as_str(), "en" | "nb"),
            "expected en or nb"
        );
        ensure!(
            !family.id.trim().is_empty() && seen.insert(&family.id),
            "missing or repeated family ID"
        );
        results
            .entry(&family.language)
            .or_default()
            .evaluate(family)
            .with_context(|| format!("invalid family {}", family.id))?;
    }
    for (language, m) in &results {
        println!(
            "{language} families={} recall@5={}/{} conflict_precision={}/{} conflict_recall={}/{} false_alarms/clean={}/{} no_finding={} truncated={}",
            m.families,
            m.retrieved,
            m.positives,
            m.correct,
            m.flagged,
            m.correct,
            m.positives,
            m.false_alarms_on_clean,
            m.clean,
            m.abstained,
            m.truncated
        );
    }
    ensure!(
        seen.len() >= 200 && results.len() == 2,
        "need 200+ independent families across en and nb"
    );
    ensure!(
        results.values().all(Metrics::passes),
        "insufficient coverage or quality below target"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disagreement_needs_adjudication_and_false_alarms_count_against_precision() {
        let mut family = Family {
            id: "fixture".into(),
            language: "en".into(),
            draft: "---\ntype: Rule\n---\nKeep account records for 90 days.".into(),
            references: (0..6)
                .map(|i| Reference {
                    markdown: format!("---\ntype: Rule\n---\nUnrelated equipment {i}."),
                    judgments: [false, false],
                    adjudicated: None,
                })
                .collect(),
        };
        family.references[0].markdown = family.draft.replace("90", "60");
        family.references[0].judgments = [true, false];
        let mut metrics = Metrics::default();
        assert!(metrics.evaluate(&family).is_err());
        family.references[0].adjudicated = Some(true);
        metrics.evaluate(&family).unwrap();
        assert_eq!(
            (metrics.retrieved, metrics.correct, metrics.flagged),
            (1, 1, 1)
        );
        assert!(!metrics.passes());
        family.references[0].adjudicated = Some(false);
        metrics.evaluate(&family).unwrap();
        assert_eq!((metrics.false_alarms_on_clean, metrics.flagged), (1, 2));
        assert!(!metrics.passes());
    }
}

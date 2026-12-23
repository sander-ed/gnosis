use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, anyhow, ensure};
use gnosis_core::passage::{self, Passage};
use gnosis_core::{Diagnostic, Severity, compare, concept, profile, search};
use serde::Serialize;

use super::author::Addition;
use super::cache::{self, Cache};
use super::{Files, Manifest, lint, selected_packs};

const MAX_FINDINGS: usize = 128;

#[derive(Serialize)]
pub struct Finding {
    pub relation: String,
    pub triggers: Vec<compare::Trigger>,
    pub explanation: String,
    pub action: String,
    pub candidate: Passage,
    pub other: Passage,
    pub reasons: Vec<&'static str>,
    pub copies: usize,
    pub locations: Vec<Passage>,
}

#[derive(Default, Serialize)]
pub struct Coverage {
    pub packs: Vec<String>,
    pub documents: usize,
    pub reindexed: usize,
    pub queries: usize,
    pub postings_visited: usize,
    pub compared: usize,
    pub truncated: bool,
}

#[derive(Default, Serialize)]
pub struct DraftCheck {
    pub snapshot: String,
    pub diagnostics: Vec<Diagnostic>,
    pub findings: Vec<Finding>,
    pub coverage: Coverage,
    pub truncated: bool,
}

fn hash_part(hash: &mut blake3::Hasher, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn inspect(report: &mut DraftCheck, name: &str, files: &Files, schema: &profile::Profile) {
    let mut issues = lint::check(files);
    let today = lint::today();
    let legacy = files
        .get("index.md")
        .is_none_or(|index| concept::legacy_paths(index).unwrap_or(false));
    let mut lineage = profile::Lineage::default();
    for (path, bytes) in files {
        issues.extend(lineage.check(path, bytes, schema, &today, legacy, |p| {
            files.contains_key(p)
        }));
    }
    issues.extend(lineage.finish());
    for mut d in issues {
        d.path.insert_str(0, name);
        report.diagnostics.push(d);
    }
}

fn candidate_files(root: &Path) -> Result<Files> {
    lint::paths(root)?
        .into_iter()
        .map(|path| {
            let bytes = if path.ends_with(".md") {
                lint::read_markdown(&root.join(&path))?
            } else {
                vec![]
            };
            Ok((path, bytes))
        })
        .collect()
}

fn catalog(
    root: &Path,
    selected: &[String],
    audit: bool,
    report: &mut DraftCheck,
    manifest: &Manifest,
    raw: Option<&[u8]>,
) -> Result<(search::Index, blake3::Hasher)> {
    let packs = selected_packs(root, manifest, selected)?;
    ensure!(
        !packs.is_empty(),
        "no packs to compare; start with `gnosis create`"
    );
    let mut hash = blake3::Hasher::new();
    hash_part(&mut hash, cache::VERSION.as_bytes());
    hash_part(&mut hash, raw.unwrap_or_default());
    let location = cache::location(root, selected);
    let mut data = location
        .as_deref()
        .and_then(Cache::load)
        .unwrap_or_default();
    let today = lint::today();
    let scans = lint::per_pack(&packs, |name| {
        let mut pack_hash = blake3::Hasher::new();
        let mut documents = vec![];
        let dir = root.join("gnosis").join(name);
        let paths = lint::paths(&dir)?;
        let prefix = format!("gnosis/{name}/");
        hash_part(&mut pack_hash, prefix.as_bytes());
        let plain = profile::Profile::default();
        let schema = if manifest.origin(name).is_none() {
            &manifest.schema
        } else {
            &plain
        };
        let (_, mut diagnostics) = lint::scan(
            &dir,
            &paths,
            audit.then_some(schema),
            &today,
            true,
            |path, bytes| {
                let id = format!("{prefix}{path}");
                hash_part(&mut pack_hash, id.as_bytes());
                let Some(bytes) = bytes else {
                    let mut asset = blake3::Hasher::new();
                    asset.update_reader(fs::File::open(dir.join(path))?)?;
                    hash_part(&mut pack_hash, asset.finalize().as_bytes());
                    return Ok(());
                };
                let digest = *blake3::hash(bytes).as_bytes();
                hash_part(&mut pack_hash, &digest);
                let units = if data.documents.get(&id) != Some(&digest) {
                    match passage::extract(&id, bytes) {
                        Ok(units) => Some(units),
                        Err(_) if audit => return Ok(()),
                        Err(d) => return Err(anyhow!("{}: {}", d.path, d.message)),
                    }
                } else {
                    None
                };
                documents.push((id, digest, units));
                Ok(())
            },
        )?;
        for d in &mut diagnostics {
            d.path.insert_str(0, &prefix);
        }
        Ok((pack_hash.finalize(), diagnostics, documents))
    })?;
    let mut current = BTreeMap::new();
    for (digest, diagnostics, documents) in scans {
        hash_part(&mut hash, digest.as_bytes());
        report.diagnostics.extend(diagnostics);
        report.coverage.documents += documents.len();
        for (id, digest, units) in documents {
            if let Some(units) = units {
                data.index.replace(&id, units);
                report.coverage.reindexed += 1;
            }
            current.insert(id, digest);
        }
    }
    report.coverage.packs.extend(packs);
    for old in data.documents.keys() {
        if !current.contains_key(old) {
            data.index.replace(old, vec![]);
        }
    }
    if data.documents != current
        && let Some(path) = location
    {
        data.documents = current;
        // Read-only or full cache storage must never block analysis.
        let _ = data.save(&path);
    }
    Ok((data.index, hash))
}

fn compare_draft(report: &mut DraftCheck, index: &search::Index, units: &[Passage]) {
    let queries = units
        .iter()
        .map(|p| (p, index.query(p, search::CANDIDATE_LIMIT)));
    compare_all(report, queries, false);
}

fn compare_all<'a>(
    report: &mut DraftCheck,
    queries: impl Iterator<Item = (&'a Passage, search::Search<'a>)>,
    audit: bool,
) {
    let mut shown = BTreeSet::new();
    for (draft, result) in queries {
        report.coverage.queries += 1;
        report.coverage.postings_visited += result.postings_visited;
        report.truncated |= result.truncated;
        if result.hits.is_empty() {
            continue;
        }
        let compare_hit = compare::compare_against(draft);
        for hit in result.hits {
            let other = hit.passage;
            report.coverage.compared += 1;
            let Some(c) = compare_hit(other) else {
                continue;
            };
            if audit {
                let mut pair = [
                    (&draft.path, draft.bytes.start),
                    (&other.path, other.bytes.start),
                ];
                pair.sort();
                if !shown.insert(pair) {
                    continue;
                }
            }
            report.findings.push(Finding {
                relation: c.relation.into(),
                triggers: c.triggers,
                explanation: c.explanation,
                action: c.action,
                candidate: draft.clone(),
                other: other.clone(),
                reasons: hit.reasons,
                copies: hit.copies,
                locations: hit.locations.into_iter().cloned().collect(),
            });
            if report.findings.len() == MAX_FINDINGS {
                report.truncated = true;
                break;
            }
        }
        if report.findings.len() == MAX_FINDINGS {
            break;
        }
    }
    report.coverage.truncated = report.truncated;
}

fn draft_units(report: &mut DraftCheck, path: &str, bytes: &[u8]) -> Vec<Passage> {
    match passage::extract(path, bytes) {
        Ok(units) => units,
        Err(d) => {
            if !report
                .diagnostics
                .iter()
                .any(|other| other.path == d.path && other.code == d.code)
            {
                report.diagnostics.push(d);
            }
            vec![]
        }
    }
}

fn inspect_single(
    root: &Path,
    report: &mut DraftCheck,
    schema: &profile::Profile,
    prior: Option<&str>,
    id: &str,
    bytes: &[u8],
) -> Result<()> {
    let (names, index, target) = if let Some(old) = prior {
        let (pack, target) = old.split_once('/').context("use --replaces PACK/PATH.md")?;
        ensure!(
            report.coverage.packs.iter().any(|name| name == pack),
            "prior document must be in the selected packs"
        );
        let dir = root.join("gnosis").join(pack);
        let names = lint::paths(&dir)?;
        ensure!(
            target.ends_with(".md") && names.contains(target),
            "unknown prior document {old}"
        );
        (
            names,
            Some(lint::read_markdown(&dir.join("index.md"))?),
            target,
        )
    } else {
        (
            BTreeSet::new(),
            None,
            id.rsplit(['/', '\\']).next().unwrap_or(id),
        )
    };
    let mut diagnostics =
        gnosis_core::lint(index.as_deref(), [(target, bytes)].into_iter(), |name| {
            target == name
                || names.contains(name)
                || names
                    .range(format!("{name}/")..)
                    .next()
                    .is_some_and(|key| key.starts_with(&format!("{name}/")))
        });
    diagnostics.extend(profile::check(target, bytes, schema, &lint::today()));
    for mut d in diagnostics {
        d.path = id.to_owned();
        report.diagnostics.push(d);
    }
    Ok(())
}

pub fn analyze(
    root: &Path,
    candidate: Option<&Path>,
    packs: &[String],
    replaces: Option<&str>,
) -> Result<DraftCheck> {
    let mut report = DraftCheck::default();
    let (manifest, raw) = Manifest::read(root)?;
    let (mut index, mut hash) = catalog(
        root,
        packs,
        candidate.is_none(),
        &mut report,
        &manifest,
        raw.as_deref(),
    )?;
    if let Some(path) = candidate {
        let input = root.join(path);
        let meta = input
            .symlink_metadata()
            .with_context(|| format!("reading {}", path.display()))?;
        let (files, prefix) = if meta.is_dir() {
            ensure!(
                replaces.is_none(),
                "--replaces requires a single Markdown file"
            );
            (candidate_files(&input)?, format!("{}/", path.display()))
        } else {
            ensure!(
                meta.is_file() && meta.len() <= 16 * 1024 * 1024,
                "expected a regular Markdown file up to 16 MiB"
            );
            let name = input
                .file_name()
                .and_then(|s| s.to_str())
                .context("expected a Markdown file")?;
            ensure!(
                name.ends_with(".md"),
                "expected a .md file or a bundle directory"
            );
            (
                Files::from([(name.into(), lint::read_markdown(&input)?)]),
                String::new(),
            )
        };
        let root = root.canonicalize()?;
        let mut units = vec![];
        if meta.is_dir() {
            inspect(&mut report, &prefix, &files, &manifest.schema);
        }
        for (relative, bytes) in files {
            if !relative.ends_with(".md") || relative.split('/').any(|p| p.starts_with('.')) {
                continue;
            }
            let source = if meta.is_dir() {
                input.join(&relative)
            } else {
                input.clone()
            };
            let source = source.canonicalize()?;
            let local = source
                .strip_prefix(root.join("gnosis"))
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"));
            let id = if meta.is_dir() {
                format!("{prefix}{relative}")
            } else {
                path.display().to_string()
            };
            let old = replaces.or(local.as_deref());
            if let Some(old) = old {
                index.replace(&format!("gnosis/{old}"), vec![]);
                hash_part(&mut hash, old.as_bytes());
            }
            if meta.is_file() {
                inspect_single(&root, &mut report, &manifest.schema, old, &id, &bytes)?;
            }
            hash_part(&mut hash, id.as_bytes());
            hash_part(&mut hash, &bytes);
            units.extend(draft_units(&mut report, &id, &bytes));
        }
        if units.is_empty()
            && !report
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error)
        {
            report
                .diagnostics
                .push(no_content(&path.display().to_string()));
        }
        compare_draft(&mut report, &index, &units);
    } else {
        compare_all(&mut report, index.audit(search::CANDIDATE_LIMIT), true);
    }
    report.snapshot = hash.finalize().to_string();
    Ok(report)
}

fn no_content(path: &str) -> Diagnostic {
    Diagnostic {
        path: path.into(),
        bytes: 0..0,
        severity: Severity::Error,
        code: "candidate.empty",
        message: "No comparable text. Add a frontmatter type and a paragraph, list or table."
            .into(),
    }
}

pub fn check_draft(root: &Path, pack: &str, relative: &str, bytes: &[u8]) -> Result<DraftCheck> {
    let mut report = DraftCheck::default();
    let addition = Addition::prepare(root, pack, relative, bytes)?;
    let (manifest, raw) = Manifest::read(root)?;
    let after = addition.change.after.as_ref().unwrap();
    let prefix = format!("gnosis/{pack}/");
    let id = format!("{prefix}{relative}");
    inspect(&mut report, &prefix, after, &manifest.schema);
    let units = draft_units(&mut report, &id, bytes);
    if units.is_empty() {
        report.diagnostics.push(no_content(&id));
    }
    if report
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error)
    {
        let mut hash = blake3::Hasher::new();
        hash_part(&mut hash, raw.as_deref().unwrap_or_default());
        hash_part(&mut hash, id.as_bytes());
        hash_part(&mut hash, bytes);
        hash_part(&mut hash, &bincode::serialize(&report.diagnostics)?);
        report.snapshot = hash.finalize().to_string();
        return Ok(report);
    }
    let (index, mut hash) = catalog(root, &[], false, &mut report, &manifest, raw.as_deref())?;
    compare_draft(&mut report, &index, &units);
    hash_part(&mut hash, id.as_bytes());
    hash_part(&mut hash, bytes);
    hash_part(&mut hash, &after["index.md"]);
    report.snapshot = hash.finalize().to_string();
    Ok(report)
}

pub fn apply_draft(
    root: &Path,
    pack: &str,
    relative: &str,
    bytes: &[u8],
    snapshot: &str,
) -> Result<()> {
    let addition = Addition::prepare(root, pack, relative, bytes)?;
    let check = check_draft(root, pack, relative, bytes)?;
    ensure!(
        check.snapshot == snapshot,
        "stale review: candidate, policy or comparison packs changed"
    );
    ensure!(
        !check
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error),
        "resolve blocking diagnostics first"
    );
    addition.commit(root)
}

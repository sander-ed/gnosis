use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use gnosis_core::passage::{self, Passage};
use gnosis_core::{Diagnostic, Severity, compare, concept, profile, search};
use serde::Serialize;

use super::author::Addition;
use super::cache::{self, Cache};
use super::{Files, Manifest, lint, selected_packs, validate_name};

/// Findings shown when the caller doesn't choose a limit.
pub const DEFAULT_LIMIT: usize = 50;

#[derive(Serialize)]
pub struct Finding {
    pub relation: String,
    /// Shared content words over all content words of the compared wording.
    pub similarity: f64,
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
    /// Every pack that took part.
    pub packs: Vec<String>,
    /// Packs whose passages were checked (audits only; empty for a candidate).
    pub checked: Vec<String>,
    /// Packs the checked passages or the candidate were compared with.
    pub against: Vec<String>,
    /// Imported packs among `packs`. Edit them at their origin, not here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub imports: Vec<String>,
    pub documents: usize,
    pub reindexed: usize,
    pub queries: usize,
    pub postings_visited: usize,
    pub compared: usize,
    /// Queries whose candidates were sampled or capped. Advisory.
    pub bounded: usize,
    /// All findings by relation, before the limit.
    pub relations: BTreeMap<String, usize>,
    pub findings: usize,
    /// Some findings were left out by the limit.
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

/// What `gnosis check` compares.
#[derive(Default)]
pub struct Selection<'a> {
    /// A draft file or bundle to compare instead of auditing installed packs.
    pub candidate: Option<&'a Path>,
    /// Packs to audit. Default: locally authored packs, or all if none are.
    pub packs: &'a [String],
    /// Packs to compare with. Default: all installed packs.
    pub against: &'a [String],
    pub replaces: Option<&'a str>,
    /// Maximum findings to return; 0 returns all.
    pub limit: usize,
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

/// Index the selected packs (all if empty). Packs in `linted` are also
/// validated, as `lint` would; the others only supply passages to compare.
fn catalog(
    root: &Path,
    selected: &[String],
    linted: &BTreeSet<String>,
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
        let audit = linted.contains(name);
        let mut pack_hash = blake3::Hasher::new();
        let mut documents = vec![];
        let mut skipped = vec![];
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
            audit,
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
                        // An audit reports the error itself; a draft check
                        // shouldn't fail because of someone else's file.
                        Err(_) if audit => return Ok(()),
                        Err(d) => {
                            skipped.push(Diagnostic {
                                path: path.to_owned(),
                                bytes: d.bytes,
                                severity: Severity::Warning,
                                code: "check.skipped",
                                message: format!("Not compared: {}", d.message),
                            });
                            return Ok(());
                        }
                    }
                } else {
                    None
                };
                documents.push((id, digest, units));
                Ok(())
            },
        )?;
        diagnostics.extend(skipped);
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

// A finding keeps borrowing from the index until it is ranked and shown.
struct Pending<'a> {
    comparison: compare::Comparison,
    draft: &'a Passage,
    hit: search::Hit<'a>,
}

/// Differences first, then exact copies, then related wording. Context labels
/// don't make a difference less important.
fn severity(relation: &str) -> u8 {
    match relation {
        "possible_conflict" | "uncertain" | "different_context" => 0,
        "observation_vs_rule" => 1,
        "duplicate" => 2,
        _ => 3,
    }
}

/// One query and the comparisons that produced findings.
struct Answer<'a> {
    position: usize,
    group: Option<search::GroupId>,
    draft: &'a Passage,
    truncated: bool,
    postings_visited: usize,
    compared: usize,
    matches: Vec<(compare::Comparison, search::Hit<'a>)>,
}

fn answer<'a>(
    (position, group): (usize, Option<search::GroupId>),
    draft: &'a Passage,
    result: search::Search<'a>,
) -> Answer<'a> {
    let prepared = compare::Prepared::new(draft);
    let compare_hit = prepared.comparer();
    let compared = result.hits.len();
    let matches = result
        .hits
        .into_iter()
        .filter_map(|hit| Some((compare_hit(hit.passage)?, hit)))
        .collect();
    Answer {
        position,
        group,
        draft,
        truncated: result.truncated,
        postings_visited: result.postings_visited,
        compared,
        matches,
    }
}

/// Queries and comparisons are independent, so share them between threads,
/// then restore index order so the report doesn't depend on scheduling.
fn audit<'a>(
    index: &'a search::Index,
    checked: &'a search::Filter<'a>,
    allow: Option<&'a search::Filter<'a>>,
) -> Vec<Answer<'a>> {
    let parts = if index.len() < 256 {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(16)
    };
    let run = |part| {
        index
            .audit_in(search::CANDIDATE_LIMIT, checked, allow, (part, parts))
            .map(|(position, group, draft, result)| answer((position, Some(group)), draft, result))
            .collect::<Vec<_>>()
    };
    if parts == 1 {
        return run(0);
    }
    let mut answers: Vec<_> = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..parts)
            .map(|part| scope.spawn(move || run(part)))
            .collect();
        jobs.into_iter()
            .flat_map(|job| job.join().expect("audit worker panicked"))
            .collect()
    });
    answers.sort_unstable_by_key(|a| a.position);
    answers
}

fn collect<'a>(
    report: &mut DraftCheck,
    answers: impl IntoIterator<Item = Answer<'a>>,
    audit: bool,
) -> Vec<Pending<'a>> {
    let mut shown = BTreeSet::new();
    let mut pending = Vec::new();
    for answer in answers {
        let c = &mut report.coverage;
        c.queries += 1;
        c.postings_visited += answer.postings_visited;
        c.bounded += usize::from(answer.truncated);
        c.compared += answer.compared;
        let draft = answer.draft;
        for (comparison, hit) in answer.matches {
            // Report a pair of groups once, from whichever side came first.
            if audit {
                let mut pair = [answer.group, Some(hit.group)];
                pair.sort_unstable();
                if !shown.insert(pair) {
                    continue;
                }
            }
            pending.push(Pending {
                comparison,
                draft,
                hit,
            });
        }
    }
    pending
}

/// Rank every finding, then keep the most important ones: possible conflicts
/// first, then exact duplicates, then the most similar wording.
fn finish(report: &mut DraftCheck, mut pending: Vec<Pending<'_>>, limit: usize) {
    for p in &pending {
        *report
            .coverage
            .relations
            .entry(p.comparison.relation.into())
            .or_default() += 1;
    }
    report.coverage.findings = pending.len();
    pending.sort_by(|a, b| {
        let (x, y) = (&a.comparison, &b.comparison);
        severity(x.relation)
            .cmp(&severity(y.relation))
            .then_with(|| y.similarity.total_cmp(&x.similarity))
            .then_with(|| a.draft.path.cmp(&b.draft.path))
            .then_with(|| a.draft.bytes.start.cmp(&b.draft.bytes.start))
            .then_with(|| a.hit.passage.path.cmp(&b.hit.passage.path))
            .then_with(|| a.hit.passage.bytes.start.cmp(&b.hit.passage.bytes.start))
    });
    if limit != 0 && pending.len() > limit {
        pending.truncate(limit);
        report.truncated = true;
    }
    report.coverage.truncated = report.truncated;
    report.findings = pending
        .into_iter()
        .map(|p| Finding {
            relation: p.comparison.relation.into(),
            similarity: p.comparison.similarity,
            triggers: p.comparison.triggers,
            explanation: p.comparison.explanation,
            action: p.comparison.action,
            candidate: p.draft.clone(),
            other: p.hit.passage.clone(),
            reasons: p.hit.reasons,
            copies: p.hit.copies,
            locations: p.hit.locations.into_iter().cloned().collect(),
        })
        .collect();
}

fn compare_draft(
    report: &mut DraftCheck,
    index: &search::Index,
    units: &[Passage],
    allow: Option<&search::Filter<'_>>,
    limit: usize,
) {
    let answers = units.iter().enumerate().map(|(i, p)| {
        answer(
            (i, None),
            p,
            index.query_in(p, search::CANDIDATE_LIMIT, allow),
        )
    });
    let pending = collect(report, answers, false);
    finish(report, pending, limit);
}

/// The pack of a workspace passage path such as `gnosis/NAME/x.md`.
fn pack_of(path: &str) -> Option<&str> {
    path.strip_prefix("gnosis/")?.split('/').next()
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
        let dir = root.join("gnosis").join(pack);
        ensure!(
            validate_name(pack).is_ok() && dir.join("index.md").is_file(),
            "unknown pack {pack} in {old}"
        );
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

pub fn analyze(root: &Path, selection: &Selection<'_>) -> Result<DraftCheck> {
    let mut report = DraftCheck::default();
    let (manifest, raw) = Manifest::read(root)?;
    let installed = super::directories(root)?;
    for name in selection.packs.iter().chain(selection.against) {
        ensure!(installed.contains(name), "pack {name} not found");
    }
    let names = |list: &[String]| list.iter().cloned().collect::<BTreeSet<_>>();
    let against = if selection.against.is_empty() {
        installed.clone()
    } else {
        names(selection.against)
    };
    let checked = if selection.candidate.is_some() {
        BTreeSet::new()
    } else if !selection.packs.is_empty() {
        names(selection.packs)
    } else {
        let local: BTreeSet<_> = installed
            .iter()
            .filter(|name| !manifest.packs.contains_key(*name))
            .cloned()
            .collect();
        if local.is_empty() {
            installed.clone()
        } else {
            local
        }
    };
    let indexed: BTreeSet<_> = checked.union(&against).cloned().collect();
    let selected: Vec<_> = if indexed == installed {
        vec![]
    } else {
        indexed.iter().cloned().collect()
    };
    let (mut index, mut hash) = catalog(
        root,
        &selected,
        &checked,
        &mut report,
        &manifest,
        raw.as_deref(),
    )?;
    let c = &mut report.coverage;
    c.imports = indexed
        .iter()
        .filter(|name| manifest.packs.contains_key(*name))
        .cloned()
        .collect();
    c.against = against.iter().cloned().collect();
    c.checked = checked.iter().cloned().collect();
    let in_against = |p: &Passage| pack_of(&p.path).is_some_and(|name| against.contains(name));
    // Reports print paths from the project root; accept them back.
    let replaces = selection
        .replaces
        .map(|path| path.strip_prefix("gnosis/").unwrap_or(path));
    let allow = (against != indexed).then_some(&in_against as &search::Filter<'_>);
    if let Some(path) = selection.candidate {
        let input = root.join(path);
        let meta = input
            .symlink_metadata()
            .with_context(|| format!("reading {}", path.display()))?;
        let (files, prefix) = if meta.is_dir() {
            ensure!(
                replaces.is_none(),
                "--replaces requires a single Markdown file"
            );
            let shown = path.display().to_string();
            (
                candidate_files(&input)?,
                format!("{}/", shown.trim_end_matches('/')),
            )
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
        compare_draft(&mut report, &index, &units, allow, selection.limit);
    } else {
        let in_checked = |p: &Passage| pack_of(&p.path).is_some_and(|name| checked.contains(name));
        let answers = audit(&index, &in_checked, allow);
        let pending = collect(&mut report, answers, true);
        finish(&mut report, pending, selection.limit);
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
    let (index, mut hash) = catalog(
        root,
        &[],
        &BTreeSet::new(),
        &mut report,
        &manifest,
        raw.as_deref(),
    )?;
    compare_draft(&mut report, &index, &units, None, DEFAULT_LIMIT);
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

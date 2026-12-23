use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use gnosis_core::profile::{Lineage, Profile};
use gnosis_core::{Diagnostic, Severity, concept, inspect_index};

use super::{Files, Manifest, selected_packs};

pub(super) fn today() -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    gnosis_core::profile::utc_date((elapsed.as_secs() / 86_400) as u32)
}

pub(super) fn check(files: &Files) -> Vec<Diagnostic> {
    let docs = files
        .iter()
        .filter(|(name, _)| name.ends_with(".md"))
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()));
    gnosis_core::lint(files.get("index.md").map(Vec::as_slice), docs, |path| {
        if files.contains_key(path) {
            return true;
        }
        let prefix = format!("{path}/");
        files
            .range(prefix.clone()..)
            .next()
            .is_some_and(|(name, _)| name.starts_with(&prefix))
    })
}

/// Standalone bundles can be Git checkouts. Never descend into hidden entries
/// or load binary assets just to check whether a Markdown link resolves.
pub(super) fn paths(root: &Path) -> Result<BTreeSet<String>> {
    let meta = root
        .symlink_metadata()
        .with_context(|| format!("reading {}", root.display()))?;
    ensure!(
        meta.is_dir(),
        "expected a bundle directory: {}",
        root.display()
    );
    let mut files = BTreeSet::new();
    let mut pending = vec![(root.to_owned(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF-8 bundle path"))?;
            let path = format!("{prefix}{name}");
            let kind = entry.file_type()?;
            ensure!(
                kind.is_dir() || kind.is_file(),
                "unsupported bundle entry (symlinks and special files are not allowed): {}",
                root.join(&path).display()
            );
            if kind.is_dir() {
                pending.push((entry.path(), format!("{path}/")));
            } else {
                files.insert(path);
            }
        }
    }
    Ok(files)
}

pub(super) fn read_markdown(path: &Path) -> Result<Vec<u8>> {
    const MAX: usize = 16 * 1024 * 1024;
    let mut bytes = Vec::with_capacity(2048);
    fs::File::open(path)
        .with_context(|| format!("reading {}", path.display()))?
        .take(MAX as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX, "{} exceeds 16 MiB", path.display());
    Ok(bytes)
}

fn bundle(root: &Path, profile: Option<&Profile>, today: &str) -> Result<(usize, Vec<Diagnostic>)> {
    let files = paths(root)?;
    let plain = Profile::default();
    scan(
        root,
        &files,
        Some(profile.unwrap_or(&plain)),
        today,
        profile.is_some(),
        |_, _| Ok(()),
    )
}

/// Relative links into sibling packs install those packs as dependencies, so
/// `gnosis add` refuses a missing target. That makes it an error, reported
/// while the author can still fix it.
fn unresolved(root: &Path, links: Vec<(String, Vec<concept::PackLink>)>) -> Vec<Diagnostic> {
    let mut diagnostics = vec![];
    for (path, links) in links {
        // A reference-style link and its definition name the same target.
        let mut seen = BTreeSet::new();
        for link in links {
            if !seen.insert((link.pack.clone(), link.target.clone())) {
                continue;
            }
            let pack = root.join("gnosis").join(&link.pack);
            let message = if !pack.join("index.md").is_file() {
                format!(
                    "Link points to pack {:?}, which is not installed.",
                    link.pack
                )
            } else if pack.join(&link.target).symlink_metadata().is_err() {
                format!(
                    "Link points to missing entry {:?} in pack {:?}; `gnosis add` refuses this pack.",
                    link.target, link.pack
                )
            } else {
                continue;
            };
            diagnostics.push(Diagnostic {
                path: path.clone(),
                bytes: link.span,
                severity: Severity::Error,
                code: "pack.unresolved-link",
                message,
            });
        }
    }
    diagnostics
}

/// An audit must validate and index the very same bytes, even during edits.
pub(super) fn scan(
    root: &Path,
    files: &BTreeSet<String>,
    profile: Option<&Profile>,
    today: &str,
    workspace: bool,
    mut visit: impl FnMut(&str, Option<&[u8]>) -> Result<()>,
) -> Result<(usize, Vec<Diagnostic>)> {
    let contains = |path: &str| {
        if files.contains(path) {
            return true;
        }
        let prefix = format!("{path}/");
        files
            .range(prefix.clone()..)
            .next()
            .is_some_and(|name| name.starts_with(&prefix))
    };
    let read = |path: &str| read_markdown(&root.join(path));
    let index = files
        .contains("index.md")
        .then(|| read("index.md"))
        .transpose()?;
    let legacy = profile.is_some()
        && index
            .as_deref()
            .is_none_or(|bytes| concept::legacy_paths(bytes).unwrap_or(false));
    let mut docs = files.iter().peekable();
    let mut lineage = Lineage::default();
    let mut diagnostics = vec![];
    if workspace {
        let result = index
            .as_deref()
            .context("missing root index.md")
            .and_then(inspect_index);
        if let Err(error) = result {
            if profile.is_none() {
                return Err(error.context(format!("invalid pack {}", root.display())));
            }
            diagnostics.push(Diagnostic {
                path: "index.md".into(),
                bytes: 0..0,
                severity: Severity::Error,
                code: "pack.invalid-index",
                message: error.to_string(),
            });
        }
    }
    let mut count = 0;
    // Keep the root index for version-dependent path resolution. Other bodies
    // live for just one bounded batch, even for bundles larger than memory.
    while docs.peek().is_some() {
        let mut batch = vec![];
        let mut size = 0;
        for path in docs.by_ref() {
            if !path.ends_with(".md") {
                visit(path, None)?;
                continue;
            }
            let bytes = match (path.as_str(), index.as_deref()) {
                ("index.md", Some(bytes)) => Cow::Borrowed(bytes),
                _ => Cow::Owned(read(path)?),
            };
            visit(path, Some(&bytes))?;
            count += 1;
            if profile.is_none() {
                continue;
            }
            size += bytes.len();
            batch.push((path.as_str(), bytes));
            if size >= 8 * 1024 * 1024 || batch.len() >= 1024 {
                break;
            }
        }
        let Some(profile) = profile else { break };
        diagnostics.extend(gnosis_core::lint(
            index.as_deref(),
            batch.iter().map(|(path, bytes)| (*path, bytes.as_ref())),
            contains,
        ));
        for (path, bytes) in batch {
            diagnostics.extend(lineage.check(path, &bytes, profile, today, legacy, contains));
        }
    }
    diagnostics.extend(lineage.finish());
    diagnostics.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((count, diagnostics))
}

/// Overlap file reads between packs but merge in name order. A small workspace
/// needs no thread pool; cap the number of simultaneous Markdown batches.
pub(super) fn per_pack<T: Send>(
    packs: &BTreeSet<String>,
    scan: impl Fn(&str) -> Result<T> + Sync,
) -> Result<Vec<T>> {
    if packs.len() < 2 {
        return packs.iter().map(|name| scan(name)).collect();
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(12);
    let names: Vec<_> = packs.iter().collect();
    std::thread::scope(|scope| {
        let jobs: Vec<_> = names
            .chunks(names.len().div_ceil(workers))
            .map(|chunk| {
                scope.spawn(|| {
                    chunk
                        .iter()
                        .map(|name| scan(name))
                        .collect::<Result<Vec<_>>>()
                })
            })
            .collect();
        let mut results = Vec::with_capacity(names.len());
        for job in jobs {
            results.extend(job.join().expect("pack reader panicked")?);
        }
        Ok(results)
    })
}

pub fn lint(root: &Path, path: Option<PathBuf>) -> Result<(usize, Vec<Diagnostic>)> {
    match path {
        Some(path) => bundle(&root.join(path), None, &today()),
        None => lint_packs(root, &[]),
    }
}

/// Limit file reads to selected packs without dropping the authored-pack profile.
pub fn lint_packs(root: &Path, selected: &[String]) -> Result<(usize, Vec<Diagnostic>)> {
    let today = today();
    let plain = Profile::default();
    let (manifest, before) = Manifest::read(root)?;
    // A project with packs in gnosis/ is a workspace, even before gnosis.toml.
    if before.is_none() && selected.is_empty() && !root.join("gnosis").is_dir() {
        return bundle(root, None, &today);
    }
    let mut diagnostics = vec![];
    let mut count = 0;
    let packs = selected_packs(root, &manifest, selected)?;
    let results = per_pack(&packs, |name| {
        let profile = if manifest.packs.contains_key(name) {
            &plain
        } else {
            &manifest.schema
        };
        let dir = root.join("gnosis").join(name);
        let mut links = vec![];
        let (count, mut diagnostics) = scan(
            &dir,
            &paths(&dir)?,
            Some(profile),
            &today,
            true,
            |path, bytes| {
                if let Some(bytes) = bytes
                    && let Ok(found) = concept::pack_links(name, path, bytes)
                    && !found.is_empty()
                {
                    links.push((path.to_owned(), found));
                }
                Ok(())
            },
        )?;
        diagnostics.extend(unresolved(root, links));
        diagnostics.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((count, diagnostics))
    })?;
    for (name, (n, findings)) in packs.iter().zip(results) {
        count += n;
        let prefix = format!("gnosis/{name}/");
        for mut d in findings {
            d.path.insert_str(0, &prefix);
            diagnostics.push(d);
        }
    }
    Ok((count, diagnostics))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_is_local_to_authored_packs() -> Result<()> {
        let dir = tempfile::tempdir_in(".")?;
        let root = dir.path();
        let config = "[schema.Rule]\nfields=['title']\nsections=['Examples']\n\
                      [sources.team]\ngit='https://example.org/repo'\nbranch='main'\n\
                      [packs.upstream]\nsource='team'\nrevision='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'\n";
        fs::write(root.join("gnosis.toml"), config)?;
        let bytes = b"---\ntype: Rule\n---";
        for name in ["authored", "upstream"] {
            let pack = root.join("gnosis").join(name);
            fs::create_dir_all(&pack)?;
            fs::write(pack.join("index.md"), "---\nx-gnosis-owner: Team\n---\n")?;
            fs::write(pack.join("rule.md"), bytes)?;
        }
        let (count, issues) = lint(root, None)?;
        assert_eq!(count, 4);
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().all(|d| {
            d.path == "gnosis/authored/rule.md"
                && d.code.starts_with("schema.")
                && d.severity == Severity::Error
        }));
        assert!(lint(root, Some("gnosis/authored".into()))?.1.is_empty());
        assert!(check(&Files::from([("rule.md".into(), bytes.to_vec())])).is_empty());
        assert_eq!(fs::read_to_string(root.join("gnosis.toml"))?, config);
        Ok(())
    }

    #[test]
    fn standalone_checks_replacement_cycles_without_following_assets() -> Result<()> {
        let dir = tempfile::tempdir_in(".")?;
        let root = dir.path();
        fs::create_dir(root.join("nested"))?;
        fs::write(root.join(".ignored.md"), b"\xff")?;
        fs::write(root.join("script.py"), b"\xff")?;
        for (name, target) in [
            ("a.md", "b.md"),
            ("b.md", "nested/c%20d.md"),
            ("nested/c d.md", "/b.md"),
            ("retired.md", "script.py"),
        ] {
            fs::write(
                root.join(name),
                format!("---\ntype: Any\nstatus: deprecated\nsuperseded_by: {target}\n---"),
            )?;
        }
        fs::write(
            root.join("source.md"),
            "---\ntype: Any\nsources: {resource: missing.csv}\nexecutor: {resource: script.py}\n---",
        )?;
        let (count, issues) = lint(root, None)?;
        assert_eq!(count, 5);
        assert!(issues.iter().all(|d| d.severity == Severity::Warning));
        let paths_for = |code| {
            issues
                .iter()
                .filter(|d| d.code == code)
                .map(|d| d.path.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(paths_for("lineage.superseded").len(), 4);
        assert_eq!(
            paths_for("lineage.replacement-cycle"),
            ["b.md", "nested/c d.md"]
        );
        assert_eq!(paths_for("lineage.invalid-replacement"), ["retired.md"]);
        assert_eq!(paths_for("okf.unresolved-path"), ["source.md"]);
        Ok(())
    }
}

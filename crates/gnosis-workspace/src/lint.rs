use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use gnosis_core::profile::{Lineage, Profile};
use gnosis_core::{Diagnostic, concept};

use super::{Files, Manifest, directories};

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
    ensure!(
        root.symlink_metadata()?.is_dir(),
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
                "unsupported bundle entry: {path}"
            );
            if kind.is_dir() {
                pending.push((entry.path(), format!("{path}/")));
            } else {
                if name.ends_with(".md") {
                    ensure!(
                        entry.metadata()?.len() <= 16 * 1024 * 1024,
                        "{path} exceeds 16 MiB"
                    );
                }
                files.insert(path);
            }
        }
    }
    Ok(files)
}

pub(super) fn bundle(
    root: &Path,
    profile: &Profile,
    today: &str,
) -> Result<(usize, Vec<Diagnostic>)> {
    let files = paths(root)?;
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
    let read = |path: &str| fs::read(root.join(path)).with_context(|| format!("reading {path}"));
    let index = files
        .contains("index.md")
        .then(|| read("index.md"))
        .transpose()?;
    let legacy = index
        .as_deref()
        .is_none_or(|bytes| concept::legacy_paths(bytes).unwrap_or(false));
    let mut docs = files.iter().filter(|name| name.ends_with(".md")).peekable();
    let mut lineage = Lineage::default();
    let mut diagnostics = vec![];
    let mut count = 0;
    // Keep the root index for version-dependent path resolution. Other bodies
    // live for just one bounded batch, even for bundles larger than memory.
    while docs.peek().is_some() {
        let mut batch = vec![];
        let mut size = 0;
        for path in docs.by_ref() {
            let bytes = match (path.as_str(), index.as_deref()) {
                ("index.md", Some(bytes)) => Cow::Borrowed(bytes),
                _ => Cow::Owned(read(path)?),
            };
            size += bytes.len();
            batch.push((path.as_str(), bytes));
            if size >= 8 * 1024 * 1024 || batch.len() >= 1024 {
                break;
            }
        }
        count += batch.len();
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
    let today = today();
    let plain = Profile::default();
    if let Some(path) = path {
        return bundle(&root.join(path), &plain, &today);
    }
    let (manifest, before) = Manifest::read(root)?;
    if before.is_none() {
        return bundle(root, &plain, &today);
    }
    let mut diagnostics = vec![];
    let mut count = 0;
    let packs = directories(root)?;
    for name in manifest.packs.keys() {
        ensure!(
            packs.contains(name),
            "import {name} missing; run `gnosis sync`"
        );
    }
    let results = per_pack(&packs, |name| {
        let profile = if manifest.packs.contains_key(name) {
            &plain
        } else {
            &manifest.schema
        };
        bundle(&root.join("gnosis").join(name), profile, &today)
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
    use gnosis_core::Severity;

    #[test]
    fn schema_is_local_to_authored_packs() -> Result<()> {
        let dir = tempfile::tempdir_in(".")?;
        let root = dir.path();
        let config = "[schema.Rule]\nfields=['title']\nsections=['Examples']\n\
                      [sources.team]\ngit='/repo'\nbranch='main'\n\
                      [packs.upstream]\nsource='team'\nrevision='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'\n";
        fs::write(root.join("gnosis.toml"), config)?;
        let bytes = b"---\ntype: Rule\n---";
        for name in ["authored", "upstream"] {
            let pack = root.join("gnosis").join(name);
            fs::create_dir_all(&pack)?;
            fs::write(pack.join("rule.md"), bytes)?;
        }
        let (count, issues) = lint(root, None)?;
        assert_eq!(count, 2);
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

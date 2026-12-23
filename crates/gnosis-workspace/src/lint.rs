use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use gnosis_core::Diagnostic;

use super::{Files, directories};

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
fn documents(root: &Path) -> Result<(Files, usize)> {
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "expected a bundle directory: {}",
        root.display()
    );
    let mut files = Files::new();
    let mut count = 0;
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
            } else if name.ends_with(".md") {
                ensure!(
                    entry.metadata()?.len() <= 16 * 1024 * 1024,
                    "{path} exceeds 16 MiB"
                );
                files.insert(
                    path,
                    fs::read(entry.path()).with_context(|| format!("reading {name}"))?,
                );
                count += 1;
            } else {
                files.insert(path, vec![]);
            }
        }
    }
    Ok((files, count))
}

pub fn lint(root: &Path, path: Option<PathBuf>) -> Result<(usize, Vec<Diagnostic>)> {
    let bundles = match path {
        Some(path) => vec![(root.join(path), String::new())],
        None if root.join("gnosis.toml").try_exists()? => directories(root)?
            .into_iter()
            .map(|name| (root.join("gnosis").join(&name), format!("gnosis/{name}/")))
            .collect(),
        None => vec![(root.to_owned(), String::new())],
    };
    let mut diagnostics = vec![];
    let mut count = 0;
    for (dir, prefix) in bundles {
        let (files, n) = documents(&dir)?;
        count += n;
        for mut d in check(&files) {
            d.path.insert_str(0, &prefix);
            diagnostics.push(d);
        }
    }
    Ok((count, diagnostics))
}

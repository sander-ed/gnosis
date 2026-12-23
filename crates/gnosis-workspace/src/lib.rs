//! Native workspace operations. Knowledge is always materialized as plain files.
mod manifest;
mod storage;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use gnosis_core::{Diagnostic, PackInfo, Severity, inspect_index, render_index};
use gnosis_git::{Snapshot, Store};
use unicode_normalization::UnicodeNormalization;

pub use manifest::Source;
use manifest::{Manifest, validate_name};
use storage::{Change, apply, read_pack};

type Files = BTreeMap<String, Vec<u8>>;

pub struct Pack {
    pub name: String,
    pub info: PackInfo,
    pub source: Option<Source>,
}

fn directories(root: &Path) -> Result<Vec<String>> {
    let packs = root.join("gnosis");
    if !packs.try_exists()? {
        return Ok(vec![]);
    }
    ensure!(
        packs.symlink_metadata()?.is_dir(),
        "gnosis must be a regular directory"
    );
    let mut names = vec![];
    for entry in fs::read_dir(packs)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        ensure!(
            !kind.is_symlink(),
            "unexpected symlink: {}",
            entry.path().display()
        );
        if kind.is_dir() && !entry.file_name().as_encoded_bytes().starts_with(b".") {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF-8 pack name"))?;
            validate_name(&name)?;
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn check_destination(root: &Path, name: &str) -> Result<()> {
    validate_name(name)?;
    for existing in directories(root)? {
        ensure!(existing.nfc().ne(name.nfc()), "pack {name} already exists");
    }
    ensure!(
        !root.join("gnosis").join(name).try_exists()?,
        "destination already exists for {name}"
    );
    Ok(())
}

pub fn create(root: &Path, name: &str, owner: &str, description: &str) -> Result<()> {
    let (manifest, before) = Manifest::read(root)?;
    check_destination(root, name)?;
    ensure!(
        !manifest.packs.contains_key(name),
        "{name} is an import; run gnosis sync"
    );
    let index = render_index(name, owner, description)?;
    let files = BTreeMap::from([("index.md".into(), index.into_bytes())]);
    apply(
        root,
        before.as_deref(),
        before.as_deref().unwrap_or_default(),
        vec![Change {
            name: name.into(),
            before: None,
            after: Some(files),
        }],
    )
}

pub fn list(root: &Path) -> Result<Vec<Pack>> {
    let (manifest, _) = Manifest::read(root)?;
    directories(root)?
        .into_iter()
        .map(|name| {
            let index = root.join("gnosis").join(&name).join("index.md");
            let meta = index
                .symlink_metadata()
                .with_context(|| format!("missing index for {name}"))?;
            ensure!(
                meta.is_file() && meta.len() <= 16 * 1024 * 1024,
                "invalid index for {name}"
            );
            let info = inspect_index(&fs::read(index)?)
                .with_context(|| format!("invalid index for {name}"))?;
            Ok(Pack {
                source: manifest.origin(&name).cloned(),
                name,
                info,
            })
        })
        .collect()
}

fn remote_manifest(snapshot: &Snapshot) -> Result<Manifest> {
    Ok(snapshot
        .manifest()?
        .as_deref()
        .map(Manifest::parse)
        .transpose()?
        .unwrap_or_default())
}

fn resolve(store: &mut Store, name: &str, mut source: Source) -> Result<(Source, String, Files)> {
    let mut visited = BTreeSet::new();
    loop {
        ensure!(visited.insert(source.clone()), "origin cycle for {name}");
        ensure!(visited.len() <= 16, "too many origin redirects for {name}");
        let repo = store
            .fetch(&source.git, Some(&source.branch))
            .with_context(|| format!("cannot access origin {} for {name}", source.git))?;
        let manifest = remote_manifest(repo)?;
        if let Some(next) = manifest.origin(name) {
            ensure!(
                Path::new(&source.git).is_absolute() || !Path::new(&next.git).is_absolute(),
                "remote {name} cannot redirect to a local repository"
            );
            source = next.clone();
            continue;
        }
        let files = repo.pack(name)?;
        inspect_index(files.get("index.md").context("pack has no root index.md")?)
            .with_context(|| format!("invalid owner or metadata for {name}"))?;
        if let Some(error) = lint_files(&files)
            .into_iter()
            .find(|d| d.severity == Severity::Error)
        {
            bail!("{name}/{}: {}", error.path, error.message);
        }
        return Ok((source, repo.revision.clone(), files));
    }
}

/// Selection runs before any project writes. A cancelled picker returns an empty list.
pub fn add(
    root: &Path,
    repository: &str,
    branch: Option<&str>,
    select: impl FnOnce(&[Pack]) -> Result<Vec<String>>,
) -> Result<Vec<String>> {
    let (mut manifest, before) = Manifest::read(root)?;
    let local = root.join(repository);
    let git = if local.is_dir() {
        local
            .canonicalize()?
            .into_os_string()
            .into_string()
            .map_err(|_| anyhow::anyhow!("non-UTF-8 repository path"))?
    } else {
        repository.to_owned()
    };
    let mut store = Store::default();
    let repo = store.fetch(&git, branch)?;
    let source = Source {
        git,
        branch: repo.branch.clone(),
    };
    let remote = remote_manifest(repo)?;
    let mut offers = Vec::new();
    for name in repo.names()? {
        validate_name(&name)?;
        let info = inspect_index(&repo.index(&name)?)
            .with_context(|| format!("invalid index for {name}"))?;
        offers.push(Pack {
            source: Some(remote.origin(&name).unwrap_or(&source).clone()),
            name,
            info,
        });
    }
    offers.sort_by(|a, b| a.name.cmp(&b.name));
    ensure!(!offers.is_empty(), "no packs in this repository");
    let selected = select(&offers)?;
    if selected.is_empty() {
        return Ok(selected);
    }
    let mut changes = vec![];
    for name in &selected {
        ensure!(
            offers.iter().any(|offer| &offer.name == name),
            "unknown pack {name}"
        );
        check_destination(root, name)?;
        ensure!(
            !manifest.packs.contains_key(name),
            "already tracking {name}; run gnosis sync"
        );
        let (origin, revision, files) = resolve(&mut store, name, source.clone())?;
        manifest.pin(name, origin, revision);
        changes.push(Change {
            name: name.clone(),
            before: None,
            after: Some(files),
        });
    }
    apply(
        root,
        before.as_deref(),
        toml::to_string(&manifest)?.as_bytes(),
        changes,
    )?;
    Ok(selected)
}

pub fn sync(root: &Path) -> Result<Vec<String>> {
    let (mut manifest, before) = Manifest::read(root)?;
    let mut store = Store::default();
    let mut changes = vec![];
    let mut updated = vec![];
    let installed = directories(root)?;
    for (name, pin) in &mut manifest.packs {
        let source = &manifest.sources[&pin.source];
        let dir = root.join("gnosis").join(name);
        let local = if installed.contains(name) {
            Some(read_pack(&dir)?)
        } else {
            ensure!(!dir.try_exists()?, "unexpected destination for {name}");
            None
        };
        let (origin, revision, files) = resolve(&mut store, name, source.clone())?;
        ensure!(
            &origin == source,
            "origin changed for {name}; remove and add it again"
        );
        if pin.revision != revision || local.as_ref() != Some(&files) {
            updated.push(name.clone());
            pin.revision = revision;
            changes.push(Change {
                name: name.clone(),
                before: local,
                after: Some(files),
            });
        }
    }
    if !changes.is_empty() {
        apply(
            root,
            before.as_deref(),
            toml::to_string(&manifest)?.as_bytes(),
            changes,
        )?;
    }
    Ok(updated)
}

pub fn remove(root: &Path, name: &str) -> Result<()> {
    let (mut manifest, before) = Manifest::read(root)?;
    let pin = manifest
        .packs
        .remove(name)
        .with_context(|| format!("{name} is not an imported pack"))?;
    if !manifest.packs.values().any(|p| p.source == pin.source) {
        manifest.sources.remove(&pin.source);
    }
    let mut changes = vec![];
    if directories(root)?.iter().any(|n| n == name) {
        changes.push(Change {
            name: name.into(),
            before: Some(read_pack(&root.join("gnosis").join(name))?),
            after: None,
        });
    }
    apply(
        root,
        before.as_deref(),
        toml::to_string(&manifest)?.as_bytes(),
        changes,
    )
}

fn lint_files(files: &Files) -> Vec<Diagnostic> {
    let mut paths = BTreeSet::new();
    for path in files.keys() {
        paths.insert(path.as_str());
        for (i, _) in path.match_indices('/') {
            paths.insert(&path[..i]);
        }
    }
    let markdown = files
        .iter()
        .filter(|(p, _)| p.ends_with(".md"))
        .map(|(p, b)| (p.as_str(), b.as_slice()));
    gnosis_core::lint(files.get("index.md").map(Vec::as_slice), markdown, |p| {
        p.is_empty() || paths.contains(p)
    })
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
        let files = read_pack(&dir)?;
        count += files.keys().filter(|p| p.ends_with(".md")).count();
        for mut d in lint_files(&files) {
            d.path.insert_str(0, &prefix);
            diagnostics.push(d);
        }
    }
    Ok((count, diagnostics))
}

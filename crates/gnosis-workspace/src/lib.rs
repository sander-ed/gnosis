//! Native workspace operations. Knowledge is always materialized as plain files.
mod analysis;
mod author;
mod cache;
mod lint;
mod manifest;
mod storage;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use gnosis_core::{PackInfo, Severity, inspect_index, render_index};
use gnosis_git::{Snapshot, Store};

pub use analysis::{Coverage, DraftCheck, Finding, analyze, apply_draft, check_draft};
pub use author::{Page, add_concept, show};
pub use lint::{lint, lint_packs};
pub use manifest::Source;
use manifest::{Manifest, validate_name};
pub use storage::recover;
use storage::{Change, apply, read_pack};

type Files = BTreeMap<String, Vec<u8>>;

#[derive(serde::Serialize)]
pub struct Pack {
    pub name: String,
    pub info: PackInfo,
    pub source: Option<Source>,
    pub revision: Option<String>,
}

fn directories(root: &Path) -> Result<BTreeSet<String>> {
    let packs = root.join("gnosis");
    if !packs.try_exists()? {
        return Ok(BTreeSet::new());
    }
    ensure!(
        packs.symlink_metadata()?.is_dir(),
        "gnosis must be a regular directory"
    );
    let mut names = BTreeSet::new();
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
            names.insert(name);
        }
    }
    Ok(names)
}

fn check_destination(root: &Path, installed: &BTreeSet<String>, name: &str) -> Result<()> {
    validate_name(name)?;
    ensure!(!installed.contains(name), "pack {name} already exists");
    ensure!(
        !root.join("gnosis").join(name).try_exists()?,
        "destination already exists for {name}"
    );
    Ok(())
}

pub fn create(root: &Path, name: &str, owner: &str, description: &str) -> Result<()> {
    let (manifest, before) = Manifest::read(root)?;
    check_destination(root, &directories(root)?, name)?;
    ensure!(
        !manifest.packs.contains_key(name),
        "{name} is an import; run gnosis sync"
    );
    let index = render_index(name, owner, description)?;
    let files = BTreeMap::from([("index.md".into(), index.into_bytes())]);
    apply(
        root,
        before.as_deref(),
        before.as_deref().unwrap_or(b"[sources]\n\n[packs]\n"),
        vec![Change {
            name: name.into(),
            before: None,
            after: Some(files),
        }],
    )
}

fn selected_packs(
    root: &Path,
    manifest: &Manifest,
    selected: &[String],
) -> Result<BTreeSet<String>> {
    let mut installed = directories(root)?;
    for name in selected {
        ensure!(installed.contains(name), "pack {name} not found");
    }
    if !selected.is_empty() {
        installed.retain(|name| selected.contains(name));
    }
    for name in manifest.packs.keys() {
        if selected.is_empty() || selected.contains(name) {
            ensure!(
                installed.contains(name),
                "import {name} missing; run `gnosis sync`"
            );
        }
    }
    Ok(installed)
}

pub fn list(root: &Path) -> Result<Vec<Pack>> {
    let (manifest, _) = Manifest::read(root)?;
    selected_packs(root, &manifest, &[])?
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
            let info = inspect_index(&lint::read_markdown(&index)?)
                .with_context(|| format!("invalid index for {name}"))?;
            Ok(Pack {
                source: manifest.origin(&name).cloned(),
                revision: manifest.packs.get(&name).map(|p| p.revision.clone()),
                name,
                info,
            })
        })
        .collect()
}

#[derive(Default)]
struct Sources {
    git: Store,
    manifests: BTreeMap<Source, Manifest>,
}

impl Sources {
    fn open(&mut self, git: &str, branch: Option<&str>) -> Result<(&Snapshot, &Manifest)> {
        let repo = self.git.fetch(git, branch)?;
        let origin = Source {
            git: git.into(),
            branch: repo.branch.clone(),
        };
        let manifest = match self.manifests.entry(origin) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let manifest = repo
                    .manifest()?
                    .as_deref()
                    .map(Manifest::parse)
                    .transpose()?
                    .unwrap_or_default();
                entry.insert(manifest)
            }
        };
        Ok((repo, manifest))
    }
}

fn origin(store: &mut Sources, name: &str, mut source: Source) -> Result<Source> {
    let mut visited = BTreeSet::new();
    loop {
        ensure!(visited.insert(source.clone()), "origin cycle for {name}");
        ensure!(visited.len() <= 16, "too many origin redirects for {name}");
        let (_, manifest) = store
            .open(&source.git, Some(&source.branch))
            .with_context(|| format!("cannot access origin {} for {name}", source.git))?;
        if let Some(next) = manifest.origin(name) {
            ensure!(
                Path::new(&source.git).is_absolute() || !Path::new(&next.git).is_absolute(),
                "remote {name} cannot redirect to a local repository"
            );
            source = next.clone();
            continue;
        }
        return Ok(source);
    }
}

fn resolve(store: &mut Sources, name: &str, source: Source) -> Result<(Source, String, Files)> {
    let source = origin(store, name, source)?;
    let (repo, _) = store.open(&source.git, Some(&source.branch))?;
    let files = repo.pack(name)?;
    inspect_index(files.get("index.md").context("pack has no root index.md")?)
        .with_context(|| format!("invalid owner or metadata for {name}"))?;
    if let Some(error) = lint::check(&files)
        .into_iter()
        .find(|d| d.severity == Severity::Error)
    {
        bail!("{name}/{}: {}", error.path, error.message);
    }
    Ok((source, repo.revision.clone(), files))
}

/// Selection runs before any project writes. A cancelled picker returns an empty list.
pub fn add(
    root: &Path,
    repository: &str,
    branch: Option<&str>,
    requested: Vec<String>,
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
    let mut store = Sources::default();
    let (repo, _) = store.open(&git, branch)?;
    let source = Source {
        git,
        branch: repo.branch.clone(),
    };
    let indexes = repo.indexes()?;
    ensure!(!indexes.is_empty(), "no packs in this repository");
    let selected = if requested.is_empty() {
        let mut offers = Vec::new();
        for (name, local) in &indexes {
            validate_name(name)?;
            let owner = origin(&mut store, name, source.clone())?;
            let (repo, _) = store.open(&owner.git, Some(&owner.branch))?;
            let info = if owner == source {
                inspect_index(local)
            } else {
                inspect_index(&repo.index(name)?)
            }
            .with_context(|| format!("invalid index for {name}"))?;
            offers.push(Pack {
                source: Some(owner),
                revision: Some(repo.revision.clone()),
                name: name.clone(),
                info,
            });
        }
        select(&offers)?
    } else {
        requested
    };
    if selected.is_empty() {
        return Ok(selected);
    }
    let installed = directories(root)?;
    let mut changes = vec![];
    for name in &selected {
        ensure!(indexes.contains_key(name), "unknown pack {name}");
        check_destination(root, &installed, name)?;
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
        &manifest.render(before.as_deref())?,
        changes,
    )?;
    Ok(selected)
}

pub fn sync(root: &Path) -> Result<Vec<String>> {
    synchronize(root, false)
}

pub fn preview_sync(root: &Path) -> Result<Vec<String>> {
    synchronize(root, true)
}

fn synchronize(root: &Path, preview: bool) -> Result<Vec<String>> {
    let (mut manifest, before) = Manifest::read(root)?;
    let mut store = Sources::default();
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
    if !preview && !changes.is_empty() {
        apply(
            root,
            before.as_deref(),
            &manifest.render(before.as_deref())?,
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
    if directories(root)?.contains(name) {
        changes.push(Change {
            name: name.into(),
            before: Some(read_pack(&root.join("gnosis").join(name))?),
            after: None,
        });
    }
    apply(
        root,
        before.as_deref(),
        &manifest.render(before.as_deref())?,
        changes,
    )
}

//! Native workspace operations. Knowledge is always materialized as plain files.
mod analysis;
mod author;
mod cache;
mod dependencies;
mod lint;
mod manifest;
mod storage;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use gnosis_core::{PackInfo, Severity, inspect_index, render_index};
use gnosis_git::{Snapshot, Store};

pub use analysis::{
    Coverage, DEFAULT_LIMIT, DraftCheck, Finding, Selection, analyze, apply_draft, check_draft,
};
pub use author::{Page, add_concept, show};
pub use lint::{lint, lint_packs};
pub use manifest::Source;
use manifest::{Manifest, valid_name, validate_name};
pub use storage::recover;
use storage::{Change, apply, read_pack};

type Files = BTreeMap<String, Vec<u8>>;

#[derive(serde::Serialize)]
pub struct Pack {
    pub name: String,
    pub info: PackInfo,
    pub source: Option<Source>,
    pub revision: Option<String>,
    /// Why the pack is unusable. Its `info` is then empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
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

/// The workspace whose `gnosis/` contains `root`, which would read a nested
/// workspace as pack data.
fn enclosing(root: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    root.ancestors().find_map(|dir| {
        let parent = dir.parent()?;
        let pack = root.strip_prefix(dir).ok()?.components().next();
        (dir.file_name()? == "gnosis"
            && (parent.join("gnosis.toml").is_file()
                || pack.is_some_and(|pack| dir.join(pack).join("index.md").is_file())))
        .then(|| parent.to_owned())
    })
}

pub fn create(root: &Path, name: &str, owner: &str, description: &str) -> Result<()> {
    if let Some(outer) = enclosing(root) {
        bail!(
            "this directory is inside the workspace {}; run `gnosis create` there instead",
            outer.display()
        );
    }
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

/// Unusable packs are listed with their error, since lint explains them and
/// the other packs must stay usable.
pub fn list(root: &Path) -> Result<Vec<Pack>> {
    let (manifest, _) = Manifest::read(root)?;
    Ok(selected_packs(root, &manifest, &[])?
        .into_iter()
        .map(|name| {
            let (info, error) = match pack_info(&root.join("gnosis").join(&name)) {
                Ok(info) => (info, None),
                Err(error) => {
                    let empty = PackInfo {
                        owner: String::new(),
                        title: String::new(),
                        description: String::new(),
                    };
                    (empty, Some(format!("{error:#}")))
                }
            };
            Pack {
                source: manifest.origin(&name).cloned(),
                revision: manifest.packs.get(&name).map(|p| p.revision.clone()),
                name,
                info,
                error,
            }
        })
        .collect())
}

fn pack_info(dir: &Path) -> Result<PackInfo> {
    let index = dir.join("index.md");
    let meta = index.symlink_metadata().context("missing index.md")?;
    ensure!(
        meta.is_file() && meta.len() <= 16 * 1024 * 1024,
        "index.md must be a regular file up to 16 MiB"
    );
    inspect_index(&lint::read_markdown(&index)?)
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

fn resolve(store: &mut Sources, name: &str, source: &Source) -> Result<(String, Files)> {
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
    Ok((repo.revision.clone(), files))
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
        // Without a host separator or user this can only be a path.
        ensure!(
            !repository.starts_with('.') && repository.contains([':', '@']),
            "local repository directory does not exist: {}",
            local.display()
        );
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
        // One broken pack in someone else's repository must not hide the
        // rest; it is offered with its error and can't be chosen.
        let mut offers = Vec::new();
        let invalid = |name: &String, error: anyhow::Error| Pack {
            name: name.clone(),
            info: PackInfo {
                owner: String::new(),
                title: String::new(),
                description: String::new(),
            },
            source: None,
            revision: None,
            error: Some(format!("{error:#}")),
        };
        for (name, local) in &indexes {
            if let Err(error) = validate_name(name) {
                offers.push(invalid(name, error));
                continue;
            }
            let owner = match origin(&mut store, name, source.clone()) {
                Err(error) if error.is::<gnosis_git::AccessDenied>() => continue,
                result => result?,
            };
            let (repo, _) = store.open(&owner.git, Some(&owner.branch))?;
            let info = if owner == source {
                inspect_index(local)
            } else {
                repo.index(name).and_then(|index| inspect_index(&index))
            };
            match info {
                Ok(info) => offers.push(Pack {
                    source: Some(owner),
                    revision: Some(repo.revision.clone()),
                    name: name.clone(),
                    info,
                    error: None,
                }),
                Err(error) => offers.push(invalid(name, error)),
            }
        }
        select(&offers)?
    } else {
        requested
    };
    if selected.is_empty() {
        return Ok(selected);
    }
    let installed = directories(root)?;
    for name in &selected {
        ensure!(indexes.contains_key(name), "unknown pack {name}");
        check_destination(root, &installed, name)?;
        ensure!(
            !manifest.packs.contains_key(name),
            "already tracking {name}; run gnosis sync"
        );
    }
    let roots = selected
        .into_iter()
        .map(|name| (name, source.clone()))
        .collect();
    let changes = dependencies::plan(
        root,
        &mut store,
        &mut manifest,
        roots,
        BTreeMap::new(),
        false,
    )?;
    let added = changes.iter().map(|change| change.name.clone()).collect();
    apply(
        root,
        before.as_deref(),
        &manifest.render(before.as_deref())?,
        changes,
    )?;
    Ok(added)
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
    let roots = manifest
        .packs
        .iter()
        .filter(|(_, pin)| !pin.indirect)
        .map(|(name, pin)| (name.clone(), manifest.sources[&pin.source].clone()))
        .collect();
    // Dependencies that local packs link to stay, even without an import using them.
    let kept = dependencies::linked_from_local(root, &manifest)?
        .into_keys()
        .filter_map(|name| Some((name.clone(), manifest.origin(&name)?.clone())))
        .collect();
    let changes = dependencies::plan(root, &mut store, &mut manifest, roots, kept, true)?;
    let updated = changes.iter().map(|change| change.name.clone()).collect();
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

/// Returns the dependencies removed along with `name`.
pub fn remove(root: &Path, name: &str) -> Result<Vec<String>> {
    let (mut manifest, before) = Manifest::read(root)?;
    let changes = dependencies::removals(root, &mut manifest, name)?;
    let removed = changes
        .iter()
        .map(|change| change.name.clone())
        .filter(|pack| pack != name)
        .collect();
    apply(
        root,
        before.as_deref(),
        &manifest.render(before.as_deref())?,
        changes,
    )?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=T", "-c", "user.email=t@example.test"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn the_picker_marks_invalid_packs_in_the_source() -> Result<()> {
        let source = tempfile::tempdir()?;
        let src = source.path();
        git(src, &["init", "-q", "-b", "main"]);
        for (name, index) in [
            ("good", "---\ntitle: good\nx-gnosis-owner: T\n---\n# good\n"),
            ("noowner", "---\ntitle: x\n---\n# x\n"),
            ("Bad_Name", "---\nx-gnosis-owner: T\n---\n# b\n"),
        ] {
            fs::create_dir_all(src.join("gnosis").join(name))?;
            fs::write(src.join("gnosis").join(name).join("index.md"), index)?;
        }
        git(src, &["add", "-A"]);
        git(src, &["commit", "-qm", "packs"]);
        let project = tempfile::tempdir()?;
        let mut offered = vec![];
        let added = add(
            project.path(),
            src.to_str().unwrap(),
            None,
            vec![],
            |offers| {
                offered = offers
                    .iter()
                    .map(|p| (p.name.clone(), p.error.is_some()))
                    .collect();
                Ok(vec![])
            },
        )?;
        assert!(added.is_empty());
        // Invalid packs are offered with their error so the picker can say why.
        assert_eq!(
            offered,
            [
                ("Bad_Name".into(), true),
                ("good".into(), false),
                ("noowner".into(), true)
            ]
        );
        Ok(())
    }
}

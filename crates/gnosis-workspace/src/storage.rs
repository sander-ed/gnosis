use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use unicode_normalization::UnicodeNormalization;

const FILE_LIMIT: usize = 16 * 1024 * 1024;
const PACK_LIMIT: usize = 256 * 1024 * 1024;
const STAGE: &str = ".gnosis-stage";
const MANIFEST: &str = "gnosis.toml";

type Files = BTreeMap<String, Vec<u8>>;

pub(crate) struct Change {
    pub name: String,
    pub before: Option<Files>,
    pub after: Option<Files>,
}

fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot inspect {}", path.display())),
    }
}

fn directory(path: &Path) -> Result<bool> {
    let Some(meta) = metadata(path)? else {
        return Ok(false);
    };
    ensure!(meta.is_dir(), "expected a directory, not a symlink or file: {}", path.display());
    Ok(true)
}

fn key(name: &str) -> String {
    name.trim_end_matches([' ', '.']).nfc().flat_map(char::to_uppercase).collect()
}

fn component(name: &str) -> Result<()> {
    let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
    ensure!(
        !name.is_empty()
            && !name.ends_with([' ', '.'])
            && !name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            && !name.chars().any(char::is_control)
            && !name.eq_ignore_ascii_case(".git")
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !(matches!(stem.get(..3), Some("COM" | "LPT"))
                && matches!(stem.get(3..), Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"))),
        "unsafe path component {name:?}"
    );
    Ok(())
}

fn read_file(path: &Path, meta: &Metadata, limit: usize) -> Result<Vec<u8>> {
    ensure!(meta.is_file(), "not a regular file: {}", path.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(meta.permissions().mode() & 0o111 == 0, "executable file: {}", path.display());
    }
    ensure!(meta.len() <= limit as u64, "size limit exceeded: {}", path.display());
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?.take(meta.len() + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == meta.len(), "file changed: {}", path.display());
    Ok(bytes)
}

pub(crate) fn read_pack(dir: &Path) -> Result<Files> {
    ensure!(directory(dir)?, "missing pack: {}", dir.display());
    let mut files = Files::new();
    let mut remaining = PACK_LIMIT;
    let mut pending = vec![(dir.to_owned(), String::new())];
    while let Some((folder, prefix)) = pending.pop() {
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| anyhow::anyhow!("non-UTF-8 path in {}", folder.display()))?;
            component(&name)?;
            ensure!(names.insert(key(&name)), "ambiguous path: {prefix}{name}");
            let path = entry.path();
            let meta = path.symlink_metadata()?;
            if meta.is_dir() {
                pending.push((path, format!("{prefix}{name}/")));
            } else {
                let bytes = read_file(&path, &meta, FILE_LIMIT.min(remaining))?;
                remaining -= bytes.len();
                files.insert(format!("{prefix}{name}"), bytes);
            }
        }
        // A file-only snapshot cannot preserve an empty nested directory.
        ensure!(prefix.is_empty() || !names.is_empty(), "empty directory: {}", folder.display());
    }
    Ok(files)
}

fn validate(files: &Files) -> Result<()> {
    let mut paths = BTreeMap::new();
    let mut remaining = PACK_LIMIT;
    for (path, bytes) in files {
        ensure!(bytes.len() <= FILE_LIMIT.min(remaining), "size limit exceeded: {path}");
        remaining -= bytes.len();
        for name in path.split('/') {
            component(name)?;
        }
        for end in path.match_indices('/').map(|(i, _)| i).chain([path.len()]) {
            let prefix = &path[..end];
            ensure!(end == path.len() || !files.contains_key(prefix), "file blocks directory: {prefix}");
            if let Some(other) = paths.insert(key(prefix), prefix) {
                ensure!(other == prefix, "ambiguous paths: {prefix} and {other}");
            }
        }
    }
    Ok(())
}

fn check_names(dir: &Path, targets: &BTreeMap<String, &str>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        if let Ok(name) = entry?.file_name().into_string()
            && let Some(target) = targets.get(&key(&name))
        {
            ensure!(name == *target, "path collision: {name} and {target}");
        }
    }
    Ok(())
}

fn check_manifest(path: &Path, expected: Option<&[u8]>) -> Result<()> {
    let actual = metadata(path)?.map(|meta| read_file(path, &meta, FILE_LIMIT)).transpose()?;
    ensure!(actual.as_deref() == expected, "gnosis.toml changed; retry the operation");
    Ok(())
}

fn check_pack(path: &Path, expected: Option<&Files>) -> Result<()> {
    let actual = directory(path)?.then(|| read_pack(path)).transpose()?;
    ensure!(actual.as_ref() == expected, "pack changed or destination occupied: {}", path.display());
    Ok(())
}

fn stage_pack(dir: &Path, files: &Files) -> Result<()> {
    fs::create_dir(dir)?;
    for (name, bytes) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().context("missing parent")?)?;
        File::create_new(path)?.write_all(bytes)?;
    }
    Ok(())
}

fn move_to(from: &Path, to: &Path) -> Result<()> {
    ensure!(metadata(to)?.is_none(), "destination occupied: {}", to.display());
    fs::rename(from, to).with_context(|| format!("cannot move {} to {}", from.display(), to.display()))
}

struct Undo<'a> {
    from: PathBuf,
    to: PathBuf,
    installed: Option<&'a Files>,
}

fn rollback(undo: Vec<Undo<'_>>, created: bool, packs: &Path) -> Result<()> {
    for step in undo.into_iter().rev() {
        if step.installed.is_some() {
            check_pack(&step.from, step.installed)?;
        }
        move_to(&step.from, &step.to)?;
    }
    if created {
        fs::remove_dir(packs)?;
    }
    Ok(())
}

pub(crate) fn apply(
    root: &Path,
    manifest_before: Option<&[u8]>,
    manifest_after: &[u8],
    changes: Vec<Change>,
) -> Result<()> {
    let stage = root.join(STAGE);
    let packs = root.join("gnosis");
    let manifest = root.join(MANIFEST);
    let manifest_changed = manifest_before != Some(manifest_after);
    ensure!(manifest_after.len() <= FILE_LIMIT, "gnosis.toml exceeds 16 MiB");
    let mut targets = BTreeMap::new();
    for change in &changes {
        component(&change.name)?;
        ensure!(targets.insert(key(&change.name), change.name.as_str()).is_none(), "duplicate destination: {}", change.name);
        if let Some(files) = &change.after {
            validate(files)?;
        }
    }

    let check = || -> Result<bool> {
        ensure!(directory(root)?, "workspace not found: {}", root.display());
        check_names(root, &BTreeMap::from([(key("gnosis"), "gnosis"), (key(MANIFEST), MANIFEST), (key(STAGE), STAGE)]))?;
        check_manifest(&manifest, manifest_before)?;
        let exists = directory(&packs)?;
        if exists {
            check_names(&packs, &targets)?;
        }
        for change in &changes {
            check_pack(&packs.join(&change.name), change.before.as_ref())?;
        }
        Ok(exists)
    };
    let busy = || format!("operation in progress or interrupted; inspect {} before retrying", stage.display());
    ensure!(directory(root)?, "workspace not found: {}", root.display());
    ensure!(metadata(&stage)?.is_none(), "{}", busy());
    check()?;
    if !manifest_changed && changes.iter().all(|c| c.before == c.after) {
        return Ok(());
    }

    // Exclusive mkdir is both our lock and the recovery location. Never clean up
    // a directory we didn't create, or let a destructor discard failed backups.
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&stage).with_context(busy)?;
    let old = stage.join("old");
    let new = stage.join("new");
    let mut undo = Vec::new();
    let mut created = false;
    let result = (|| -> Result<()> {
        fs::create_dir(&new)?;
        fs::create_dir(&old)?;
        if manifest_changed {
            File::create_new(new.join(MANIFEST))?.write_all(manifest_after)?;
        }
        for change in changes.iter().filter(|c| c.before != c.after) {
            if let Some(files) = &change.after {
                stage_pack(&new.join(&change.name), files)?;
            }
        }
        if !check()? && changes.iter().any(|c| c.after.is_some()) {
            fs::create_dir(&packs)?;
            created = true;
        }
        for change in changes.iter().filter(|c| c.before != c.after) {
            let live = packs.join(&change.name);
            if change.before.is_some() {
                let backup = old.join(&change.name);
                move_to(&live, &backup)?;
                undo.push(Undo { from: backup.clone(), to: live.clone(), installed: None });
                check_pack(&backup, change.before.as_ref())?;
            }
            if let Some(files) = &change.after {
                let staged = new.join(&change.name);
                move_to(&staged, &live)?;
                undo.push(Undo { from: live, to: staged, installed: Some(files) });
            }
        }
        check_manifest(&manifest, manifest_before)?;
        if manifest_changed {
            if manifest_before.is_some() {
                let backup = old.join(MANIFEST);
                move_to(&manifest, &backup)?;
                undo.push(Undo { from: backup.clone(), to: manifest.clone(), installed: None });
                check_manifest(&backup, manifest_before)?;
            }
            move_to(&new.join(MANIFEST), &manifest)?;
        }
        Ok(())
    })();
    if let Err(error) = &result
        && let Err(recovery) = rollback(undo, created, &packs)
    {
        bail!("{error:#}; rollback failed: {recovery:#}; recovery data retained at {}", stage.display());
    }
    fs::remove_dir_all(&stage).with_context(|| format!("cannot clean up {}; transaction result: {result:?}", stage.display()))?;
    result
}

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use unicode_normalization::UnicodeNormalization;

mod recovery;
pub use recovery::recover;
use recovery::{Digest, Plan, pack_digest};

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

pub(super) fn ensure_idle(root: &Path) -> Result<()> {
    let stage = root.join(STAGE);
    ensure!(
        metadata(&stage)?.is_none(),
        "operation in progress or interrupted; run `gnosis recover` when idle or inspect {}",
        stage.display()
    );
    Ok(())
}

fn directory(path: &Path) -> Result<bool> {
    let Some(meta) = metadata(path)? else {
        return Ok(false);
    };
    ensure!(
        meta.is_dir(),
        "expected a directory, not a symlink or file: {}",
        path.display()
    );
    Ok(true)
}

fn key(name: &str) -> String {
    name.trim_end_matches([' ', '.'])
        .nfc()
        .flat_map(char::to_uppercase)
        .collect()
}

fn component(name: &str) -> Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    ensure!(
        !name.is_empty()
            && !name.ends_with([' ', '.'])
            && !name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            && !name.chars().any(char::is_control)
            && !name.eq_ignore_ascii_case(".git")
            && !name.eq_ignore_ascii_case("git~1")
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !matches!(
                stem.as_bytes(),
                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
            ),
        "unsafe path component {name:?}"
    );
    Ok(())
}

fn read_file(path: &Path, meta: &Metadata, limit: usize) -> Result<Vec<u8>> {
    ensure!(meta.is_file(), "not a regular file: {}", path.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o111 == 0,
            "executable file: {}",
            path.display()
        );
    }
    ensure!(
        meta.len() <= limit as u64,
        "size limit exceeded: {}",
        path.display()
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?
        .take(meta.len() + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == meta.len(),
        "file changed: {}",
        path.display()
    );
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
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF-8 path in {}", folder.display()))?;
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
        ensure!(
            prefix.is_empty() || !names.is_empty(),
            "empty directory: {}",
            folder.display()
        );
    }
    Ok(files)
}

fn validate(files: &Files) -> Result<()> {
    let mut paths = BTreeMap::new();
    let mut remaining = PACK_LIMIT;
    for (path, bytes) in files {
        ensure!(
            bytes.len() <= FILE_LIMIT.min(remaining),
            "size limit exceeded: {path}"
        );
        remaining -= bytes.len();
        for name in path.split('/') {
            component(name)?;
        }
        for end in path.match_indices('/').map(|(i, _)| i).chain([path.len()]) {
            let prefix = &path[..end];
            ensure!(
                end == path.len() || !files.contains_key(prefix),
                "file blocks directory: {prefix}"
            );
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

fn check_root(root: &Path) -> Result<()> {
    ensure!(directory(root)?, "workspace not found: {}", root.display());
    check_names(
        root,
        &BTreeMap::from([
            (key("gnosis"), "gnosis"),
            (key(MANIFEST), MANIFEST),
            (key(STAGE), STAGE),
        ]),
    )
}

fn check_manifest(path: &Path, expected: Option<&[u8]>) -> Result<()> {
    let actual = metadata(path)?
        .map(|meta| read_file(path, &meta, FILE_LIMIT))
        .transpose()?;
    ensure!(
        actual.as_deref() == expected,
        "gnosis.toml changed; retry the operation"
    );
    Ok(())
}

fn check_pack(path: &Path, expected: Option<&Files>) -> Result<()> {
    match expected {
        Some(files) => ensure!(
            &read_pack(path)? == files,
            "pack changed: {}",
            path.display()
        ),
        None => ensure!(
            metadata(path)?.is_none(),
            "destination occupied: {}",
            path.display()
        ),
    }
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
    ensure!(
        metadata(to)?.is_none(),
        "destination occupied: {}",
        to.display()
    );
    fs::rename(from, to)
        .with_context(|| format!("cannot move {} to {}", from.display(), to.display()))
}

struct Undo {
    from: PathBuf,
    to: PathBuf,
    installed: Option<Digest>,
}

fn rollback(undo: Vec<Undo>, created: bool, packs: &Path) -> Result<()> {
    let mut result = Ok(());
    for step in undo.into_iter().rev() {
        let restored = (|| {
            if let Some(expected) = step.installed {
                ensure!(
                    pack_digest(&read_pack(&step.from)?) == expected,
                    "pack changed: {}",
                    step.from.display()
                );
            }
            move_to(&step.from, &step.to)
        })();
        result = result.and(restored);
    }
    if created && result.is_ok() {
        fs::remove_dir(packs)?;
    }
    result
}

/// Staging failed before anything live moved, so remove exactly what this
/// transaction staged. Anything else fails the cleanup and keeps the stage.
fn abandon(stage: &Path, journal: Option<File>, changes: &[Change]) -> Result<()> {
    let gone = |result: std::io::Result<()>| match result {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    let new = stage.join("new");
    for change in changes.iter().filter(|c| c.before != c.after) {
        let Some(files) = &change.after else {
            continue;
        };
        let dir = new.join(&change.name);
        let mut dirs = BTreeSet::new();
        // Some files were never written. Removing a directory checks that
        // nothing else remains, so these removals may fail.
        for name in files.keys() {
            let _ = fs::remove_file(dir.join(name));
            dirs.extend(
                Path::new(name)
                    .ancestors()
                    .skip(1)
                    .filter(|p| !p.as_os_str().is_empty()),
            );
        }
        for sub in dirs.into_iter().rev() {
            let _ = fs::remove_dir(dir.join(sub));
        }
        gone(fs::remove_dir(dir))?;
    }
    gone(fs::remove_file(stage.join("new-gnosis.toml")))?;
    gone(fs::remove_dir(new))?;
    gone(fs::remove_dir(stage.join("old")))?;
    // Without the lock, the journal is not ours to delete.
    if journal.is_some() {
        fs::remove_file(stage.join(recovery::JOURNAL))?;
    }
    drop(journal);
    fs::remove_dir(stage)?;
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
    ensure!(
        manifest_after.len() <= FILE_LIMIT,
        "gnosis.toml exceeds 16 MiB"
    );
    let mut targets = BTreeMap::new();
    for change in &changes {
        crate::validate_name(&change.name)?;
        component(&change.name)?;
        ensure!(
            targets
                .insert(key(&change.name), change.name.as_str())
                .is_none(),
            "duplicate destination: {}",
            change.name
        );
        if let Some(files) = &change.after {
            validate(files)?;
        }
    }

    let check = || -> Result<bool> {
        check_root(root)?;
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
    ensure!(directory(root)?, "workspace not found: {}", root.display());
    ensure_idle(root)?;
    let had_packs = check()?;
    if !manifest_changed && changes.iter().all(|c| c.before == c.after) {
        return Ok(());
    }

    let plan = Plan::new(had_packs, manifest_before, manifest_after, &changes);
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&stage)
        .with_context(|| format!("cannot acquire transaction lock: {}", stage.display()))?;
    let old = stage.join("old");
    let new = stage.join("new");
    let next_manifest = stage.join("new-gnosis.toml");
    let mut journal = None;
    let staged = (|| -> Result<()> {
        let lock = journal.insert(Plan::begin(root)?);
        fs::create_dir(&new)?;
        fs::create_dir(&old)?;
        if manifest_changed {
            File::create_new(&next_manifest)?.write_all(manifest_after)?;
        }
        for change in changes.iter().filter(|c| c.before != c.after) {
            if let Some(files) = &change.after {
                stage_pack(&new.join(&change.name), files)?;
            }
        }
        plan.record(root, lock)
    })();
    if let Err(error) = staged {
        return Err(match abandon(&stage, journal, &changes) {
            Ok(()) => error,
            Err(cleanup) => error.context(format!(
                "staging failed before any swaps; cleanup failed ({cleanup:#}); \
                 incomplete data retained at {}",
                stage.display()
            )),
        });
    }
    let lock = journal.expect("staging holds the lock");

    let mut undo = Vec::new();
    let mut created = false;
    let result = (|| -> Result<()> {
        ensure!(check()? == had_packs, "gnosis directory changed");
        if !had_packs && changes.iter().any(|c| c.after.is_some()) {
            fs::create_dir(&packs)?;
            created = true;
        }
        for change in changes.iter().filter(|c| c.before != c.after) {
            let live = packs.join(&change.name);
            if change.before.is_some() {
                let backup = old.join(&change.name);
                move_to(&live, &backup)?;
                undo.push(Undo {
                    from: backup.clone(),
                    to: live.clone(),
                    installed: None,
                });
                check_pack(&backup, change.before.as_ref())?;
            }
            if let Some(files) = &change.after {
                let staged = new.join(&change.name);
                move_to(&staged, &live)?;
                undo.push(Undo {
                    from: live,
                    to: staged,
                    installed: Some(pack_digest(files)),
                });
            }
        }
        check_manifest(&manifest, manifest_before)?;
        if manifest_changed {
            if manifest_before.is_some() {
                let backup = stage.join("old-gnosis.toml");
                move_to(&manifest, &backup)?;
                undo.push(Undo {
                    from: backup.clone(),
                    to: manifest.clone(),
                    installed: None,
                });
                check_manifest(&backup, manifest_before)?;
            }
            move_to(&next_manifest, &manifest)?;
        }
        Ok(())
    })();
    if let Err(error) = &result
        && let Err(recovery) = rollback(undo, created, &packs)
    {
        bail!(
            "{error:#}; rollback failed: {recovery:#}; recovery data retained at {}",
            stage.display()
        );
    }
    Plan::finish(root, lock, Some((&plan, result.is_ok()))).with_context(|| {
        format!(
            "cannot clean up {}; transaction result: {result:?}",
            stage.display()
        )
    })?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_round_trips_hidden_and_binary_assets_without_touching_siblings() -> Result<()> {
        let root = tempfile::tempdir_in(".")?;
        let root = root.path();
        let dir = root.join("gnosis/økonomi");
        let sibling = root.join("gnosis/local");
        fs::create_dir_all(&sibling)?;
        fs::write(sibling.join("draft"), b"mine")?;
        let files = Files::from([
            ("index.md".into(), b"index".to_vec()),
            ("assets/.data".into(), vec![0, 255]),
        ]);
        let change = |before, after| Change {
            name: "økonomi".into(),
            before,
            after,
        };
        apply(root, None, b"v1", vec![change(None, Some(files.clone()))])?;
        assert_eq!(read_pack(&dir)?, files);
        fs::write(dir.join("extra"), b"local edit")?;
        assert!(apply(root, Some(b"v1"), b"v2", vec![change(Some(files), None)]).is_err());
        assert_eq!(fs::read(root.join(MANIFEST))?, b"v1");
        apply(
            root,
            Some(b"v1"),
            b"v2",
            vec![change(Some(read_pack(&dir)?), None)],
        )?;
        assert!(!dir.exists() && !root.join(STAGE).exists());
        assert_eq!(fs::read(sibling.join("draft"))?, b"mine");
        Ok(())
    }

    #[test]
    fn collisions_stale_manifest_and_foreign_lock_leave_workspace_untouched() -> Result<()> {
        let root = tempfile::tempdir_in(".")?;
        let root = root.path();
        let files = Files::from([("A/x".into(), vec![]), ("a/y".into(), vec![])]);
        let change = Change {
            name: "pack".into(),
            before: None,
            after: Some(files),
        };
        assert!(apply(root, None, b"v1", vec![change]).is_err());
        assert!(fs::read_dir(root)?.next().is_none());
        fs::write(root.join(MANIFEST), b"changed")?;
        assert!(apply(root, Some(b"v1"), b"v2", vec![]).is_err());
        let stage = root.join(STAGE);
        fs::create_dir(&stage)?;
        fs::write(stage.join("backup"), b"keep")?;
        assert!(apply(root, Some(b"changed"), b"v2", vec![]).is_err());
        assert_eq!(fs::read(stage.join("backup"))?, b"keep");
        assert_eq!(fs::read(root.join(MANIFEST))?, b"changed");
        Ok(())
    }

    #[test]
    fn staging_errors_remove_the_stage_and_keep_the_workspace_usable() -> Result<()> {
        let root = tempfile::tempdir_in(".")?;
        let root = root.path();
        let change = |files| Change {
            name: "risk".into(),
            before: None,
            after: Some(files),
        };
        let mut files = Files::from([
            ("assets/deep/data".into(), vec![1]),
            ("index.md".into(), b"index".to_vec()),
        ]);
        // A valid pack path, but longer than file systems allow.
        files.insert("x".repeat(300), vec![]);
        let error = apply(root, None, b"v1", vec![change(files)]).unwrap_err();
        assert!(!format!("{error:#}").contains("retained"), "{error:#}");
        assert!(fs::read_dir(root)?.next().is_none());
        let files = Files::from([("index.md".into(), b"index".to_vec())]);
        apply(root, None, b"v1", vec![change(files.clone())])?;
        assert_eq!(read_pack(&root.join("gnosis/risk"))?, files);
        Ok(())
    }

    #[test]
    fn rollback_keeps_concurrent_edits_and_restores_independent_backups() -> Result<()> {
        let root = tempfile::tempdir_in(".")?;
        let dir = root.path();
        let live = dir.join("live");
        let backup = dir.join("backup");
        let files = Files::from([("index.md".into(), b"installed".to_vec())]);
        stage_pack(&live, &files)?;
        fs::write(live.join("index.md"), b"edited")?;
        fs::write(&backup, b"original")?;
        let undo = vec![
            Undo {
                from: backup,
                to: dir.join(MANIFEST),
                installed: None,
            },
            Undo {
                from: live.clone(),
                to: dir.join("staged"),
                installed: Some(pack_digest(&files)),
            },
        ];
        assert!(rollback(undo, false, dir).is_err());
        assert_eq!(fs::read(live.join("index.md"))?, b"edited");
        assert_eq!(fs::read(dir.join(MANIFEST))?, b"original");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_and_executables_are_not_pack_data() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir_in(".")?;
        let dir = root.path();
        symlink("missing", dir.join("gnosis"))?;
        assert!(read_pack(dir).is_err());
        assert!(apply(dir, None, b"v1", vec![]).is_err());
        fs::remove_file(dir.join("gnosis"))?;
        fs::write(dir.join("script"), b"")?;
        fs::set_permissions(dir.join("script"), fs::Permissions::from_mode(0o755))?;
        assert!(read_pack(dir).is_err());
        Ok(())
    }
}

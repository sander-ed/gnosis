use std::io::Seek;

use super::*;
use bincode::Options;
use serde::{Deserialize, Serialize};

pub(super) const JOURNAL: &str = "transaction-v1";
pub(super) type Digest = [u8; 32];

pub(super) fn pack_digest(files: &Files) -> Digest {
    let mut hash = blake3::Hasher::new();
    for (name, bytes) in files {
        for part in [name.as_bytes(), bytes.as_slice()] {
            hash.update(&(part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
    hash.finalize().into()
}

#[derive(PartialEq, Serialize, Deserialize)]
struct Entry {
    name: String,
    before: Option<Digest>,
    after: Option<Digest>,
}

impl Entry {
    fn paths(&self, root: &Path) -> [PathBuf; 3] {
        let stage = root.join(STAGE);
        if self.name == MANIFEST {
            [
                stage.join("old-gnosis.toml"),
                root.join(MANIFEST),
                stage.join("new-gnosis.toml"),
            ]
        } else {
            [
                stage.join("old").join(&self.name),
                root.join("gnosis").join(&self.name),
                stage.join("new").join(&self.name),
            ]
        }
    }

    fn digest(&self, path: &Path) -> Result<Option<Digest>> {
        let Some(meta) = metadata(path)? else {
            return Ok(None);
        };
        Ok(Some(if self.name == MANIFEST {
            blake3::hash(&read_file(path, &meta, FILE_LIMIT)?).into()
        } else {
            pack_digest(&read_pack(path)?)
        }))
    }

    fn discard(&self, path: &Path, expected: Digest) -> Result<()> {
        if self.name == MANIFEST {
            ensure!(
                self.digest(path)? == Some(expected),
                "staged manifest changed"
            );
            fs::remove_file(path)?;
        } else {
            let files = read_pack(path)?;
            ensure!(pack_digest(&files) == expected, "staged pack changed");
            // Unlisted files must survive, even if added during cleanup.
            let mut dirs = BTreeSet::new();
            for name in files.keys() {
                fs::remove_file(path.join(name))?;
                dirs.extend(
                    Path::new(name)
                        .ancestors()
                        .skip(1)
                        .filter(|p| !p.as_os_str().is_empty()),
                );
            }
            for dir in dirs.into_iter().rev() {
                fs::remove_dir(path.join(dir))?;
            }
            fs::remove_dir(path)?;
        }
        Ok(())
    }
}

#[derive(PartialEq, Serialize, Deserialize)]
pub(super) struct Plan {
    had_packs: bool,
    entries: Vec<Entry>,
}

fn checksum(root: &Path, body: &[u8]) -> Result<Digest> {
    let mut hash = blake3::Hasher::new();
    hash.update(JOURNAL.as_bytes());
    hash.update(root.canonicalize()?.as_os_str().as_encoded_bytes());
    hash.update(&[0]);
    hash.update(body);
    Ok(hash.finalize().into())
}

fn only(dir: &Path, allowed: &BTreeSet<&str>) -> Result<()> {
    ensure!(directory(dir)?, "missing directory: {}", dir.display());
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        ensure!(
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| allowed.contains(name)),
            "unexpected transaction data: {}",
            entry.path().display()
        );
    }
    Ok(())
}

impl Plan {
    pub(super) fn new(
        had_packs: bool,
        before: Option<&[u8]>,
        after: &[u8],
        changes: &[Change],
    ) -> Self {
        let mut entries: Vec<_> = changes
            .iter()
            .filter(|c| c.before != c.after)
            .map(|c| Entry {
                name: c.name.clone(),
                before: c.before.as_ref().map(pack_digest),
                after: c.after.as_ref().map(pack_digest),
            })
            .collect();
        entries.push(Entry {
            name: MANIFEST.into(),
            before: before.map(|bytes| blake3::hash(bytes).into()),
            after: Some(blake3::hash(after).into()),
        });
        Self { had_packs, entries }
    }

    pub(super) fn begin(root: &Path) -> Result<File> {
        let file = File::create_new(root.join(STAGE).join(JOURNAL))?;
        file.try_lock().context("cannot lock transaction")?;
        Ok(file)
    }

    // Publish the plan only after all staged files are complete, before swaps.
    pub(super) fn record(&self, root: &Path, file: &mut File) -> Result<()> {
        let body = bincode::options()
            .with_limit((FILE_LIMIT - 32) as u64)
            .serialize(self)?;
        file.write_all(&checksum(root, &body)?)?;
        file.write_all(&body)?;
        file.sync_all()?;
        Ok(())
    }

    fn inspect(&self, root: &Path) -> Result<(bool, Vec<Undo>, bool)> {
        let (manifest, changes) = self.entries.split_last().context("empty transaction")?;
        ensure!(
            manifest.name == MANIFEST
                && manifest.after.is_some()
                && (manifest.before != manifest.after || !changes.is_empty()),
            "invalid transaction manifest"
        );
        let mut targets = BTreeMap::new();
        for entry in changes {
            crate::validate_name(&entry.name)?;
            component(&entry.name)?;
            ensure!(
                entry.before != entry.after
                    && (self.had_packs || entry.before.is_none())
                    && targets
                        .insert(key(&entry.name), entry.name.as_str())
                        .is_none(),
                "invalid transaction pack: {}",
                entry.name
            );
        }
        let stage = root.join(STAGE);
        only(
            &stage,
            &BTreeSet::from([JOURNAL, "old", "new", "old-gnosis.toml", "new-gnosis.toml"]),
        )?;
        let names = targets.values().copied().collect();
        only(&stage.join("old"), &names)?;
        only(&stage.join("new"), &names)?;
        let packs = root.join("gnosis");
        let exists = directory(&packs)?;
        if self.had_packs {
            ensure!(exists, "gnosis directory disappeared");
            check_names(&packs, &targets)?;
        } else if exists {
            ensure!(!changes.is_empty(), "unexpected gnosis directory");
            only(&packs, &names)?;
        }

        // A crash (including during rollback) leaves a prefix of the ordered
        // renames applied. Validate the entire prefix before moving anything.
        let mut complete = true;
        let mut undo = Vec::new();
        for entry in &self.entries {
            let [old, live, new] = entry.paths(root);
            let state = (
                entry.digest(&old)?,
                entry.digest(&live)?,
                entry.digest(&new)?,
            );
            let (before, after) = (entry.before, entry.after);
            if before == after {
                ensure!(
                    state == (None, before, None),
                    "unchanged manifest was edited"
                );
            } else if state == (None, before, after) {
                complete = false;
            } else {
                let done = state == (before, after, None);
                ensure!(
                    complete && (done || state == (before, None, after)),
                    "unexpected transaction state for {}; preserve the stage for manual inspection",
                    entry.name
                );
                if before.is_some() {
                    undo.push(Undo {
                        from: old,
                        to: live.clone(),
                        installed: None,
                    });
                }
                if done && after.is_some() && entry.name != MANIFEST {
                    undo.push(Undo {
                        from: live,
                        to: new,
                        installed: after,
                    });
                }
                complete = done;
            }
        }
        Ok((complete, undo, exists && !self.had_packs))
    }

    pub(super) fn finish(root: &Path, mut lock: File, writer: Option<(&Self, bool)>) -> Result<()> {
        let stage = root.join(STAGE);
        ensure!(directory(&stage)?, "transaction directory disappeared");
        let path = stage.join(JOURNAL);
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && (33..=FILE_LIMIT as u64).contains(&meta.len()),
            "invalid transaction plan"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let held = lock.metadata()?;
            ensure!(
                held.nlink() == 1 && (held.dev(), held.ino()) == (meta.dev(), meta.ino()),
                "transaction plan replaced or linked"
            );
        }
        lock.rewind()?;
        let mut bytes = Vec::new();
        (&lock)
            .take(FILE_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == meta.len(), "transaction plan changed");
        let (digest, body) = bytes.split_at(32);
        ensure!(
            digest == checksum(root, body)?,
            "corrupt or foreign transaction plan"
        );
        let plan: Self = bincode::options()
            .with_limit(FILE_LIMIT as u64)
            .deserialize(body)?;
        let (committed, undo, created) = plan.inspect(root)?;
        if let Some((expected, success)) = writer {
            ensure!(
                &plan == expected
                    && committed == success
                    && (success || (undo.is_empty() && !created)),
                "transaction changed during write"
            );
        } else if !committed {
            rollback(undo, created, &root.join("gnosis"))?;
        }

        for entry in &plan.entries {
            if entry.before == entry.after {
                continue;
            }
            let [old, _, new] = entry.paths(root);
            if committed {
                if let Some(expected) = entry.before {
                    entry.discard(&old, expected)?;
                }
            } else if let Some(expected) = entry.after {
                entry.discard(&new, expected)?;
            }
        }
        fs::remove_dir(stage.join("new"))?;
        fs::remove_dir(stage.join("old"))?;
        fs::remove_file(path)?;
        // On Windows the deleted file can persist until its last handle closes.
        drop(lock);
        fs::remove_dir(stage)?;
        Ok(())
    }
}

/// Restore an interrupted transaction, or retain a fully installed one.
/// Returns false when there is no stage. Unknown or edited states need manual inspection.
pub fn recover(root: &Path) -> Result<bool> {
    check_root(root)?;
    let stage = root.join(STAGE);
    if !directory(&stage)? {
        return Ok(false);
    }
    let path = stage.join(JOURNAL);
    let meta = metadata(&path)?
        .context("unrecognized transaction; preserve .gnosis-stage for manual inspection")?;
    ensure!(
        meta.is_file() && meta.len() > 0,
        "incomplete or active transaction; preserve .gnosis-stage for manual inspection"
    );
    let file = File::options().read(true).write(true).open(&path)?;
    file.try_lock()
        .context("transaction is active or locked; retry when idle")?;
    Plan::finish(root, file, None)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interrupt(root: &Path, count: usize, after: &[u8]) -> Result<File> {
        let stage = root.join(STAGE);
        fs::create_dir_all(stage.join("old"))?;
        fs::create_dir(stage.join("new"))?;
        fs::create_dir(root.join("gnosis"))?;
        fs::write(root.join(MANIFEST), b"v1")?;
        if after != b"v1" {
            fs::write(stage.join("new-gnosis.toml"), after)?;
        }
        let files = |value: u8| Files::from([("assets/file".into(), vec![value])]);
        let changes = [
            Change {
                name: "risk".into(),
                before: Some(files(1)),
                after: Some(files(2)),
            },
            Change {
                name: "removed".into(),
                before: Some(files(3)),
                after: None,
            },
            Change {
                name: "added".into(),
                before: None,
                after: Some(files(4)),
            },
        ];
        let mut lock = Plan::begin(root)?;
        let plan = Plan::new(true, Some(b"v1"), after, &changes);
        for change in changes {
            if let Some(files) = change.before {
                stage_pack(&root.join("gnosis").join(&change.name), &files)?;
            }
            if let Some(files) = change.after {
                stage_pack(&stage.join("new").join(&change.name), &files)?;
            }
        }
        plan.record(root, &mut lock)?;
        for (from, to) in [
            ("gnosis/risk", ".gnosis-stage/old/risk"),
            (".gnosis-stage/new/risk", "gnosis/risk"),
            ("gnosis/removed", ".gnosis-stage/old/removed"),
            (".gnosis-stage/new/added", "gnosis/added"),
            (MANIFEST, ".gnosis-stage/old-gnosis.toml"),
            (".gnosis-stage/new-gnosis.toml", MANIFEST),
        ]
        .into_iter()
        .take(count)
        {
            move_to(&root.join(from), &root.join(to))?;
        }
        Ok(lock)
    }

    #[test]
    fn every_rename_boundary_rolls_back_unless_fully_installed() -> Result<()> {
        for (after, total) in [(b"v2", 6), (b"v1", 4)] {
            for count in 0..=total {
                let root = tempfile::tempdir_in(".")?;
                let root = root.path();
                drop(interrupt(root, count, after)?);
                assert!(recover(root)?);
                let committed = count == total;
                assert_eq!(
                    fs::read(root.join(MANIFEST))?,
                    if committed { after } else { b"v1" }
                );
                assert_eq!(
                    fs::read(root.join("gnosis/risk/assets/file"))?,
                    [if committed { 2 } else { 1 }]
                );
                assert_eq!(root.join("gnosis/added").exists(), committed);
                assert_eq!(root.join("gnosis/removed").exists(), !committed);
                assert!(!root.join(STAGE).exists());
                assert!(!recover(root)?);
            }
        }
        Ok(())
    }

    #[test]
    fn first_install_removes_only_its_own_directory() -> Result<()> {
        let root = tempfile::tempdir_in(".")?;
        let root = root.path();
        let stage = root.join(STAGE);
        fs::create_dir_all(stage.join("old"))?;
        fs::create_dir(stage.join("new"))?;
        let mut lock = Plan::begin(root)?;
        let files = Files::from([("index.md".into(), b"created".to_vec())]);
        let change = Change {
            name: "risk".into(),
            before: None,
            after: Some(files.clone()),
        };
        stage_pack(&stage.join("new/risk"), &files)?;
        fs::write(stage.join("new-gnosis.toml"), b"v1")?;
        Plan::new(false, None, b"v1", &[change]).record(root, &mut lock)?;
        fs::create_dir(root.join("gnosis"))?;
        move_to(&stage.join("new/risk"), &root.join("gnosis/risk"))?;
        drop(lock);
        let unrelated = root.join("gnosis/unrelated");
        fs::write(&unrelated, b"mine")?;
        assert!(recover(root).is_err());
        assert_eq!(fs::read(&unrelated)?, b"mine");
        assert_eq!(read_pack(&root.join("gnosis/risk"))?, files);
        fs::remove_file(unrelated)?;
        assert!(recover(root)?);
        assert!(!root.join("gnosis").exists());
        assert!(!root.join(MANIFEST).exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn recovery_never_follows_redirected_backups() -> Result<()> {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir_in(".")?;
        let root = root.path();
        drop(interrupt(root, 1, b"v2")?);
        let old = root.join(".gnosis-stage/old");
        let outside = root.join("outside");
        move_to(&old, &outside)?;
        symlink("../outside", old)?;
        assert!(recover(root).is_err());
        assert_eq!(fs::read(outside.join("risk/assets/file"))?, [1]);
        assert!(!root.join("gnosis/risk").exists());
        Ok(())
    }

    #[test]
    fn busy_or_edited_transaction_preserves_live_files_and_backups() -> Result<()> {
        let root = tempfile::tempdir_in(".")?;
        let root = root.path();
        let lock = interrupt(root, 5, b"v2")?;
        assert!(recover(root).is_err());
        drop(lock);
        for path in [
            "gnosis/added/assets/file",
            ".gnosis-stage/old/removed/assets/file",
            ".gnosis-stage/new-gnosis.toml",
        ] {
            let path = root.join(path);
            let original = fs::read(&path)?;
            fs::write(&path, b"mine")?;
            assert!(recover(root).is_err());
            assert_eq!(fs::read(&path)?, b"mine");
            assert_eq!(fs::read(root.join("gnosis/risk/assets/file"))?, [2]);
            assert_eq!(
                fs::read(root.join(".gnosis-stage/old/risk/assets/file"))?,
                [1]
            );
            assert!(!root.join(MANIFEST).exists());
            fs::write(path, original)?;
        }
        assert!(recover(root)?);
        Ok(())
    }

    #[test]
    fn unexpected_data_impossible_order_and_broken_plan_are_not_authority() -> Result<()> {
        let root = tempfile::tempdir_in(".")?;
        let root = root.path();
        drop(interrupt(root, 0, b"v2")?);
        let stage = root.join(STAGE);
        let extra = stage.join("old/unrelated");
        fs::write(&extra, b"mine")?;
        assert!(recover(root).is_err());
        assert_eq!(fs::read(&extra)?, b"mine");
        fs::remove_file(extra)?;
        let removed = root.join("gnosis/removed");
        let backup = stage.join("old/removed");
        move_to(&removed, &backup)?;
        assert!(recover(root).is_err());
        move_to(&backup, &removed)?;
        let journal = stage.join(JOURNAL);
        let mut bytes = fs::read(&journal)?;
        bytes[0] ^= 1;
        fs::write(&journal, bytes)?;
        assert!(recover(root).is_err());
        fs::remove_file(journal)?;
        assert!(recover(root).is_err());
        drop(Plan::begin(root)?);
        assert!(recover(root).is_err());
        assert_eq!(fs::read(stage.join("new/risk/assets/file"))?, [2]);
        Ok(())
    }
}

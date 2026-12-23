//! Disposable host storage. Source bytes, not mtimes or cached findings,
//! determine which documents can be reused.
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use bincode::Options;
use gnosis_core::search::Index;
use serde::{Deserialize, Serialize};

// Bump when extraction, tokenization, grouping, or the encoded layout changes.
pub(super) const VERSION: &str = "passages-v4";
const LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Cache {
    pub index: Index,
    pub documents: BTreeMap<String, [u8; 32]>,
}

pub(super) fn location(root: &Path, selected: &[String]) -> Option<PathBuf> {
    let base = env::var_os("GNOSIS_CACHE_DIR")
        .or_else(|| env::var_os("XDG_CACHE_HOME").map(|s| PathBuf::from(s).join("gnosis").into()))
        .or_else(|| {
            env::var_os("LOCALAPPDATA").map(|s| PathBuf::from(s).join("gnosis/cache").into())
        })
        .or_else(|| env::var_os("HOME").map(|s| PathBuf::from(s).join(".cache/gnosis").into()))?;
    let base = PathBuf::from(base);
    if !base.is_absolute() {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let mut key = blake3::Hasher::new();
    key.update(root.as_os_str().as_encoded_bytes());
    for name in selected.iter().collect::<std::collections::BTreeSet<_>>() {
        key.update(&[0]);
        key.update(name.as_bytes());
    }
    Some(base.join(VERSION).join(key.finalize().to_hex().as_str()))
}

impl Cache {
    pub fn load(path: &Path) -> Option<Self> {
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > LIMIT {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        let (digest, body) = bytes.split_at_checked(32)?;
        if digest != blake3::hash(body).as_bytes() {
            return None;
        }
        bincode::options().with_limit(LIMIT).deserialize(body).ok()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let Some(parent) = path.parent() else {
            return Ok(());
        };
        fs::create_dir_all(parent)?;
        let body = bincode::options().with_limit(LIMIT).serialize(self)?;
        ensure!(
            (body.len() as u64) + 32 <= LIMIT,
            "index too large to cache"
        );
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(blake3::hash(&body).as_bytes())?;
        file.write_all(&body)?;
        file.persist(path)?;
        Ok(())
    }
}

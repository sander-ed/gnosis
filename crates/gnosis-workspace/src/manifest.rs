use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use gnosis_git::{validate_branch, validate_repository};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub git: String,
    pub branch: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    pub source: String,
    pub revision: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Manifest {
    pub sources: BTreeMap<String, Source>,
    pub packs: BTreeMap<String, Pin>,
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 255
            && name.nfc().eq(name.chars())
            && name.split('-').all(|word| !word.is_empty()
                && word
                    .chars()
                    .all(|ch| ch.is_alphanumeric() && !ch.is_uppercase())),
        "invalid pack name {name:?}: use lowercase words separated by single hyphens"
    );
    Ok(())
}

impl Manifest {
    pub fn read(root: &Path) -> Result<(Self, Option<Vec<u8>>)> {
        let file = root.join("gnosis.toml");
        if !file.try_exists()? {
            return Ok((Self::default(), None));
        }
        let metadata = file.symlink_metadata()?;
        ensure!(
            metadata.is_file() && metadata.len() <= 16 * 1024 * 1024,
            "expected a regular gnosis.toml up to 16 MiB"
        );
        let bytes = fs::read(file)?;
        Ok((Self::parse(&bytes)?, Some(bytes)))
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let manifest: Self = toml::from_str(std::str::from_utf8(bytes)?)
            .context("invalid gnosis.toml; 0.3 workspaces are not automatically converted")?;
        for source in manifest.sources.values() {
            validate_repository(&source.git)?;
            validate_branch(&source.branch)?;
        }
        for (name, pin) in &manifest.packs {
            validate_name(name)?;
            ensure!(
                manifest.sources.contains_key(&pin.source),
                "unknown source for {name}"
            );
            ensure!(
                matches!(pin.revision.len(), 40 | 64)
                    && pin.revision.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid revision for {name}"
            );
        }
        Ok(manifest)
    }

    pub fn origin(&self, name: &str) -> Option<&Source> {
        self.packs.get(name).map(|pin| &self.sources[&pin.source])
    }

    pub fn pin(&mut self, name: &str, origin: Source, revision: String) {
        let source = self
            .sources
            .iter()
            .find(|(_, source)| **source == origin)
            .map(|(alias, _)| alias.clone())
            .unwrap_or_else(|| {
                let mut alias = name.to_owned();
                let mut suffix = 2;
                while self.sources.contains_key(&alias) {
                    alias = format!("{name}-{suffix}");
                    suffix += 1;
                }
                self.sources.insert(alias.clone(), origin);
                alias
            });
        self.packs.insert(name.into(), Pin { source, revision });
    }
}

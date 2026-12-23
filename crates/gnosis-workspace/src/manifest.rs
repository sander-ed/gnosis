use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, anyhow, ensure};
use gnosis_core::profile::Profile;
use gnosis_git::{validate_branch, validate_repository};
use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Item, Table, TableLike};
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub indirect: bool,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Manifest {
    pub sources: BTreeMap<String, Source>,
    pub packs: BTreeMap<String, Pin>,
    #[serde(skip_serializing_if = "Profile::is_empty")]
    pub schema: Profile,
}

/// A lowercase letter is one that lowercases to itself, which keeps caseless
/// scripts. Letter numbers like `ⅰ` are numeric, so only ASCII digits remain.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name.nfc().eq(name.chars())
        && name.split('-').all(|word| {
            !word.is_empty()
                && word.chars().all(|ch| {
                    ch.is_ascii_digit()
                        || (ch.is_alphabetic() && !ch.is_numeric() && ch.to_lowercase().eq([ch]))
                })
        })
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    ensure!(
        valid_name(name),
        "invalid pack name {name:?}: use lowercase words separated by single hyphens"
    );
    Ok(())
}

/// A new group follows the author's content as ordinary tables: one table per
/// source and one line per pin, so later pin updates stay readable in diffs.
fn appended(entries: &dyn TableLike, nested: bool) -> Result<Item> {
    let mut table = Table::new();
    table.set_implicit(nested);
    for (name, entry) in entries.iter() {
        let entry = if nested {
            entry.clone().into_table().map(Item::Table)
        } else {
            entry.clone().into_value().map(Item::Value)
        };
        table.insert(name, entry.map_err(|_| anyhow!("invalid source or pin"))?);
    }
    Ok(Item::Table(table))
}

impl Manifest {
    pub fn read(root: &Path) -> Result<(Self, Option<Vec<u8>>)> {
        super::storage::ensure_idle(root)?;
        let file = root.join("gnosis.toml");
        if !file.try_exists()? {
            // An import must not look locally owned between manifest renames.
            super::storage::ensure_idle(root)?;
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
        let text = std::str::from_utf8(bytes)?;
        let manifest: Self = toml::from_str(text).map_err(|error| {
            // 0.3 manifests required `format` and listed `packages` and `dependencies`.
            let legacy = toml::from_str::<toml::Table>(text).is_ok_and(|table| {
                ["format", "packages", "dependencies"]
                    .iter()
                    .any(|key| table.contains_key(*key))
            });
            anyhow::Error::new(error).context(if legacy {
                "invalid gnosis.toml; 0.3 workspaces are not automatically converted"
            } else {
                "invalid gnosis.toml"
            })
        })?;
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
        for (kind, rule) in &manifest.schema {
            ensure!(
                !kind.trim().is_empty()
                    && rule
                        .fields
                        .iter()
                        .chain(&rule.sections)
                        .all(|s| !s.trim().is_empty()),
                "schema types, fields and sections must have nonempty names"
            );
        }
        Ok(manifest)
    }

    /// Only sources and pins are managed by workspace operations. Leave the
    /// author's schema and the formatting of unchanged entries alone.
    pub fn render(&self, before: Option<&[u8]>) -> Result<Vec<u8>> {
        let Some(before) = before else {
            return Ok(toml::to_string(self)?.into_bytes());
        };
        let before = std::str::from_utf8(before)?;
        let mut doc = before.parse::<DocumentMut>()?;
        let desired = toml_edit::ser::to_document(self)?;
        let mut extra = DocumentMut::new();
        for group in ["sources", "packs"] {
            let entries = desired[group]
                .as_table_like()
                .context("expected a manifest table")?;
            if !doc.contains_key(group) {
                if !entries.is_empty() {
                    extra.insert(group, appended(entries, group == "sources")?);
                }
                continue;
            }
            // `[sources.name]` headers parse as an implicit parent; keep that layout.
            let nested = doc[group].as_table().is_some_and(Table::is_implicit);
            let table = doc[group]
                .as_table_like_mut()
                .context("invalid manifest table")?;
            let removed: Vec<_> = table
                .iter()
                .filter(|(name, _)| !entries.contains_key(name))
                .map(|(name, _)| name.to_owned())
                .collect();
            for name in removed {
                table.remove(&name);
            }
            for (name, entry) in entries.iter() {
                let Some(existing) = table.get_mut(name) else {
                    let entry = if nested {
                        entry
                            .clone()
                            .into_table()
                            .map_or_else(|item| item, Item::Table)
                    } else {
                        entry.clone()
                    };
                    table.insert(name, entry);
                    continue;
                };
                for (field, value) in entry
                    .as_table_like()
                    .context("invalid source or pin")?
                    .iter()
                {
                    let old = existing[field]
                        .as_value_mut()
                        .context("invalid manifest value")?;
                    if old.as_str() != value.as_str() {
                        let mut replacement = value.as_value().context("invalid string")?.clone();
                        *replacement.decor_mut() = old.decor().clone();
                        *old = replacement;
                    }
                }
            }
        }
        // toml_edit normalizes line endings on output.
        let mut rendered = doc.to_string();
        if !extra.is_empty() {
            // After everything, so leading and trailing comments stay in place.
            if !rendered.is_empty() {
                rendered += if rendered.ends_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                };
            }
            rendered += &extra.to_string();
        }
        if !before.ends_with('\n') && rendered.ends_with('\n') {
            rendered.pop();
        }
        if before
            .split_once('\n')
            .is_some_and(|(line, _)| line.ends_with('\r'))
        {
            rendered = rendered.replace('\n', "\r\n");
        }
        Ok(rendered.into_bytes())
    }

    pub fn origin(&self, name: &str) -> Option<&Source> {
        self.packs.get(name).map(|pin| &self.sources[&pin.source])
    }

    pub fn unpin(&mut self, name: &str) {
        if let Some(pin) = self.packs.remove(name)
            && !self.packs.values().any(|p| p.source == pin.source)
        {
            self.sources.remove(&pin.source);
        }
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
        self.packs.insert(
            name.into(),
            Pin {
                source,
                revision,
                indirect: false,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_pins_without_reformatting_schema_or_unrelated_values() -> Result<()> {
        let before = "# author preferences\n[schema.Rule] # local only\nfields=['title']\n\
                      sections = [ 'Eksempler', ] # note\n\n\
                      [sources.remote]\ngit = 'https://example.org/repo'\nbranch='main'\n\n\
                      [packs]\nold = {source='remote', revision = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"} # pin\n";
        let mut manifest = Manifest::parse(before.as_bytes())?;
        assert_eq!(manifest.schema["Rule"].sections, ["Eksempler"]);
        manifest.packs.get_mut("old").unwrap().revision = "b".repeat(40);
        let rendered = manifest.render(Some(before.as_bytes()))?;
        assert_eq!(
            rendered,
            before.replace(&"a".repeat(40), &"b".repeat(40)).as_bytes()
        );
        manifest.pin("extra", manifest.sources["remote"].clone(), "c".repeat(40));
        manifest.packs.remove("old");
        let rendered = manifest.render(Some(&rendered))?;
        assert!(rendered.starts_with(before.split("[packs]").next().unwrap().as_bytes()));
        let parsed = Manifest::parse(&rendered)?;
        assert!(!parsed.packs.contains_key("old"));
        assert_eq!(parsed.packs["extra"].revision, "c".repeat(40));
        Ok(())
    }

    #[test]
    fn schema_is_optional_and_rejects_misspelled_options() -> Result<()> {
        let mut manifest = Manifest::parse(b"[sources]\n[packs]\n")?;
        assert!(manifest.schema.is_empty());
        assert!(Manifest::parse(b"[schema.Rule]\nfield = ['title']").is_err());
        assert!(Manifest::parse(b"[schema.Rule]\nsections = ['  ']").is_err());
        manifest.pin(
            "risk",
            Source {
                git: "https://example.org/repo".into(),
                branch: "main".into(),
            },
            "d".repeat(40),
        );
        let bytes = manifest.render(None)?;
        assert_eq!(Manifest::parse(&bytes)?.packs["risk"].source, "risk");
        assert!(!std::str::from_utf8(&bytes)?.contains("schema"));
        Ok(())
    }

    #[test]
    fn adding_an_import_keeps_a_schema_only_manifest() -> Result<()> {
        let before = "# Local rules\r\n[schema.'Risk Rule']\r\nfields = [ 'owner' ] # keep\r\n";
        let mut manifest = Manifest::parse(before.as_bytes())?;
        manifest.pin(
            "risk",
            Source {
                git: "https://example.org/repo".into(),
                branch: "main".into(),
            },
            "a".repeat(40),
        );
        let rendered = manifest.render(Some(before.as_bytes()))?;
        assert!(std::str::from_utf8(&rendered)?.contains(before));
        assert_eq!(Manifest::parse(&rendered)?.packs["risk"].source, "risk");
        Ok(())
    }

    #[test]
    fn new_groups_are_appended_as_tables_below_the_authors_comments() -> Result<()> {
        let origin = |git: &str| Source {
            git: git.into(),
            branch: "main".into(),
        };
        for before in [
            "# Local rules\n[schema.Rule]\nfields = ['owner']\n",
            "# Mine\n",
        ] {
            let mut manifest = Manifest::parse(before.as_bytes())?;
            manifest.pin("risk", origin("https://example.org/a"), "a".repeat(40));
            let rendered = String::from_utf8(manifest.render(Some(before.as_bytes()))?)?;
            assert!(rendered.starts_with(before), "{rendered}");
            assert!(rendered.contains("\n[sources.risk]\ngit = \"https://example.org/a\"\n"));
            assert!(rendered.contains("\n[packs]\nrisk = { source = \"risk\", revision = "));
            let mut manifest = Manifest::parse(rendered.as_bytes())?;
            manifest.pin("other", origin("https://example.org/b"), "b".repeat(40));
            let again = String::from_utf8(manifest.render(Some(rendered.as_bytes()))?)?;
            assert!(again.starts_with(&rendered[..rendered.find("[packs]").unwrap()]));
            assert!(again.contains("\n[sources.other]\ngit = \"https://example.org/b\"\n"));
            assert!(!again.contains("= { git"), "{again}");
            assert_eq!(Manifest::parse(again.as_bytes())?.packs.len(), 2);
        }
        Ok(())
    }

    #[test]
    fn names_are_lowercase_words_with_ascii_digits() {
        for name in ["risk", "økonomi-2", "æøå", "中文", "straße", "a1-b2"] {
            assert!(valid_name(name), "{name}");
        }
        for name in [
            "ǅemal", "x²", "Risk", "ⅰ", "١٢", "a--b", "-a", "a-", "a_b", "a b", "",
        ] {
            assert!(validate_name(name).is_err(), "{name}");
        }
    }

    #[test]
    fn only_legacy_manifests_mention_the_0_3_format() {
        let message = |bytes: &[u8]| format!("{:#}", Manifest::parse(bytes).unwrap_err());
        for typo in [
            &b"[schema.Rule]\nfield = ['title']"[..],
            b"[schemas.Rule]\n",
            b"[x",
        ] {
            let error = message(typo);
            assert!(error.starts_with("invalid gnosis.toml: "), "{error}");
            assert!(!error.contains("0.3"), "{error}");
        }
        let error = message(b"format = 1\npackages = ['risk']\n");
        assert!(error.contains("0.3 workspaces are not automatically converted"));
    }
}

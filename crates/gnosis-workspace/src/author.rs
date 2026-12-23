use std::path::Path;

use anyhow::{Context, Result, anyhow, ensure};
use gnosis_core::{concept, inspect_index};
use serde::Serialize;

use super::{Change, Files, Manifest, apply, directories, read_pack, validate_name};

#[derive(Serialize)]
pub struct Page {
    pub path: String,
    pub markdown: String,
    pub references: Vec<concept::Reference>,
    pub source: Option<super::Source>,
    pub revision: Option<String>,
}

pub fn show(root: &Path, pack: &str, path: &str) -> Result<Page> {
    let (manifest, _) = Manifest::read(root)?;
    let files = contents(root, pack)?;
    let markdown = files
        .get(path)
        .filter(|_| path.ends_with(".md"))
        .with_context(|| format!("no Markdown document {pack}/{path}"))?;
    let legacy = concept::legacy_paths(&files["index.md"]).map_err(|d| anyhow!(d.message))?;
    let mut references = vec![];
    for (name, bytes) in &files {
        if name.ends_with(".md") && !name.split('/').any(|part| part.starts_with('.')) {
            let edges =
                concept::references(name, bytes, legacy, |target| files.contains_key(target))
                    .map_err(|d| anyhow!("{}: {}", d.path, d.message))?;
            references.extend(edges.into_iter().filter(|r| r.from == path || r.to == path));
        }
    }
    Ok(Page {
        path: path.to_owned(),
        markdown: std::str::from_utf8(markdown)?.to_owned(),
        references,
        source: manifest.origin(pack).cloned(),
        revision: manifest.packs.get(pack).map(|pin| pin.revision.clone()),
    })
}

pub(super) fn contents(root: &Path, pack: &str) -> Result<Files> {
    validate_name(pack)?;
    ensure!(
        directories(root)?.contains(pack),
        "unknown pack {pack}; run `gnosis list`"
    );
    let files = read_pack(&root.join("gnosis").join(pack))?;
    inspect_index(files.get("index.md").context("missing pack index")?)?;
    Ok(files)
}

pub(super) struct Addition {
    pub change: Change,
    manifest: Option<Vec<u8>>,
}

impl Addition {
    pub fn prepare(root: &Path, pack: &str, relative: &str, bytes: &[u8]) -> Result<Self> {
        let (manifest, original) = Manifest::read(root)?;
        ensure!(
            manifest.origin(pack).is_none(),
            "{pack} is imported; edit its origin instead"
        );
        let stem = relative
            .strip_suffix(".md")
            .context("expected a .md path")?;
        for component in stem.split('/') {
            validate_name(component)
                .context("use lowercase hyphenated names, e.g. rules/default.md")?;
        }
        ensure!(
            !matches!(stem.rsplit('/').next(), Some("index" | "log")),
            "reserved document name: {relative}"
        );
        let before = contents(root, pack)?;
        ensure!(
            !before.contains_key(relative),
            "{pack}/{relative} already exists"
        );
        let mut after = before.clone();
        after.insert(relative.into(), bytes.to_vec());
        let index = after.get_mut("index.md").unwrap();
        let linked = concept::references("index.md", index, false, |_| true)
            .map_err(|d| anyhow!(d.message))?
            .iter()
            .any(|edge| edge.relation == "link" && edge.to == relative);
        if !linked {
            let entry = concept::index_entry(relative, bytes).map_err(|d| anyhow!(d.message))?;
            let newline = if index.windows(2).any(|w| w == b"\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            if !index.ends_with(b"\n") {
                index.extend_from_slice(newline.as_bytes());
            }
            if !std::str::from_utf8(index)?
                .lines()
                .last()
                .is_none_or(|l| l.is_empty() || l.starts_with("- "))
            {
                index.extend_from_slice(newline.as_bytes());
            }
            index.extend_from_slice(entry.as_bytes());
            index.extend_from_slice(newline.as_bytes());
        }
        Ok(Self {
            change: Change {
                name: pack.to_owned(),
                before: Some(before),
                after: Some(after),
            },
            manifest: original,
        })
    }

    pub fn commit(self, root: &Path) -> Result<()> {
        let original = self.manifest.as_deref();
        apply(
            root,
            original,
            original.unwrap_or(b"[sources]\n\n[packs]\n"),
            vec![self.change],
        )
    }
}

pub fn add_concept(
    root: &Path,
    pack: &str,
    path: &str,
    kind: &str,
    title: &str,
    body: &str,
) -> Result<()> {
    let document = concept::template(kind, title, body)?;
    Addition::prepare(root, pack, path, document.as_bytes())?.commit(root)
}

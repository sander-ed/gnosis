use std::collections::VecDeque;

use gnosis_core::concept::{PackLink, pack_links};

use super::*;

pub(super) fn links(name: &str, files: &Files) -> Result<Vec<(String, PackLink)>> {
    let mut links = Vec::new();
    for (path, bytes) in files {
        if !path.ends_with(".md") || path.split('/').any(|part| part.starts_with('.')) {
            continue;
        }
        for link in pack_links(name, path, bytes).map_err(|d| anyhow::anyhow!("{}", d.message))? {
            validate_name(&link.pack)?;
            links.push((path.clone(), link));
        }
    }
    Ok(links)
}

/// Resolve the entire graph before staging any files. A pack name must have one origin.
pub(super) fn plan(
    root: &Path,
    store: &mut Sources,
    manifest: &mut Manifest,
    roots: BTreeMap<String, Source>,
    sync: bool,
) -> Result<Vec<Change>> {
    let installed = directories(root)?;
    let mut queue = VecDeque::from_iter(roots.clone());
    let mut visited = BTreeSet::new();
    let mut denied = BTreeSet::new();
    let mut contents = BTreeMap::new();
    let mut references = BTreeMap::new();
    let mut changed = BTreeSet::new();
    while let Some((name, source)) = queue.pop_front() {
        if !visited.insert((name.clone(), source.clone())) {
            continue;
        }
        let indirect = !roots.contains_key(&name);
        let owner = match origin(store, &name, source) {
            Err(error) if indirect && error.is::<gnosis_git::AccessDenied>() => {
                ensure!(
                    !contents.contains_key(&name),
                    "conflicting origins for {name}"
                );
                denied.insert(name);
                continue;
            }
            result => result?,
        };
        ensure!(!denied.contains(&name), "conflicting origins for {name}");
        if let Some(existing) = manifest.origin(&name) {
            ensure!(
                existing == &owner,
                "origin changed for {name}; remove and add it again"
            );
            if contents.contains_key(&name) {
                continue;
            }
            if !sync {
                let files = read_pack(&root.join("gnosis").join(&name))?;
                contents.insert(name, files);
                continue;
            }
        } else {
            check_destination(root, &installed, &name)?;
        }
        let (revision, files) = resolve(store, &name, &owner)?;
        let edges = links(&name, &files)?;
        for (_, link) in &edges {
            queue.push_back((link.pack.clone(), owner.clone()));
        }
        references.insert(name.clone(), edges);
        if let Some(pin) = manifest.packs.get_mut(&name) {
            if pin.revision != revision {
                changed.insert(name.clone());
                pin.revision = revision;
            }
        } else {
            manifest.pin(&name, owner, revision);
            manifest.packs.get_mut(&name).unwrap().indirect = indirect;
        }
        contents.insert(name, files);
    }

    for (name, edges) in references {
        // Apply edits backwards so every range still refers to the source bytes.
        for (path, link) in edges.into_iter().rev() {
            if denied.contains(&link.pack) {
                let bytes = contents.get_mut(&name).unwrap().get_mut(&path).unwrap();
                bytes.splice(link.span, link.label.bytes());
            } else {
                ensure!(
                    contents[&link.pack].contains_key(&link.target),
                    "{name}/{path}: missing dependency target {}/{}",
                    link.pack,
                    link.target
                );
            }
        }
    }

    let mut changes = Vec::new();
    for name in manifest.packs.keys().cloned().collect::<Vec<_>>() {
        let after = contents.remove(&name);
        if !sync && (after.is_none() || installed.contains(&name)) {
            continue;
        }
        let dir = root.join("gnosis").join(&name);
        let before = if installed.contains(&name) {
            Some(read_pack(&dir)?)
        } else {
            ensure!(!dir.try_exists()?, "unexpected destination for {name}");
            None
        };
        if after.is_none() {
            manifest.unpin(&name);
        } else if !changed.contains(&name) && before == after {
            continue;
        }
        changes.push(Change {
            name,
            before,
            after,
        });
    }
    Ok(changes)
}

/// Keep shared dependencies, but let a root and its private cycles leave together.
pub(super) fn removals(root: &Path, manifest: &mut Manifest, name: &str) -> Result<Vec<Change>> {
    ensure!(
        manifest.packs.contains_key(name),
        "{name} is not an imported pack"
    );
    let installed = directories(root)?;
    let mut queue: VecDeque<_> = manifest
        .packs
        .iter()
        .filter(|(other, pin)| !pin.indirect && other.as_str() != name)
        .map(|(other, _)| other.clone())
        .collect();
    let mut keep = BTreeSet::new();
    while let Some(other) = queue.pop_front() {
        if !keep.insert(other.clone()) || !installed.contains(&other) {
            continue;
        }
        let files = read_pack(&root.join("gnosis").join(&other))?;
        for (_, link) in links(&other, &files)? {
            ensure!(
                link.pack != name,
                "cannot remove {name}: required by {other}"
            );
            if manifest.packs.contains_key(&link.pack) {
                queue.push_back(link.pack);
            }
        }
    }
    let mut changes = vec![];
    queue.push_back(name.to_owned());
    while let Some(pack) = queue.pop_front() {
        if keep.contains(&pack) || !manifest.packs.contains_key(&pack) {
            continue;
        }
        manifest.unpin(&pack);
        if installed.contains(&pack) {
            let files = read_pack(&root.join("gnosis").join(&pack))?;
            for (_, link) in links(&pack, &files)? {
                queue.push_back(link.pack);
            }
            changes.push(Change {
                before: Some(files),
                name: pack,
                after: None,
            });
        }
    }
    Ok(changes)
}

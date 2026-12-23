use percent_encoding::percent_decode_str;
use serde_yaml_ng::Value;

pub(super) fn legacy_version(version: &Value) -> bool {
    match version {
        Value::Null => true,
        Value::Sequence(items) => items.is_empty(),
        Value::String(s) => matches!(s.as_str(), "" | "0.0" | "0.1" | "0.2"),
        Value::Number(n) => n.as_f64().is_some_and(|v| v <= 0.2),
        _ => false,
    }
}

pub(super) fn fields(metadata: &Value) -> impl Iterator<Item = (&'static str, &str)> {
    let direct = [
        ("resource", &metadata["resource"]),
        ("computation", &metadata["computation"]),
        ("executor.resource", &metadata["executor"]["resource"]),
        ("attester.resource", &metadata["attester"]["resource"]),
        ("superseded_by", &metadata["superseded_by"]),
    ];
    let sources = &metadata["sources"];
    let entries = sources
        .as_sequence()
        .map_or(std::slice::from_ref(sources), Vec::as_slice);
    direct
        .into_iter()
        .filter(move |(key, _)| *key != "superseded_by" || metadata["status"] == "deprecated")
        .filter_map(|(key, value)| Some((key, value.as_str()?)))
        .chain(entries.iter().filter_map(|entry| {
            // A source may instead describe a population in free text.
            let value = entry["resource"].as_str()?;
            (!value.contains(char::is_whitespace) && value.contains(['/', '.']))
                .then_some(("sources.resource", value))
        }))
}

pub(super) fn missing(
    source: &str,
    uri: &str,
    fallback: bool,
    contains: &impl Fn(&str) -> bool,
) -> Option<String> {
    let target = resolve(source, uri, fallback, contains)?;
    (!contains(&target)).then_some(target)
}

pub(super) fn resolve(
    source: &str,
    uri: &str,
    fallback: bool,
    contains: &impl Fn(&str) -> bool,
) -> Option<String> {
    let raw = uri.split(['?', '#']).next()?;
    let path = percent_decode_str(raw).decode_utf8().ok()?;
    if path.is_empty()
        || path.starts_with("//")
        || path.split('/').next()?.contains(':')
        || path.contains(['\\', '\0'])
    {
        return None;
    }
    let directory = source.rsplit_once('/').map_or("", |(dir, _)| dir);
    let relative = !path.starts_with('/') && !directory.is_empty();
    let target = normalize(if relative { directory } else { "" }, &path)?;
    if target.is_empty() {
        return None;
    }
    if fallback
        && relative
        && !contains(&target)
        && let Some(root) = normalize("", &path)
        && root != target
        && contains(&root)
    {
        return Some(root);
    }
    Some(target)
}

fn normalize(directory: &str, path: &str) -> Option<String> {
    let mut parts = Vec::new();
    for component in directory.split('/').chain(path.split('/')) {
        match component {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

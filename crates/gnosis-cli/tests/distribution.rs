use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gnosis"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn git(root: &Path, args: &[&str]) -> String {
    ok(Command::new("git")
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
        ])
        .args(args)
        .output()
        .unwrap())
}

fn repo() -> TempDir {
    let dir = tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "trunk"]);
    dir
}

fn publish(dir: &Path) -> String {
    git(dir, &["add", "gnosis", "gnosis.toml"]);
    git(dir, &["commit", "-qm", "Fixture"]);
    git(dir, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn author(root: &Path, name: &str) {
    ok(run(
        root,
        &[
            "create",
            name,
            "--owner",
            "Risk: team #2",
            "--description",
            "Lån",
        ],
    ));
    assert!(ok(run(root, &["list"])).contains("Risk: team #2"));
}

fn rule(days: u32) -> String {
    format!("---\ntype: Rule\n---\n\nDefault after {days} days.\n")
}

#[test]
fn sibling_links_install_transitive_packs_once_and_sync_new_dependencies() {
    let source = repo();
    let project = tempdir().unwrap();
    let root = project.path();
    let src = source.path();
    for name in ["service", "returns", "shipping", "unrelated"] {
        author(src, name);
    }
    fs::create_dir(src.join("gnosis/service/guides")).unwrap();
    let guide = "gnosis/service/guides/help.md";
    let link = "---\ntype: Reference\n---\nSee [returns](../../returns/rule.md#deadline).";
    fs::write(src.join(guide), link).unwrap();
    fs::write(src.join("gnosis/returns/rule.md"), rule(30)).unwrap();
    publish(src);
    ok(run(root, &["add", src.to_str().unwrap(), "service"]));
    assert_eq!(fs::read_to_string(root.join(guide)).unwrap(), link);
    assert!(root.join("gnosis/returns/rule.md").exists());
    assert!(!root.join("gnosis/unrelated").exists());
    assert!(!run(root, &["remove", "returns"]).status.success());
    fs::write(
        src.join("gnosis/returns/rule.md"),
        format!("{}\n[Shipping](../shipping/index.md)", rule(30)),
    )
    .unwrap();
    fs::write(
        src.join("gnosis/shipping/back.md"),
        "---\ntype: Reference\n---\n[Service](../service/index.md)",
    )
    .unwrap();
    publish(src);
    assert!(ok(run(root, &["sync", "--dry-run"])).contains("shipping"));
    assert!(!root.join("gnosis/shipping").exists());
    ok(run(root, &["sync"]));
    assert!(root.join("gnosis/shipping/back.md").exists());
    assert_eq!(ok(run(root, &["sync"])), "Up to date.\n");
    ok(run(root, &["remove", "service"]));
    assert!(!root.join("gnosis/shipping").exists());
    assert!(!root.join("gnosis/returns").exists());
}

#[test]
fn inaccessible_dependency_becomes_text_until_origin_is_available() {
    let owner = repo();
    let source = repo();
    let project = tempdir().unwrap();
    let root = project.path();
    let src = source.path();
    author(owner.path(), "returns");
    publish(owner.path());
    author(src, "service");
    ok(run(
        src,
        &["add", owner.path().to_str().unwrap(), "returns"],
    ));
    let path = "gnosis/service/help.md";
    let text = "---\ntype: Reference\n---\nSe [returfristen](../returns/index.md) og [vilkår](../returns/index.md). `[example](../fake/index.md)`";
    fs::write(src.join(path), text).unwrap();
    let note = "gnosis/service/note.md";
    fs::write(
        src.join(note),
        "Se [vilkår][regel] og [frister][regel].\n\n[regel]: ../returns/index.md\n",
    )
    .unwrap();
    publish(src);
    let git_dir = owner.path().join(".git");
    let hidden = owner.path().join("offline");
    fs::rename(&git_dir, &hidden).unwrap();
    ok(run(root, &["add", src.to_str().unwrap(), "service"]));
    assert_eq!(
        fs::read_to_string(root.join(path)).unwrap(),
        "---\ntype: Reference\n---\nSe returfristen og vilkår. `[example](../fake/index.md)`"
    );
    assert!(!root.join("gnosis/returns").exists());
    assert_eq!(
        fs::read_to_string(root.join(note)).unwrap().trim(),
        "Se vilkår og frister."
    );
    assert!(
        !fs::read_to_string(root.join("gnosis.toml"))
            .unwrap()
            .contains("returns")
    );
    fs::rename(&hidden, &git_dir).unwrap();
    ok(run(root, &["sync"]));
    assert_eq!(fs::read_to_string(root.join(path)).unwrap(), text);
    assert!(root.join("gnosis/returns/index.md").exists());
    fs::rename(&git_dir, &hidden).unwrap();
    ok(run(root, &["sync"]));
    assert!(!root.join("gnosis/returns").exists());
    assert!(
        !fs::read_to_string(root.join(path))
            .unwrap()
            .contains("../returns")
    );
}

#[test]
fn missing_target_in_readable_pack_fails_without_installing_anything() {
    let source = repo();
    let project = tempdir().unwrap();
    author(source.path(), "service");
    author(source.path(), "returns");
    fs::write(
        source.path().join("gnosis/service/note.md"),
        "[deadline](../returns/missing.md)",
    )
    .unwrap();
    publish(source.path());
    let result = run(
        project.path(),
        &["add", source.path().to_str().unwrap(), "service"],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("missing dependency target"));
    assert_eq!(fs::read_dir(project.path()).unwrap().count(), 0);
}

#[test]
fn removing_one_import_preserves_a_shared_dependency() {
    let source = repo();
    let project = tempdir().unwrap();
    let root = project.path();
    author(source.path(), "returns");
    for name in ["service", "sales"] {
        author(source.path(), name);
        fs::write(
            source.path().join(format!("gnosis/{name}/note.md")),
            "[terms](../returns/index.md)",
        )
        .unwrap();
    }
    publish(source.path());
    for name in ["service", "sales"] {
        ok(run(root, &["add", source.path().to_str().unwrap(), name]));
    }
    ok(run(root, &["remove", "service"]));
    assert!(root.join("gnosis/returns/index.md").exists());
    assert!(root.join("gnosis/sales/note.md").exists());
}

#[test]
fn follows_the_real_owner_and_restores_only_imported_files() {
    let owner = repo();
    let middle = repo();
    let project = repo();
    let pack = "bank-risk-default";
    let rule_path = "gnosis/bank-risk-default/rule.md";
    let origin = owner.path().canonicalize().unwrap();
    author(&origin, pack);
    fs::write(origin.join(rule_path), rule(90)).unwrap();
    publish(&origin);
    ok(run(middle.path(), &["add", origin.to_str().unwrap(), pack]));
    publish(middle.path());
    fs::write(origin.join(rule_path), rule(60)).unwrap();
    let revision = publish(&origin);
    let root = project.path();
    author(root, "bank-local");
    let local = root.join("gnosis/bank-local/local.md");
    fs::write(&local, rule(45)).unwrap();
    ok(run(root, &["add", middle.path().to_str().unwrap(), pack]));
    let installed = root.join(rule_path);
    assert_eq!(fs::read_to_string(&installed).unwrap(), rule(60));
    let manifest = fs::read_to_string(root.join("gnosis.toml")).unwrap();
    let parsed = manifest.parse::<toml::Table>().unwrap();
    let pin = &parsed["packs"][pack];
    let source = &parsed["sources"][pin["source"].as_str().unwrap()];
    assert_eq!(source["git"].as_str().unwrap(), origin.to_str().unwrap());
    assert_eq!(source["branch"].as_str(), Some("trunk"));
    assert_eq!(pin["revision"].as_str().unwrap(), revision);
    assert!(!manifest.contains(middle.path().to_str().unwrap()));
    publish(root);
    drop(middle);
    fs::write(&installed, rule(70)).unwrap();
    let extra = root.join("gnosis/bank-risk-default/extra.md");
    fs::write(&extra, rule(20)).unwrap();
    assert!(ok(run(root, &["sync", "--dry-run"])).contains(pack));
    assert_eq!(fs::read_to_string(&installed).unwrap(), rule(70));
    assert!(extra.exists());
    assert!(!run(root, &["new", pack, "local-rule"]).status.success());
    assert!(!root.join("gnosis/bank-risk-default/local-rule.md").exists());
    ok(run(root, &["sync"]));
    assert_eq!(fs::read_to_string(&installed).unwrap(), rule(60));
    assert!(!extra.exists());
    assert_eq!(ok(run(root, &["sync"])), "Up to date.\n");
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    fs::write(origin.join(rule_path), rule(30)).unwrap();
    publish(&origin);
    ok(run(root, &["sync"]));
    assert_eq!(fs::read_to_string(&installed).unwrap(), rule(30));
    assert_eq!(fs::read_to_string(&local).unwrap(), rule(45));
    drop(owner);
    assert!(ok(run(root, &["list"])).contains(pack));
    assert!(!run(root, &["remove", "bank-local"]).status.success());
    ok(run(root, &["remove", pack]));
    assert!(!installed.exists());
    assert!(local.exists());
    assert!(!root.join(".gnosis").exists());
    assert!(!root.join("gnosis.lock").exists());
}

#[test]
fn interrupted_manifest_swap_never_turns_an_import_into_a_local_pack() {
    let source = repo();
    let project = tempdir().unwrap();
    let root = project.path();
    author(source.path(), "risk");
    publish(source.path());
    ok(run(root, &["add", source.path().to_str().unwrap(), "risk"]));
    let stage = root.join(".gnosis-stage");
    fs::create_dir(&stage).unwrap();
    let backup = stage.join("old-gnosis.toml");
    let manifest = root.join("gnosis.toml");
    fs::rename(&manifest, &backup).unwrap();
    for args in [vec!["list"], vec!["sync"], vec!["new", "risk", "mine"]] {
        let err = run(root, &args);
        assert!(!err.status.success());
        assert!(String::from_utf8_lossy(&err.stderr).contains("interrupted"));
    }
    assert!(!root.join("gnosis/risk/mine.md").exists());
    fs::rename(backup, manifest).unwrap();
    fs::remove_dir(stage).unwrap();
    assert!(!ok(run(root, &["list"])).contains("  local"));
    assert!(ok(run(root, &["recover"])).contains("No interrupted transaction"));
    assert_eq!(ok(run(root, &["sync"])), "Up to date.\n");
}

#[test]
fn missing_import_is_not_silently_dropped_from_list_and_sync_restores_it() {
    let source = repo();
    let project = tempdir().unwrap();
    let root = project.path();
    author(source.path(), "risk");
    publish(source.path());
    ok(run(root, &["add", source.path().to_str().unwrap(), "risk"]));
    fs::rename(root.join("gnosis/risk"), root.join("moved")).unwrap();
    let result = run(root, &["list", "--json"]);
    assert_eq!(result.status.code(), Some(2));
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(report["error"].as_str().unwrap().contains("gnosis sync"));
    ok(run(root, &["sync"]));
    assert!(ok(run(root, &["list"])).contains("risk"));
    assert_eq!(
        fs::read(root.join("gnosis/risk/index.md")).unwrap(),
        fs::read(root.join("moved/index.md")).unwrap()
    );
}

#[test]
fn picker_resolves_successive_ownership_changes_before_selection() {
    let original = repo();
    let mirror = repo();
    let successor = repo();
    let project = tempdir().unwrap();
    author(original.path(), "risk");
    publish(original.path());
    ok(run(
        mirror.path(),
        &["add", original.path().to_str().unwrap(), "risk"],
    ));
    publish(mirror.path());
    ok(run(
        successor.path(),
        &["create", "risk", "--owner", "Successor"],
    ));
    let revision = publish(successor.path());
    fs::rename(
        original.path().join("gnosis/risk"),
        original.path().join("retired"),
    )
    .unwrap();
    ok(run(
        original.path(),
        &["add", successor.path().to_str().unwrap(), "risk"],
    ));
    publish(original.path());
    gnosis_workspace::add(
        project.path(),
        mirror.path().to_str().unwrap(),
        None,
        vec![],
        |offers| {
            assert_eq!(offers[0].info.owner, "Successor");
            assert_eq!(
                offers[0].source.as_ref().unwrap().git,
                successor.path().canonicalize().unwrap().to_str().unwrap()
            );
            assert_eq!(offers[0].revision.as_ref().unwrap(), &revision);
            Ok(vec![])
        },
    )
    .unwrap();
    assert_eq!(fs::read_dir(project.path()).unwrap().count(), 0);
}

#[test]
fn no_partial_install_if_a_selection_is_invalid_or_ambiguous() {
    let source = repo();
    let project = tempdir().unwrap();
    let root = project.path();
    author(source.path(), "alpha");
    author(source.path(), "beta");
    fs::write(source.path().join("gnosis/beta/bad.md"), "---\ntype: [").unwrap();
    publish(source.path());
    let url = source.path().to_str().unwrap();
    for args in [
        vec!["add", url, "alpha", "beta"],
        vec!["add", url],
        vec!["add", url, "../alpha"],
    ] {
        assert!(!run(root, &args).status.success());
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    }
    author(root, "alpha");
    assert!(!run(root, &["add", url, "alpha"]).status.success());
    assert!(ok(run(root, &["list"])).contains("local"));
}

#[test]
fn never_falls_back_to_a_mirrored_copy_when_origin_is_missing() {
    let origin = repo();
    let mirror = repo();
    let destination = tempdir().unwrap();
    author(origin.path(), "risk");
    publish(origin.path());
    ok(run(
        mirror.path(),
        &["add", origin.path().to_str().unwrap(), "risk"],
    ));
    publish(mirror.path());
    drop(origin);
    let result = run(
        destination.path(),
        &["add", mirror.path().to_str().unwrap(), "risk"],
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("cannot access origin"));
    assert_eq!(fs::read_dir(destination.path()).unwrap().count(), 0);
}

#[test]
fn invalid_upstream_pack_prevents_the_entire_sync() {
    let source = repo();
    let root = tempdir().unwrap();
    author(source.path(), "alpha");
    author(source.path(), "beta");
    publish(source.path());
    ok(run(
        root.path(),
        &["add", source.path().to_str().unwrap(), "alpha", "beta"],
    ));
    let before = fs::read(root.path().join("gnosis.toml")).unwrap();
    fs::write(source.path().join("gnosis/alpha/new.md"), rule(120)).unwrap();
    fs::write(source.path().join("gnosis/beta/bad.md"), "---\ntype: [").unwrap();
    publish(source.path());
    assert!(!run(root.path(), &["sync"]).status.success());
    assert!(!root.path().join("gnosis/alpha/new.md").exists());
    assert_eq!(fs::read(root.path().join("gnosis.toml")).unwrap(), before);
}

#[test]
fn lint_standalone_markdown_without_writing_or_fetching() {
    let dir = repo();
    let root = dir.path();
    fs::write(
        root.join("lån.md"),
        "---\ntype: Regel\n---\n[Ukjent](mangler.md)",
    )
    .unwrap();
    let report: serde_json::Value =
        serde_json::from_str(&ok(run(root, &["lint", "--json"]))).unwrap();
    assert_eq!(report["diagnostics"][0]["code"], "okf.unresolved-link");
    assert_eq!(report["coverage"]["documents"], 1);
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    fs::write(root.join("lån.md"), "---\ntype: [").unwrap();
    assert_eq!(run(root, &["lint"]).status.code(), Some(1));
    assert_eq!(run(root, &["lint", "missing"]).status.code(), Some(2));
}

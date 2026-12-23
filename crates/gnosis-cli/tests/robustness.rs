use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// Returns stdout followed by stderr.
fn run(root: &Path, args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gnosis"))
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GNOSIS_CACHE_DIR", root.parent().unwrap().join("cache"))
        .env("GNOSIS_STATE_DIR", root.with_file_name("state"))
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap() + &String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{args:?}: {text}");
    text
}

fn project(root: &Path) {
    fs::create_dir(root).unwrap();
    run(root, &["create", "risk", "--owner", "Credit Risk"], 0);
    run(
        root,
        &[
            "new",
            "risk",
            "rules/ok",
            "--body",
            "Keep records for 90 days.",
        ],
        0,
    );
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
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
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A source repository with `(pack, file, markdown)` concepts besides each index.
fn source(dir: &Path, packs: &[(&str, &str, &str)]) {
    git(dir, &["init", "-q", "-b", "main"]);
    for (pack, file, markdown) in packs {
        let pack = dir.join("gnosis").join(pack);
        fs::create_dir_all(&pack).unwrap();
        let index = "---\nokf_version: '0.3'\ntitle: x\nx-gnosis-owner: T\n---\n# x\n";
        fs::write(pack.join("index.md"), index).unwrap();
        fs::write(pack.join(file), markdown).unwrap();
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "Fixture"]);
}

#[test]
fn show_skips_malformed_files_and_opens_directory_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    fs::write(root.join("gnosis/risk/broken.md"), "---\ntype: [\n---\n").unwrap();
    assert!(run(root, &["show", "risk", "rules/ok"], 0).contains("Keep records"));
    assert!(run(root, &["show", "risk"], 0).contains("link to rules/ok.md"));
    fs::create_dir(root.join("gnosis/risk/deep")).unwrap();
    fs::write(
        root.join("gnosis/risk/deep/index.md"),
        "# Deep\n\n[ok](../rules/ok.md)\n",
    )
    .unwrap();
    for path in ["deep", "deep/"] {
        let page: Value =
            serde_json::from_str(&run(root, &["show", "risk", path, "--json"], 0)).unwrap();
        assert_eq!(page["document"]["path"], "deep/index.md");
        assert_eq!(page["document"]["references"][0]["to"], "rules/ok.md");
    }
}

#[test]
fn new_reports_path_problems_and_writes_titles_as_plain_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let index = fs::read_to_string(root.join("gnosis/risk/index.md")).unwrap();
    for (path, message) in [
        (
            "rules/with space",
            r#"invalid path segment "with space": use lowercase words"#,
        ),
        ("rules/", "path must name a file"),
        ("", "path must name a file"),
        ("Rules/x", r#"invalid path segment "Rules""#),
    ] {
        let output = run(root, &["new", "risk", path], 2);
        assert!(output.contains(message), "{output}");
        assert!(
            !output.contains("pack name") && !output.contains("title"),
            "{output}"
        );
    }
    let output = run(root, &["new", "risk", "rules/x", "--title", "a\tb"], 2);
    assert!(output.contains("without tabs"), "{output}");
    assert_eq!(
        fs::read_to_string(root.join("gnosis/risk/index.md")).unwrap(),
        index
    );

    run(root, &["new", "risk", "rules/upper.MD"], 0);
    assert!(root.join("gnosis/risk/rules/upper.md").is_file());
    run(
        root,
        &["new", "risk", "rules/h", "--title", "He said [x](y) *now*"],
        0,
    );
    let h = fs::read_to_string(root.join("gnosis/risk/rules/h.md")).unwrap();
    assert!(h.contains("\n# He said \\[x\\](y) \\*now\\*\n"), "{h}");
    run(root, &["new", "risk", "rules/t", "--title", "yes"], 0);
    let t = fs::read_to_string(root.join("gnosis/risk/rules/t.md")).unwrap();
    assert!(
        t.starts_with("---\ntype: Rule\ntitle: \"yes\"\nstatus: draft\n---\n"),
        "{t}"
    );
    let lint = run(root, &["lint"], 0);
    assert!(!lint.contains("unresolved-link"), "{lint}");
}

#[test]
fn one_invalid_pack_does_not_hide_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    fs::create_dir(root.join("gnosis/stray")).unwrap();
    for args in [&[][..], &["list"]] {
        let output = run(root, args, 0);
        assert!(output.contains("risk  Credit Risk"), "{output}");
        assert!(
            output.contains("stray  (invalid: missing index.md"),
            "{output}"
        );
    }
    assert!(run(root, &[], 0).contains("gnosis show risk"));
    let list: Value = serde_json::from_str(&run(root, &["list", "--json"], 0)).unwrap();
    assert_eq!(list["packs"][0]["name"], "risk");
    assert!(list["packs"][0].get("error").is_none());
    assert!(
        list["packs"][1]["error"]
            .as_str()
            .unwrap()
            .contains("missing index.md")
    );
    #[cfg(feature = "ingest")]
    {
        fs::write(root.join("notes.txt"), "Evidence.").unwrap();
        let output = run(root, &["ingest", "stray", "notes.txt", "--json"], 2);
        assert!(output.contains("invalid pack stray"), "{output}");
        run(root, &["ingest", "risk", "notes.txt", "--json"], 0);
    }
}

#[cfg(feature = "ingest")]
#[test]
fn ingest_actions_require_resume_and_leave_no_session() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    fs::write(root.join("notes.txt"), "Evidence.").unwrap();
    for action in [
        &["--cancel"][..],
        &["--reject"],
        &["--ask", "Why?"],
        &["--accept", "token"],
        &["--reply"],
    ] {
        let args = [&["ingest", "risk", "notes.txt"][..], action].concat();
        let output = run(root, &args, 2);
        assert!(
            output.contains(action[0]) && output.contains("cannot be used"),
            "{output}"
        );
    }
    let sessions = dir.path().join("state/ingest");
    assert!(!sessions.exists() || fs::read_dir(sessions).unwrap().next().is_none());
}

#[test]
fn create_refuses_to_nest_a_workspace_inside_a_pack() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let pack = root.join("gnosis/risk");
    let output = run(&pack, &["create", "nested", "--owner", "O"], 2);
    assert!(output.contains("is inside the workspace"), "{output}");
    assert!(!pack.join("gnosis").exists() && !pack.join("gnosis.toml").exists());
}

#[test]
fn add_reports_a_missing_local_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    fs::create_dir(root).unwrap();
    let output = run(root, &["add", "../does-not-exist", "x"], 2);
    assert!(
        output.contains("local repository directory does not exist"),
        "{output}"
    );
}

#[test]
fn remove_keeps_dependencies_of_local_packs_and_names_the_ones_it_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let src = &dir.path().join("src");
    fs::create_dir(src).unwrap();
    source(
        src,
        &[
            (
                "a",
                "x.md",
                "---\ntype: Rule\n---\n# A\n\nSee [s](../shared/s.md).\n",
            ),
            ("shared", "s.md", "---\ntype: Rule\n---\n# S\n\nShared.\n"),
            (
                "b",
                "y.md",
                "---\ntype: Rule\n---\n# B\n\nSee [c](../common/c.md).\n",
            ),
            ("common", "c.md", "---\ntype: Rule\n---\n# C\n\nCommon.\n"),
        ],
    );
    let root = &dir.path().join("project");
    project(root);
    run(root, &["add", src.to_str().unwrap(), "a", "b"], 0);
    let body = "Follow [shared](../../shared/s.md).";
    run(root, &["new", "risk", "rules/m", "--body", body], 0);
    assert_eq!(run(root, &["remove", "a"], 0), "Removed a\n");
    assert!(root.join("gnosis/shared/s.md").is_file());
    let manifest = fs::read_to_string(root.join("gnosis.toml")).unwrap();
    assert!(manifest.contains("shared = {") && manifest.contains("indirect = true"));
    // Sync keeps it too, and an import a local pack links to can't be removed.
    run(root, &["sync"], 0);
    assert!(root.join("gnosis/shared/s.md").is_file());
    let refused = Command::new(env!("CARGO_BIN_EXE_gnosis"))
        .arg("-C")
        .arg(root)
        .args(["remove", "shared"])
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("required by risk"));
    assert_eq!(
        run(root, &["remove", "b"], 0),
        "Removed b and its dependency common\n"
    );
    assert!(!root.join("gnosis/common").exists());
    run(root, &["lint"], 0);
}

#[test]
fn sync_names_an_import_that_its_origin_removed() {
    let dir = tempfile::tempdir().unwrap();
    let src = &dir.path().join("src");
    fs::create_dir(src).unwrap();
    let rule = "---\ntype: Rule\n---\n# R\n\nText.\n";
    source(src, &[("solo", "r.md", rule), ("other", "r.md", rule)]);
    let root = &dir.path().join("project");
    fs::create_dir(root).unwrap();
    run(root, &["add", src.to_str().unwrap(), "solo", "other"], 0);
    git(src, &["rm", "-rq", "gnosis/solo"]);
    git(src, &["commit", "-qm", "Remove solo"]);
    let origin = src.canonicalize().unwrap();
    for args in [&["sync", "--dry-run"][..], &["sync"]] {
        let output = run(root, args, 2);
        assert!(
            output.contains(&format!(
                "solo no longer exists at its origin {}",
                origin.display()
            )) && output.contains("run `gnosis remove solo`"),
            "{output}"
        );
    }
    run(root, &["remove", "solo"], 0);
    run(root, &["sync"], 0);
}

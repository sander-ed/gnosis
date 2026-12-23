use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn run(root: &Path, args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gnosis"))
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GNOSIS_CACHE_DIR", root.parent().unwrap().join("cache"))
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{args:?}: {text} {}",
        String::from_utf8_lossy(&output.stderr)
    );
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
            "rules/retention",
            "--title",
            "Retention [NO]",
            "--body",
            "Keep account records for 90 days.",
        ],
        0,
    );
}

#[test]
fn authoring_is_linked_offline_and_never_replaces_existing_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let index = fs::read_to_string(root.join("gnosis/risk/index.md")).unwrap();
    assert!(index.contains(r"[Retention \[NO\]](rules/retention.md)"));
    assert!(run(root, &["--color", "always", "ls"], 0).contains("\x1b["));
    assert!(!run(root, &[], 0).contains("\x1b["));
    let page: Value = serde_json::from_str(&run(
        root,
        &[
            "show",
            "risk",
            "rules/retention",
            "--color",
            "always",
            "--json",
        ],
        0,
    ))
    .unwrap();
    assert_eq!(page["document"]["references"][0]["from"], "index.md");
    for bad in ["../escape", "log", "nested/index.md", "rules/retention.md"] {
        run(root, &["new", "risk", bad], 2);
    }
    assert_eq!(
        fs::read_to_string(root.join("gnosis/risk/index.md")).unwrap(),
        index
    );
    assert!(run(root, &["lint"], 0).contains("2 documents"));
    assert!(!dir.path().join("cache").exists());
}

#[test]
fn scoped_structure_keeps_policy_without_reading_other_bodies_or_creating_an_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    run(root, &["create", "other", "--owner", "Other"], 0);
    fs::write(
        root.join("gnosis/other/malformed.md"),
        "---\ntype: [\n---\n",
    )
    .unwrap();
    fs::write(
        root.join("gnosis.toml"),
        "[schema.Rule]\nsections=['Boundary']\n",
    )
    .unwrap();
    let report: Value =
        serde_json::from_str(&run(root, &["lint", "--pack", "risk", "--json"], 1)).unwrap();
    assert_eq!(report["coverage"]["packs"], serde_json::json!(["risk"]));
    assert_eq!(report["coverage"]["documents"], 2);
    assert_eq!(report["diagnostics"].as_array().unwrap().len(), 1);
    assert_eq!(report["diagnostics"][0]["code"], "schema.missing-section");
    run(root, &["lint", "gnosis/risk"], 0);
    run(root, &["lint", "--pack", "absent"], 2);
    assert!(!dir.path().join("cache").exists());
}

#[test]
fn broken_workspace_indexes_block_audits_but_not_standalone_okf() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let index = root.join("gnosis/risk/index.md");
    fs::write(&index, "---\nokf_version: '0.3'\n---\n# Risk\n").unwrap();
    for missing in [false, true] {
        if missing {
            fs::remove_file(&index).unwrap();
        }
        for args in [["lint", "--json"], ["check", "--json"]] {
            let report: Value = serde_json::from_str(&run(root, &args, 1)).unwrap();
            assert_eq!(report["diagnostics"][0]["code"], "pack.invalid-index");
            assert_eq!(report["diagnostics"][0]["path"], "gnosis/risk/index.md");
        }
        run(root, &["lint", "gnosis/risk"], 0);
    }
}

#[test]
fn large_markdown_is_rejected_before_it_can_enter_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let file = fs::File::create(root.join("gnosis/risk/oversized.md")).unwrap();
    file.set_len(16 * 1024 * 1024 + 1).unwrap();
    for args in [["lint", "--json"], ["check", "--json"]] {
        let report: Value = serde_json::from_str(&run(root, &args, 2)).unwrap();
        assert!(report["error"].as_str().unwrap().contains("16 MiB"));
        assert_eq!(report["coverage"]["complete"], false);
    }
    assert!(!dir.path().join("cache").exists());
}

#[test]
fn candidate_reuses_unchanged_documents_and_recovers_from_cache_loss() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let current = root.join("gnosis/risk/rules/retention.md");
    let text = fs::read_to_string(&current).unwrap();
    fs::write(root.join("draft.md"), text.replace("90", "60")).unwrap();
    let check = || -> Value {
        serde_json::from_str(&run(
            root,
            &["check", "--candidate", "draft.md", "--json"],
            0,
        ))
        .unwrap()
    };
    let cold = check();
    assert_eq!(cold["findings"][0]["relation"], "possible_conflict");
    assert_eq!(cold["coverage"]["reindexed"], 2);
    let warm = check();
    assert_eq!(warm["coverage"]["reindexed"], 0);
    assert_eq!(cold["findings"], warm["findings"]);
    fs::write(&current, text.replace("90", "60")).unwrap();
    let changed = check();
    assert_eq!(changed["coverage"]["reindexed"], 1);
    assert_ne!(changed["snapshot"], cold["snapshot"]);
    assert_eq!(changed["findings"][0]["relation"], "duplicate");
    let version = fs::read_dir(dir.path().join("cache"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let cache = fs::read_dir(version)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&cache, "corrupt").unwrap();
    assert_eq!(check()["findings"], changed["findings"]);
    fs::remove_file(current).unwrap();
    assert_eq!(check()["findings"], serde_json::json!([]));
}

#[test]
fn replacement_resolves_links_in_the_destination_and_demo_does_not_edit_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let index = root.join("gnosis/risk/index.md");
    let before = fs::read(&index).unwrap();
    fs::write(
        root.join("draft.md"),
        "---\ntype: Rule\n---\nSee [index](../index.md) and [missing](sibling.md).\n",
    )
    .unwrap();
    let args = [
        "check",
        "--candidate",
        "draft.md",
        "--replaces",
        "risk/rules/retention.md",
        "--json",
    ];
    let report: Value = serde_json::from_str(&run(root, &args, 0)).unwrap();
    assert_eq!(report["diagnostics"].as_array().unwrap().len(), 1);
    assert!(
        report["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("rules/sibling.md")
    );
    let demo = run(root, &["demo"], 0);
    assert!(demo.contains("boundary: A >= 90 days  |  B > 90 days"));
    assert!(demo.contains("[at least 90 days]") && demo.contains("[more than 90 days]"));
    assert!(!demo.contains("Only the draft") && !demo.contains("Check the conditions"));
    assert_eq!(fs::read(index).unwrap(), before);
}

#[test]
fn demo_exports_the_same_evidence_without_terminal_or_setup_noise() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let export = |format| run(root, &["--color", "always", "demo", "-o", format], 0);
    let md = export("md");
    assert!(md.starts_with("# Gnosis check: review"));
    assert!(md.contains("**boundary**") && md.contains("[at least 90 days]"));
    assert!(!md.contains('\x1b') && !md.contains("Only the draft"));
    let full: Value = serde_json::from_str(&export("json")).unwrap();
    let alias: Value = serde_json::from_str(&run(root, &["demo", "--json"], 0)).unwrap();
    assert_eq!(full, alias);
    let compact: Value = serde_json::from_str(&export("llm")).unwrap();
    assert_eq!(compact["snapshot"], full["snapshot"]);
    assert_eq!(full["schema_version"], 2);
    let f = &full["findings"][0];
    let other = &compact["findings"][0];
    assert_eq!(f["triggers"][0]["kind"], "boundary");
    assert_eq!(f["triggers"][0]["candidate"]["seconds"], 90 * 86400);
    assert_eq!(
        other["triggers"],
        serde_json::json!([{"kind": "boundary", "candidate": ">= 90 days", "other": "> 90 days"}])
    );
    assert_eq!(
        other["candidate"]["excerpt"],
        "Retail loans default after [at least 90 days]."
    );
    assert_eq!(other["other"]["path"], "gnosis/risk/rules/default.md");
    assert_eq!(other["other"]["line"], 8);
    assert_eq!(compact["coverage"]["relations"]["possible_conflict"], 1);
    assert_eq!(f["reasons"], serde_json::json!(["bm25"]));
    assert!(
        f["explanation"]
            .as_str()
            .unwrap()
            .contains("Only the draft")
    );
    assert!(other.get("explanation").is_none() && other.get("action").is_none());
    assert!(fs::read_dir(root).unwrap().next().is_none());
}

#[test]
fn long_unicode_passages_highlight_late_cues_in_text_not_markdown_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let draft = format!(
        "---\ntype: Rule\n---\n# Test `a``b` \x1b[31m\n\n{}after **at least** 90 days.\n",
        "Lån ".repeat(90)
    );
    fs::write(root.join("draft.md"), &draft).unwrap();
    fs::write(
        root.join("gnosis/risk/rules/retention.md"),
        draft.replace("at least", "more than"),
    )
    .unwrap();
    let check = |format| {
        run(
            root,
            &["check", "--candidate", "draft.md", "--output", format],
            0,
        )
    };
    let human = check("human");
    assert!(human.contains("[at least 90 days]") && !human.contains('\x1b'));
    let colored = run(
        root,
        &["check", "--candidate", "draft.md", "--color", "always"],
        0,
    );
    assert!(colored.contains("\x1b[1;36m[at least 90 days]") && !colored.contains("\x1b[31m"));
    let md = check("md");
    assert!(!md.contains('\x1b') && md.contains("``` draft.md:"));
    let data: Value = serde_json::from_str(&check("json")).unwrap();
    let f = &data["findings"][0];
    let span = &f["triggers"][0]["candidate"]["text_bytes"];
    let range = span["start"].as_u64().unwrap() as usize..span["end"].as_u64().unwrap() as usize;
    assert_eq!(
        &f["candidate"]["text"].as_str().unwrap()[range],
        "at least 90 days"
    );
    // The compact report keeps context around the late cue, not the whole text.
    let data: Value = serde_json::from_str(&check("llm")).unwrap();
    let excerpt = data["findings"][0]["candidate"]["excerpt"]
        .as_str()
        .unwrap();
    assert!(excerpt.starts_with("... ") && excerpt.ends_with("[at least 90 days]."));
    assert!(excerpt.chars().count() < 260);
}

#[test]
fn exported_reports_preserve_diagnostics_limits_and_incomplete_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    fs::write(
        root.join("gnosis.toml"),
        "[schema.Rule]\nfields = ['owner']\n",
    )
    .unwrap();
    let md = run(root, &["lint", "-o", "md"], 1);
    assert!(md.contains("lint: failed") && md.contains("schema.missing-field"));
    let llm = run(
        root,
        &["check", "--candidate", "missing.md", "-o", "llm"],
        2,
    );
    let missing: Value = serde_json::from_str(&llm).unwrap();
    assert_eq!(missing["outcome"], "incomplete");
    assert_eq!(missing["coverage"]["complete"], false);
    assert!(
        run(root, &["check", "--candidate", "missing.md", "-o", "md"], 2)
            .contains("check: incomplete")
    );
    let rules = (1..=40)
        .map(|n| format!("Keep account records for {n} days.\n\n"))
        .collect::<String>();
    fs::write(
        root.join("gnosis/risk/rules/retention.md"),
        format!("---\ntype: Rule\n---\n{rules}"),
    )
    .unwrap();
    fs::write(
        root.join("draft.md"),
        "---\ntype: Rule\nowner: Risk\n---\nKeep account records for 60 days.",
    )
    .unwrap();
    let check = |format, limit| {
        run(
            root,
            &[
                "check",
                "--candidate",
                "draft.md",
                "-o",
                format,
                "--limit",
                limit,
            ],
            0,
        )
    };
    let cold = check("llm", "50");
    assert_eq!(cold, check("llm", "50"));
    let bounded: Value = serde_json::from_str(&cold).unwrap();
    // A capped candidate search is advisory; every finding is still shown.
    assert_eq!(bounded["outcome"], "review");
    assert_eq!(bounded["coverage"]["complete"], true);
    let total = bounded["coverage"]["findings"].as_u64().unwrap();
    assert_eq!(bounded["coverage"]["shown"], total);
    let limited: Value = serde_json::from_str(&check("llm", "5")).unwrap();
    assert_eq!(limited["coverage"]["truncated"], true);
    assert_eq!(limited["coverage"]["complete"], false);
    assert_eq!(limited["coverage"]["findings"], total);
    assert_eq!(limited["findings"].as_array().unwrap().len(), 5);
    assert_eq!(limited["outcome"], "limited");
    assert!(check("md", "5").contains(&format!("Showing the 5 most important of {total}")));
    let full: Value = serde_json::from_str(&check("json", "0")).unwrap();
    assert_eq!(full["findings"].as_array().unwrap().len() as u64, total);
    assert!(full["coverage"]["bounded"].as_u64().unwrap() >= 1);
}

#[test]
fn exclusion_is_by_document_not_wording_and_suggestions_are_nonblocking() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    project(root);
    let rules = root.join("gnosis/risk/rules");
    fs::copy(rules.join("retention.md"), rules.join("copy.md")).unwrap();
    fs::copy(rules.join("retention.md"), root.join("draft.md")).unwrap();
    let args = [
        "check",
        "--candidate",
        "draft.md",
        "--replaces",
        "risk/rules/retention.md",
        "--json",
    ];
    let check: Value = serde_json::from_str(&run(root, &args, 0)).unwrap();
    assert_eq!(check["operation"], "check");
    assert_eq!(
        check["findings"][0]["other"]["path"],
        "gnosis/risk/rules/copy.md"
    );
    assert_eq!(check["findings"][0]["copies"], 1);
    let lint: Value = serde_json::from_str(&run(root, &["lint", "--json"], 0)).unwrap();
    assert_eq!(lint["operation"], "lint");
    assert!(lint.get("findings").is_none());
    let audit: Value =
        serde_json::from_str(&run(root, &["check", "--pack", "risk", "--json"], 0)).unwrap();
    assert_eq!(audit["operation"], "check");
    assert_eq!(audit["findings"].as_array().unwrap().len(), 1);
    fs::write(root.join("draft.md"), "just a note").unwrap();
    let invalid: Value = serde_json::from_str(&run(root, &args, 1)).unwrap();
    assert_eq!(invalid["outcome"], "failed");
    let missing: Value = serde_json::from_str(&run(
        root,
        &["check", "--candidate", "missing.md", "--json"],
        2,
    ))
    .unwrap();
    assert_eq!(missing["operation"], "check");
    assert_eq!(missing["coverage"]["complete"], false);
}

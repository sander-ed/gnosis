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

fn json(root: &Path, args: &[&str], code: i32) -> Value {
    serde_json::from_str(&run(root, args, code)).unwrap()
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn pack(root: &Path, name: &str) {
    write(
        root,
        &format!("gnosis/{name}/index.md"),
        &format!("---\nokf_version: '0.3'\ntitle: {name}\nx-gnosis-owner: Team\n---\n# {name}\n"),
    );
}

fn rule(text: &str) -> String {
    format!("---\ntype: Rule\ntitle: Rule\n---\n# Rule\n\n{text}\n")
}

/// Two local packs and one import, pinned without fetching anything.
fn workspace(root: &Path) {
    fs::create_dir(root).unwrap();
    write(
        root,
        "gnosis.toml",
        "[sources.up]\ngit = 'https://example.org/up.git'\nbranch = 'main'\n\n\
         [packs.upstream]\nsource = 'up'\nrevision = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'\n",
    );
    for name in ["billing", "archive", "upstream"] {
        pack(root, name);
    }
    write(
        root,
        "gnosis/billing/retention.md",
        &rule("Keep invoices for at least 90 days."),
    );
    write(
        root,
        "gnosis/archive/retention.md",
        &rule("Keep invoices for more than 90 days."),
    );
    write(
        root,
        "gnosis/upstream/retention.md",
        &rule("Keep invoices for 60 days."),
    );
    write(
        root,
        "gnosis/upstream/copy.md",
        &rule("Keep invoices for 60 days."),
    );
}

fn pairs(report: &Value) -> Vec<(String, String, String)> {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let pack = |side: &str| {
                f[side]["path"]
                    .as_str()
                    .unwrap()
                    .split('/')
                    .nth(1)
                    .unwrap()
                    .to_owned()
            };
            (
                f["relation"].as_str().unwrap().to_owned(),
                pack("candidate"),
                pack("other"),
            )
        })
        .collect()
}

#[test]
fn audits_local_packs_against_everything_and_marks_imports() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    workspace(root);
    let report = json(root, &["check", "-o", "llm"], 0);
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["outcome"], "review");
    let c = &report["coverage"];
    assert_eq!(c["checked"], serde_json::json!(["archive", "billing"]));
    assert_eq!(c["imports"], serde_json::json!(["upstream"]));
    assert_eq!(c["complete"], true);
    let found = pairs(&report);
    // Conflicts come first; imports are compared, but import-only pairs aren't audited.
    assert!(
        found
            .iter()
            .all(|(_, a, b)| a != "upstream" || b != "upstream")
    );
    assert_eq!(found[0].0, "possible_conflict");
    assert!(found.iter().any(|(_, a, b)| a == "billing" && b == "upstream" || a == "upstream" && b == "billing"));
    let imported = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|f| [&f["candidate"], &f["other"]])
        .find(|p| p["path"].as_str().unwrap().starts_with("gnosis/upstream/"))
        .unwrap();
    assert_eq!(imported["import"], true);
    assert_eq!(imported["line"], 7);

    // --pack chooses what to check, --against what to compare with.
    let narrow = json(
        root,
        &[
            "check",
            "--pack",
            "billing",
            "--against",
            "archive",
            "--json",
        ],
        0,
    );
    assert_eq!(
        pairs(&narrow),
        [(
            "possible_conflict".into(),
            "billing".into(),
            "archive".into()
        )]
    );
    let upstream = json(root, &["check", "--pack", "upstream", "--json"], 0);
    assert!(
        pairs(&upstream)
            .iter()
            .any(|(r, a, b)| r == "duplicate" && a == "upstream" && b == "upstream")
    );

    // The limit keeps the most important findings and says how many there were.
    let limited = json(root, &["check", "--limit", "1", "-o", "llm"], 0);
    assert_eq!(limited["outcome"], "limited");
    assert_eq!(limited["findings"][0]["relation"], "possible_conflict");
    assert!(limited["coverage"]["findings"].as_u64().unwrap() > 1);
    let human = run(root, &["check", "--limit", "1"], 0);
    assert!(human.contains("gnosis/archive/retention.md:7"));
    assert!(human.contains("gnosis/upstream/copy.md:7  Rule  (import)"));
    assert!(human.contains("Use --limit 0 for all"));
    assert!(run(root, &["check", "--against", "nope"], 2).is_empty());
}

#[test]
fn a_broken_document_elsewhere_does_not_block_a_draft_check() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    workspace(root);
    write(
        root,
        "gnosis/archive/broken.md",
        "---\ntype: [\n---\n# Broken\n",
    );
    write(root, "draft.md", &rule("Keep invoices for 30 days."));
    let report = json(root, &["check", "--candidate", "draft.md", "--json"], 0);
    let skipped = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "check.skipped")
        .unwrap();
    assert_eq!(skipped["path"], "gnosis/archive/broken.md");
    assert_eq!(skipped["severity"], "warning");
    assert!(!report["findings"].as_array().unwrap().is_empty());

    // An in-place draft can be compared with another pack only.
    let report = json(
        root,
        &[
            "check",
            "--candidate",
            "gnosis/billing/retention.md",
            "--against",
            "archive",
            "--json",
        ],
        0,
    );
    assert_eq!(
        report["findings"][0]["other"]["path"],
        "gnosis/archive/retention.md"
    );
}

#[test]
fn lint_reports_lines_cross_pack_links_statuses_and_byte_order_marks() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    workspace(root);
    write(
        root,
        "gnosis/billing/links.md",
        "---\ntype: Reference\nstatus: approved\n---\n# Links\n\n\
         See [retention](../archive/retention.md), [gone](../archive/gone.md) and [x](../ghost/x.md).\n\n\
         Also [the old rule][old].\n\n[old]: ../archive/old.md\n",
    );
    fs::write(
        root.join("gnosis/archive/bom.md"),
        format!("\u{feff}{}", rule("Keep invoices for 120 days.")),
    )
    .unwrap();
    // add refuses packs with these links, so lint fails on them.
    let report = json(root, &["lint", "--json"], 1);
    let codes: Vec<_> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["code"].as_str().unwrap(), d["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        codes,
        [
            ("okf.status", 1),
            ("pack.unresolved-link", 7),
            ("pack.unresolved-link", 7),
            ("pack.unresolved-link", 9)
        ]
    );
    let human = run(root, &["lint"], 1);
    assert!(human.contains("gnosis/billing/links.md:7"));
    assert!(human.contains("\"ghost\", which is not installed"));
    let check = json(root, &["check", "--pack", "archive", "--json"], 0);
    assert!(check["findings"].as_array().unwrap().iter().any(|f| {
        f["candidate"]["path"] == "gnosis/archive/bom.md"
            || f["other"]["path"] == "gnosis/archive/bom.md"
    }));

    // Packs in gnosis/ form a workspace even before gnosis.toml exists.
    fs::remove_file(root.join("gnosis.toml")).unwrap();
    let report = json(root, &["lint", "--json"], 1);
    assert!(
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["code"] != "okf.reserved")
    );
}

#[test]
fn pairs_are_reported_once_and_other_packs_stay_out_of_the_way() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().join("project");
    workspace(root);
    // The import's copies sort first, the local copy last: the group is found
    // from both sides through different members.
    pack(root, "zeta");
    write(
        root,
        "gnosis/zeta/copy.md",
        &rule("Keep invoices for 60 days."),
    );
    let report = json(root, &["check", "--json", "--limit", "0"], 0);
    let sixty = |p: &Value| p["text"].as_str().unwrap().contains("60 days");
    let found = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| {
            let ends = [&f["candidate"], &f["other"]];
            ends.iter()
                .any(|p| p["path"] == "gnosis/billing/retention.md")
                && ends.iter().any(|p| sixty(p))
        })
        .count();
    assert_eq!(found, 1);

    // Packs that are only compared with are not linted.
    write(
        root,
        "gnosis/archive/broken.md",
        "---\ntype: [\n---\n# Broken\n",
    );
    let report = json(root, &["check", "--pack", "billing", "--json"], 0);
    assert_eq!(report["diagnostics"][0]["code"], "check.skipped");

    // Drafts in progress don't stop removing an unrelated import.
    fs::create_dir(root.join("gnosis/billing/drafts")).unwrap();
    run(root, &["remove", "upstream"], 0);
    assert!(!root.join("gnosis/upstream").exists());
}

#[test]
fn a_missing_project_directory_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let output = Command::new(env!("CARGO_BIN_EXE_gnosis"))
        .arg("-C")
        .arg(&missing)
        .arg("list")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no such directory"));
}

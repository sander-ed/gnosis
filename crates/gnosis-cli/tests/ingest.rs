#![cfg(feature = "ingest")]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::{TempDir, tempdir_in};

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gnosis"))
        .current_dir(root)
        .env("GNOSIS_STATE_DIR", root.with_file_name("state"))
        .env("GNOSIS_CACHE_DIR", root.with_file_name("cache"))
        .args(args)
        .output()
        .unwrap()
}

fn project() -> TempDir {
    let fixture = tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = fixture.path().join("project");
    fs::create_dir(&root).unwrap();
    for pack in ["risk", "reference"] {
        assert!(
            run(&root, &["create", pack, "--owner", "Credit"])
                .status
                .success()
        );
    }
    fs::write(root.join("policy.txt"), "Owner interview: retail loans").unwrap();
    fs::write(root.join("code.rs"), "days >= 90").unwrap();
    fs::write(
        root.join("gnosis/reference/default.md"),
        "---\ntype: Rule\n---\n# Default\n\nRetail loans default after more than 60 days.\n",
    )
    .unwrap();
    fixture
}

fn ingest(root: &Path, args: &[&str], success: bool) -> Value {
    let out = run(root, &[&["ingest", "--json"][..], args].concat());
    assert_eq!(out.status.success(), success, "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn submit(root: &Path, request: &Value, response: Value) -> Value {
    let mut reply = request["reply"].clone();
    reply["response"] = response;
    fs::write(
        request["reply_file"].as_str().unwrap(),
        serde_json::to_vec(&reply).unwrap(),
    )
    .unwrap();
    ingest(
        root,
        &["--resume", request["id"].as_str().unwrap(), "--reply"],
        true,
    )
}

fn start(root: &Path) -> Value {
    ingest(root, &["risk", "policy.txt", "code.rs"], true)
}

fn propose(root: &Path, start: &Value) -> Value {
    let author = submit(
        root,
        start,
        json!({
            "action":"clarify","expert":"Ada","intent":"Strictly over 90 days.",
            "implementation":"Inclusive in code.rs.","boundary":"Exactly 90 days.","expected":"Do not default."
        }),
    );
    submit(
        root,
        &author,
        json!({
            "action":"draft", "author":"Pat", "path":"rules/default.md", "type":"Rule",
            "title":"Default", "body":"Retail loans default after more than 90 days."
        }),
    )
}

fn review(root: &Path, request: &Value) -> Value {
    assert_eq!(request["stage"], "answer");
    assert!(request["question"].as_str().unwrap().contains("conflict"));
    assert!(request["accept_token"].is_null());
    let request = submit(
        root,
        request,
        json!({"action":"answer","expert":"Ada","answer":"The 60-day rule covers a different period. The new 90-day rule applies here."}),
    );
    assert_eq!(request["stage"], "review");
    assert!(request.get("sources").is_none());
    assert!(request.get("clarification").is_none());
    assert!(request["accept_token"].is_null());
    submit(
        root,
        &request,
        json!({
            "action":"review", "reviewer":"Lee", "outcome":"No default.",
            "reasoning":"Requires more than 90, unlike the reference pack.", "verdict":"pass"
        }),
    )
}

#[test]
fn overlap_is_visible_to_the_reader_without_requiring_a_conflict_answer() {
    let fixture = project();
    let root = fixture.path().join("project");
    fs::write(
        root.join("gnosis/reference/default.md"),
        "---\ntype: Reference\n---\n# Guidance\n\nRetail loans default after more than 90 days.\n",
    )
    .unwrap();
    let request = propose(&root, &start(&root));
    assert_eq!(request["stage"], "review");
    assert_eq!(request["check"]["findings"][0]["relation"], "overlap");
    assert!(request["question"].is_null());
    assert!(request["accept_token"].is_null());
}

#[test]
fn guided_file_handoff_rechecks_policy_and_local_packs_before_owner_publish() {
    let fixture = project();
    let root = fixture.path().join("project");
    let manifest = root.join("gnosis.toml");
    fs::write(&manifest, "[schema.Rule]\nfields = ['review.owner']\n").unwrap();
    let initial = start(&root);
    let id = initial["id"].as_str().unwrap();
    assert_eq!(initial["sources"].as_array().unwrap().len(), 2);
    assert!(!Path::new(initial["request_file"].as_str().unwrap()).starts_with(&root));
    let question = ingest(&root, &["--resume", id, "--ask", "Which loans?"], true);
    let clarified = submit(
        &root,
        &question,
        json!({"action":"answer","expert":"Ada","answer":"Retail only."}),
    );
    let repair = propose(&root, &clarified);
    assert_eq!(repair["stage"], "repair");
    assert_eq!(repair["check"]["coverage"]["queries"], 0);
    assert!(repair["check"]["findings"].as_array().unwrap().is_empty());
    assert!(!fixture.path().join("cache").exists());
    assert_eq!(
        repair["check"]["diagnostics"][0]["code"],
        "schema.missing-field"
    );
    assert_eq!(repair["exchanges"][0]["answer"], "Retail only.");
    let request = submit(
        &root,
        &repair,
        json!({
            "action":"draft", "author":"Pat", "path":"rules/default.md", "type":"Rule",
            "title":"Default", "body":"Retail loans default after more than 90 days.",
            "fields":{"review":{"owner":"Credit"}}
        }),
    );
    assert_eq!(request["repairs"], 1);
    assert_eq!(
        request["check"]["findings"][0]["other"]["path"],
        "gnosis/reference/default.md"
    );
    assert_eq!(
        request["check"]["findings"][0]["triggers"][0]["kind"],
        "duration"
    );
    let human = run(&root, &["ingest", "--resume", id]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("[more than 90 days]") && text.contains("[more than 60 days]"));
    assert!(!text.contains("Durations differ:"));
    let owner = review(&root, &request);
    let old_token = owner["accept_token"].as_str().unwrap();
    let candidate = root.join("gnosis/risk/rules/default.md");
    assert!(!candidate.exists());
    fs::write(root.join("gnosis/reference/notes.txt"), "updated").unwrap();
    let stale = ingest(&root, &["--resume", id, "--accept", old_token], false);
    assert!(
        stale["error"]
            .as_str()
            .unwrap()
            .contains("workspace changed")
    );
    let handoff: Value =
        serde_json::from_slice(&fs::read(owner["request_file"].as_str().unwrap()).unwrap())
            .unwrap();
    assert_eq!(handoff["stage"], "answer");
    assert!(handoff["accept_token"].is_null());
    let next = ingest(&root, &["--resume", id], true);
    let decision = review(&root, &next);
    assert_eq!(decision["clarification"]["expected"], "Do not default.");
    assert_ne!(decision["accept_token"], old_token);
    ingest(&root, &["--resume", id, "--accept", old_token], false);
    assert!(!candidate.exists());
    let token = decision["accept_token"].as_str().unwrap();
    let accepted = ingest(&root, &["--resume", id, "--accept", token], true);
    assert_eq!(accepted["stage"], "accepted");
    let published = fs::read_to_string(candidate).unwrap();
    assert_eq!(published, decision["draft"]["markdown"]);
    assert!(!published.contains("code.rs"));
    assert!(
        fs::read_to_string(root.join("gnosis/risk/index.md"))
            .unwrap()
            .contains("(rules/default.md)")
    );
    ingest(&root, &["--resume", id, "--accept", token], false);
}

#[test]
fn changed_evidence_and_closed_sessions_cannot_publish() {
    let fixture = project();
    let root = fixture.path().join("project");
    let owner = review(&root, &propose(&root, &start(&root)));
    let id = owner["id"].as_str().unwrap();
    fs::write(root.join("code.rs"), "days > 90").unwrap();
    let error = ingest(
        &root,
        &[
            "--resume",
            id,
            "--accept",
            owner["accept_token"].as_str().unwrap(),
        ],
        false,
    );
    assert!(error["error"].as_str().unwrap().contains("source changed"));
    fs::write(root.join("code.rs"), "days >= 90").unwrap();
    assert_eq!(ingest(&root, &["--resume", id], false)["stage"], "stale");
    for (flag, stage) in [("--reject", "rejected"), ("--cancel", "cancelled")] {
        let active = start(&root);
        let id = active["id"].as_str().unwrap();
        assert_eq!(ingest(&root, &["--resume", id, flag], true)["stage"], stage);
        ingest(&root, &["--resume", id, "--reply"], false);
    }
    assert_eq!(fs::read_dir(root.join("gnosis/risk")).unwrap().count(), 1);
}

#[test]
fn refuses_project_storage_and_edits_to_the_checked_private_copy() {
    let fixture = project();
    let root = fixture.path().join("project");
    let state = root.join("private");
    let result = Command::new(env!("CARGO_BIN_EXE_gnosis"))
        .current_dir(&root)
        .env("GNOSIS_STATE_DIR", &state)
        .args(["ingest", "risk", "policy.txt"])
        .output()
        .unwrap();
    assert!(!result.status.success() && !state.exists());
    let owner = review(&root, &propose(&root, &start(&root)));
    fs::write(owner["draft_file"].as_str().unwrap(), "Different text.").unwrap();
    let result = ingest(
        &root,
        &[
            "--resume",
            owner["id"].as_str().unwrap(),
            "--accept",
            owner["accept_token"].as_str().unwrap(),
        ],
        false,
    );
    assert!(result["error"].as_str().unwrap().contains("draft changed"));
    assert!(!root.join("gnosis/risk/rules/default.md").exists());
}

use gnosis_ingest::{Check, Reply, Session, Source, Stage};
use serde_json::{Value, json};

fn interview() -> Session {
    let mut s = Session::new(
        "fixture".into(),
        "/project".into(),
        "risk".into(),
        "Credit".into(),
        vec![Source {
            path: "/dump".into(),
            text: "if days >= 90".into(),
        }],
    );
    respond(
        &mut s,
        json!({
            "action":"clarify", "expert":"Ada", "intent":"More than 90 days",
            "implementation":"At least 90", "boundary":"Exactly 90", "expected":"No default"
        }),
        false,
    );
    s
}

fn reply(s: &Session, response: Value) -> Reply {
    serde_json::from_value(json!({"token": s.token().unwrap(), "response": response})).unwrap()
}

fn respond(s: &mut Session, response: Value, blocked: bool) {
    s.submit(reply(s, response), |_, _| {
        Ok(Check {
            snapshot: "v1".into(),
            blocked,
            conflicts: false,
        })
    })
    .unwrap();
    *s = serde_json::from_slice(&serde_json::to_vec(s).unwrap()).unwrap();
}

fn draft() -> Value {
    json!({"action":"draft","author":"Writer","path":"rule.md","type":"Rule","title":"Default",
        "body":"Default requires more than 90 days."})
}

fn review(reviewer: &str, verdict: &str) -> Value {
    json!({"action":"review","reviewer":reviewer,"outcome":"No default",
        "reasoning":"90 is not more than 90.", "verdict":verdict})
}

#[test]
fn replay_binds_review_and_acceptance_to_one_checked_revision() {
    let replay = || {
        let mut s = interview();
        let old = reply(&s, draft());
        respond(&mut s, draft(), false);
        assert!(s.submit(old, |_, _| unreachable!()).is_err());
        assert!(s.accept(&s.token().unwrap(), |_| unreachable!()).is_err());
        for name in [" writer ", "ADA"] {
            assert!(
                s.submit(reply(&s, review(name, "pass")), |_, _| unreachable!())
                    .is_err()
            );
        }
        respond(&mut s, review("Fresh reader", "pass"), false);
        s
    };
    let mut s = replay();
    let token = s.token().unwrap();
    assert_eq!(token, replay().token().unwrap());
    assert!(s.refresh(Check {
        snapshot: "v2".into(),
        blocked: false,
        conflicts: false,
    }));
    assert_eq!(s.stage(), Stage::Review);
    s.refresh(Check {
        snapshot: "v1".into(),
        blocked: false,
        conflicts: false,
    });
    respond(&mut s, review("Fresh reader", "pass"), false);
    assert!(s.accept(&token, |_| unreachable!()).is_err());
    s.accept(&s.token().unwrap(), |draft| {
        assert!(draft.markdown.contains("type: Rule"));
        Ok(())
    })
    .unwrap();
    assert_eq!(s.stage(), Stage::Accepted);
}

#[test]
fn hard_failures_and_review_revisions_share_a_budget_but_questions_do_not() {
    let mut s = interview();
    respond(&mut s, draft(), false);
    respond(&mut s, review("Peer", "revise"), false);
    for _ in 0..6 {
        s.ask("Which loans?".into()).unwrap();
        respond(
            &mut s,
            json!({"action":"answer","expert":"Ada","answer":"Retail"}),
            false,
        );
    }
    for _ in 0..3 {
        assert_eq!(s.stage(), Stage::Repair);
        respond(&mut s, draft(), true);
    }
    assert_eq!(s.stage(), Stage::Exhausted);
    assert!(s.submit(reply(&s, draft()), |_, _| unreachable!()).is_err());
    s.ask("What remains uncertain?".into()).unwrap();
    assert_eq!(s.stage(), Stage::Answer);
    s.close(Stage::Rejected).unwrap();
    assert!(s.ask("Reopen?".into()).is_err());
}

use super::*;

fn passage(path: &str, text: &str) -> Passage {
    Passage {
        path: path.into(),
        heading: String::new(),
        bytes: 0..text.len(),
        line: 1,
        row: false,
        text: text.into(),
        kind: "Rule".into(),
        subject: None,
        property: None,
        scope: None,
        effective: None,
        deprecated: false,
        replacement: None,
    }
}

fn put(index: &mut Index, p: Passage) {
    index.replace(&p.path.clone(), vec![p]);
}

#[test]
fn exact_keeps_contexts_and_prefers_live_copies() {
    let mut index = Index::default();
    let draft = passage("draft", "Lån ≥ 90 dager");
    let mut old = passage("a", "LA\u{30a}N  ≥\n90 dager");
    old.deprecated = true;
    put(&mut index, old);
    put(&mut index, passage("z", &draft.text));
    let mut scoped = passage("b", &draft.text);
    scoped.scope = Some("SMB".into());
    put(&mut index, scoped);
    let mut dated = passage("c", &draft.text);
    dated.effective = Some("2025".into());
    put(&mut index, dated);
    let mut headed = passage("d", &draft.text);
    headed.heading = "Boliglån".into();
    put(&mut index, headed);
    put(&mut index, passage("e", "Lån > 90 dager"));

    let result = index.query(&draft, 10);
    assert_eq!(result.hits.len(), 5);
    assert!(!result.truncated);
    assert_eq!(result.hits[0].passage.path, "z");
    assert_eq!(result.hits[0].copies, 2);
    assert_eq!(result.hits[0].locations[0].path, "a");
    assert_eq!(
        result
            .hits
            .iter()
            .filter(|h| h.reasons.contains(&"exact"))
            .count(),
        4
    );
    index.replace("z", vec![]);
    assert_eq!(index.query(&draft, 1).hits[0].passage.path, "a");
}

#[test]
fn audit_skips_only_its_own_span_and_bounds_large_clusters() {
    let mut index = Index::default();
    let mut copies: Vec<_> = (0..2_000)
        .map(|i| {
            let mut p = passage("rules", "Ikke tillatt");
            p.bytes = i * 20..i * 20 + p.text.len();
            p
        })
        .collect();
    let first = copies[0].clone();
    copies.reverse();
    index.replace("rules", copies);
    assert_eq!(index.passages().count(), 1);
    let (_, audit) = index.audit(5).next().unwrap();
    assert_eq!(audit.hits.len(), 1);
    assert_eq!(audit.hits[0].copies, 1_999);
    assert_eq!(audit.hits[0].passage.bytes.start, 20);
    assert_eq!(audit.hits[0].locations.len(), EXTRA_LOCATIONS);
    assert_eq!(audit.postings_visited, 2);
    // Every copy was counted; only the list of extra locations is short.
    assert!(!audit.truncated);
    assert!(index.query(&first, 0).hits.is_empty());
    put(&mut index, first.clone());
    assert!(index.query(&first, 5).hits.is_empty());
}

#[test]
fn audit_matches_fresh_queries_after_replacing_a_group_representative() {
    let mut index = Index::default();
    for (path, text) in [
        ("a", "Lån etter 90 dager"),
        ("b", "LÅN etter 90 dager"),
        ("c", "Lån etter 60 dager"),
        ("d", "Ikke lån etter 90 dager"),
    ] {
        put(&mut index, passage(path, text));
    }
    index.replace("a", vec![]);
    let expected: Vec<_> = index
        .passages()
        .map(|p| (&p.path, format!("{:?}", index.query(p, 1))))
        .collect();
    let actual: Vec<_> = index
        .audit(1)
        .map(|(p, hits)| (&p.path, format!("{hits:?}")))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn heading_and_typed_lookup_find_body_disjoint_evidence() {
    let mut index = Index::default();
    let mut draft = passage("draft", "Default after ninety days");
    draft.heading = "Retail".into();
    draft.subject = Some("loan".into());
    draft.property = Some("threshold".into());
    let mut heading = passage("z", "See manual");
    heading.heading = "Retail".into();
    put(&mut index, heading);
    put(&mut index, passage("a", "Retail contract"));
    put(&mut index, passage("b", "Seksti dager"));
    let mut typed = passage("c", "Seksti dager");
    typed.subject = Some("LOAN".into());
    typed.property = draft.property.clone();
    put(&mut index, typed);
    let result = index.query(&draft, 2);
    assert_eq!(result.hits[0].passage.path, "z");
    assert_eq!(result.hits[1].passage.path, "c");
    assert_eq!(result.hits[1].reasons, ["subject-property"]);
    assert!(result.truncated);
}

#[test]
fn bounded_search_retains_curated_changes_found_by_exhaustive_search() {
    for (base, changed, negated) in [
        (
            "Includes loans after 90 days",
            "Includes loans after 60 days",
            "Does not include loans after 90 days",
        ),
        (
            "Inkluderer lån etter 90 dager",
            "Inkluderer lån etter 60 dager",
            "Inkluderer ikke lån etter 90 dager",
        ),
    ] {
        let mut index = Index::default();
        let draft = passage("draft", base);
        for i in 0..1_000 {
            put(
                &mut index,
                passage(&format!("rule-{i:04}"), &format!("{base} segment {i}")),
            );
        }
        put(&mut index, passage("rule-0500", changed));
        put(&mut index, passage("rule-0501", negated));
        let bounded = index.query(&draft, 5);
        let all = index.retrieve(&draft, 5, usize::MAX, usize::MAX);
        assert!(bounded.truncated);
        assert!(bounded.postings_visited * 10 < all.postings_visited);
        for (text, reason) in [(changed, "changed-quantity"), (negated, "negation")] {
            assert!(all.hits.iter().any(|h| h.passage.text == text));
            assert!(
                bounded
                    .hits
                    .iter()
                    .any(|h| h.passage.text == text && h.reasons.contains(&reason))
            );
        }
    }
}

#[test]
fn matching_scope_survives_out_of_scope_quantity_extremes() {
    let mut index = Index::default();
    let mut draft = passage("draft", "Keep records for 90 days.");
    draft.scope = Some("retail".into());
    for i in 0..80 {
        let mut other = passage(
            &format!("other-{i}"),
            if i < 40 {
                "Keep records for 30 days."
            } else {
                "Keep records for 95 days."
            },
        );
        other.scope = Some(format!("business-{i}"));
        put(&mut index, other);
    }
    let mut actual = passage("target", "Keep records for 60 days.");
    actual.scope = draft.scope.clone();
    put(&mut index, actual);
    let result = index.query(&draft, 5);
    assert!(result.truncated);
    assert_eq!(result.hits[0].passage.path, "target");
    assert!(result.hits[0].reasons.contains(&"same-scope"));
}

#[test]
fn edits_moves_and_deletions_match_a_fresh_build_at_the_same_budget() {
    let mut index = Index::default();
    let mut fresh = Index::default();
    let draft = passage("draft", "Expiry after 30 days");
    let mut moved = passage("old", "Expiry after 15 days");
    moved.heading = "Legacy".into();
    put(&mut index, moved.clone());
    for i in 0..200 {
        put(
            &mut index,
            passage(&format!("{i}"), &format!("Expiry after 30 days batch{i}")),
        );
    }
    index.replace("old", vec![]);
    moved.heading = "Expiry".into();
    moved.path = "new".into();
    put(&mut index, moved.clone());
    put(&mut fresh, moved);
    for i in (0..200).rev().filter(|&i| i != 50) {
        put(
            &mut fresh,
            passage(&format!("{i}"), &format!("Expiry after 30 days batch{i}")),
        );
    }
    index.replace("50", vec![]);
    assert!(index.query(&passage("other", "Legacy"), 5).hits.is_empty());
    assert_eq!(
        format!("{:?}", index.query(&draft, 16)),
        format!("{:?}", fresh.query(&draft, 16))
    );
}

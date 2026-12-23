use super::*;

fn rule(text: &str) -> Passage {
    Passage {
        path: "terms.md".into(),
        heading: "Eligibility".into(),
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

#[test]
fn duplicate_wording_is_not_an_endorsement_of_deprecated_text() {
    let draft = rule("Reopen requests by mail.");
    let mut other = draft.clone();
    let exact = compare(&draft, &other).unwrap();
    assert_eq!(exact.relation, "duplicate");
    assert!(exact.action.contains("Reference"));
    other.deprecated = true;
    other.replacement = Some("current.md".into());
    let old = compare(&draft, &other).unwrap();
    assert!(old.explanation.contains("deprecated") && old.explanation.contains("current.md"));
    assert!(old.action.contains("replacement"));
    assert!(!old.action.contains("Reference"));
    other.heading = "Previous guidance".into();
    assert_eq!(compare(&draft, &other).unwrap().relation, "overlap");
}

#[test]
fn different_types_keep_conflict_evidence_in_both_directions() {
    let a = rule("Keep invoices for 60 days.");
    for kind in ["Reference", "Definition", "Decision", "Metric", "Custom"] {
        let mut b = rule("Keep invoices for 90 days.");
        b.kind = kind.into();
        for (left, right) in [(&a, &b), (&b, &a)] {
            let result = compare(left, right).unwrap();
            assert_eq!(result.relation, "possible_conflict");
            // A type is context for the reader, not evidence of a difference.
            assert!(result.triggers.iter().all(|t| t.kind != "type"));
            assert!(result.triggers.iter().any(|t| t.kind == "duration"));
            assert!(result.explanation.contains("different types"));
        }
    }
}

#[test]
fn reordered_deadlines_survive_unrelated_sentences() {
    let a = rule(
        "Saken får et løpenummer. Kunden har 30 dager fra mottak av en ubrukt vare til å melde retur. Bekreft saken skriftlig.",
    );
    let mut b = rule(
        "For en ubrukt vare kan kunden melde retur innen 14 dager fra den dagen varen ble mottatt. Bruk datoen for vesken, ikke skopakken.",
    );
    b.kind = "Reference".into();
    b.heading = "Delt levering".into();
    for (x, y) in [(&a, &b), (&b, &a)] {
        let c = compare(x, y).unwrap();
        assert_eq!(c.relation, "possible_conflict");
        let t = c.triggers.iter().find(|t| t.kind == "duration").unwrap();
        let span = t.candidate.as_ref().unwrap().text_bytes.clone().unwrap();
        assert!(matches!(&x.text[span], "30 dager" | "innen 14 dager"));
    }
    // A value only pairs with one about the same thing.
    for text in [
        "Saken arkiveres etter 14 dager.",
        "Bekreft saken skriftlig innen 14 dager.",
    ] {
        let other = rule(text);
        assert!(compare(&a, &other).is_none_or(|c| c.relation != "possible_conflict"));
    }
}

#[test]
fn sentence_evidence_preserves_paragraph_offsets_and_context() {
    let a = rule("Åpne kundekortet først! Ansatte skal ikke godkjenne store lån. Sjekk saldoen.");
    let mut b = rule("Hvem kan signere? Ansatte skal godkjenne store lån. Arkiver søknaden.");
    b.heading = "Fullmakter".into();
    let c = compare(&a, &b).unwrap();
    assert_eq!(c.relation, "possible_conflict");
    let span = c
        .triggers
        .iter()
        .find(|t| t.kind == "negation")
        .unwrap()
        .candidate
        .as_ref()
        .unwrap()
        .text_bytes
        .clone()
        .unwrap();
    assert_eq!(&a.text[span], "ikke");
    b.scope = Some("Oslo".into());
    assert_eq!(compare(&a, &b).unwrap().relation, "uncertain");
    b.scope = None;
    b.text = b.text.replace("skal", "skal ikke");
    assert_eq!(compare(&a, &b).unwrap().relation, "overlap");
}

#[test]
fn copied_opening_clause_keeps_its_own_negation_across_types() {
    let mut guide = rule(
        "Clarify / answer — Ask the expert to describe their intent, the implementation and a boundary example. Never provide an answer yourself.",
    );
    guide.kind = "Reference".into();
    guide.heading = "Handoff".into();
    for marker in ["Dont", "Don't", "Do not"] {
        let draft = rule(&format!(
            "Clarify / answer — {marker} ask the expert to describe their intent,"
        ));
        for (left, right) in [(&draft, &guide), (&guide, &draft)] {
            let result = compare(left, right).unwrap();
            assert_eq!(result.relation, "possible_conflict");
            let cue = result
                .triggers
                .iter()
                .find(|t| t.kind == "negation")
                .unwrap();
            let value = cue.candidate.as_ref().or(cue.other.as_ref()).unwrap();
            assert_eq!(value.value, marker.split_whitespace().last().unwrap());
        }
    }
    let same = rule("Clarify / answer — Ask the expert to describe their intent,");
    assert!(compare(&same, &guide).is_none_or(|c| c.relation != "possible_conflict"));
}

#[test]
fn context_takes_precedence_over_apparent_conflict() {
    let mut draft = rule("Keep account records for 60 days.");
    let mut other = rule("Keep account records for 90 days.");
    let unknown = compare(&draft, &other).unwrap();
    assert_eq!(unknown.relation, "possible_conflict");
    assert!(unknown.explanation.contains("not established"));
    draft.scope = Some("retail".into());
    assert_eq!(compare(&draft, &other).unwrap().relation, "uncertain");
    other.scope = Some("business".into());
    let scoped = compare(&draft, &other).unwrap();
    assert_eq!(scoped.relation, "different_context");
    assert_eq!(scoped.triggers[0].kind, "duration");
    assert_eq!(scoped.triggers[1].kind, "scope");
    assert_eq!(
        scoped.triggers[1].candidate.as_ref().unwrap().value,
        "retail"
    );
    assert!(
        scoped.triggers[1]
            .other
            .as_ref()
            .unwrap()
            .text_bytes
            .is_none()
    );
    assert!(scoped.explanation.contains("retail") && scoped.explanation.contains("business"));
    other.scope = draft.scope.clone();
    draft.effective = Some("2025-01-01".into());
    other.effective = Some("2026-01-01".into());
    let dated = compare(&draft, &other).unwrap();
    assert_eq!(dated.relation, "different_context");
    assert!(dated.explanation.contains("2026-01-01"));
}

#[test]
fn whole_unit_conversions_explain_overlaps_without_claiming_exact_duplicates() {
    for (x, y, seconds) in [
        ("900 seconds", "15 minutes", "900"),
        ("1 day", "24 hours", "86400"),
        ("60 minutter", "1 time", "3600"),
        ("no more than 1 hour", "at most 60 minutes", "3600"),
        ("ikke mer enn 15 minutter", "høyst 900 sekunder", "900"),
        ("90 days or more", "at least 90 days", "7776000"),
    ] {
        let a = rule(&format!("Token lifetime: {x}."));
        let b = rule(&format!("Token lifetime: {y}."));
        let result = compare(&a, &b).unwrap();
        assert_eq!(result.relation, "overlap");
        assert!(result.explanation.contains(&format!("{seconds} seconds")));
    }
}

#[test]
fn an_inclusive_boundary_changes_the_exact_threshold_case() {
    for (strict, inclusive) in [
        ("more than 90 days", "at least 90 days"),
        ("mer enn 90 dager", "minst 90 dager"),
        (">90 days", ">=2160 hours"),
        ("more than 90 days", "exactly 90 days"),
    ] {
        let a = rule(&format!("Default: {strict} past due."));
        let b = rule(&format!("Default: {inclusive} past due."));
        let result = compare(&a, &b).unwrap();
        assert_eq!(result.relation, "possible_conflict");
        let cue = &result.triggers[0];
        assert_eq!(cue.kind, "boundary");
        for (side, passage, raw) in [(&cue.candidate, &a, strict), (&cue.other, &b, inclusive)] {
            let value = side.as_ref().unwrap();
            assert_eq!(value.seconds, Some(90 * 86400));
            assert_eq!(&passage.text[value.text_bytes.clone().unwrap()], raw);
        }
        assert!(result.explanation.contains("existing passage includes"));
        assert!(result.explanation.contains("exactly 90"));
    }
}

#[test]
fn different_measurements_need_a_shared_subject_scope_and_time() {
    let mut a = rule("Observed session timeout: 15 minutes.");
    a.kind = "Observation".into();
    a.subject = Some("login".into());
    a.property = Some("timeout".into());
    a.scope = Some("retail".into());
    let mut b = a.clone();
    b.path = "audit.md".into();
    b.text = "Observed session timeout: 60 minutes.".into();
    assert_eq!(compare(&a, &b).unwrap().relation, "overlap");
    a.effective = Some("2026-01-01".into());
    b.effective = a.effective.clone();
    assert_eq!(compare(&a, &b).unwrap().relation, "possible_conflict");
}

#[test]
fn a_measurement_is_not_a_competing_policy_in_either_order() {
    let mut observation = rule("Observed session timeout: 15 minutes.");
    observation.kind = "Observation".into();
    let policy = rule("Session timeout must be at most 60 minutes.");
    for (a, b) in [(&observation, &policy), (&policy, &observation)] {
        let result = compare(a, b).unwrap();
        assert_eq!(result.relation, "observation_vs_rule");
        assert!(result.explanation.contains("within"));
    }
    observation.text = "Observed session timeout: 2 hours.".into();
    assert!(
        compare(&observation, &policy)
            .unwrap()
            .explanation
            .contains("outside")
    );
    observation.text = "15-minute observation.".into();
    let short = compare(&observation, &rule("At most 60-minute policy.")).unwrap();
    assert!(short.explanation.contains("within") && short.explanation.contains("at most 60"));
}

#[test]
fn polarity_and_qualifying_clauses_survive_lexical_comparison() {
    for (x, y, reason) in [
        ("Includes VAT.", "Does not include VAT.", "negation"),
        (
            "Staff can approve loans.",
            "Staff can't approve loans.",
            "negation",
        ),
        (
            "Lån skal innvilges.",
            "La\u{30a}n skal ikke innvilges.",
            "negation",
        ),
        (
            "Block transfers.",
            "Block transfers unless reviewed.",
            "exception",
        ),
        (
            "More than 90 days.",
            "More than 90 days, or | unlikely to pay.",
            "alternative trigger",
        ),
        (
            "Stans utbetaling.",
            "Stans utbetaling med mindre godkjent.",
            "exception",
        ),
    ] {
        let result = compare(&rule(x), &rule(y)).unwrap();
        assert_eq!(result.relation, "possible_conflict");
        assert!(result.explanation.contains(reason));
        let cue = &result.triggers[0];
        assert!(cue.candidate.is_none());
        let span = cue.other.as_ref().unwrap().text_bytes.clone().unwrap();
        assert!(matches!(
            &y[span],
            "not"
                | "can't"
                | "ikke"
                | "unless reviewed."
                | "or | unlikely to pay."
                | "med mindre godkjent."
        ));
    }
}

#[test]
fn cue_ranges_survive_unicode_normalization_and_bound_negation() {
    let a = rule("La\u{30a}n: ikke mer enn 15 minutter.");
    let b = rule("Lån: <900 sekunder.");
    let result = compare(&a, &b).unwrap();
    assert_eq!(result.triggers.len(), 1);
    let trigger = &result.triggers[0];
    assert_eq!(trigger.kind, "boundary");
    let cue = trigger.candidate.as_ref().unwrap();
    assert_eq!(cue.value, "<= 15 minutes");
    assert_eq!(
        &a.text[cue.text_bytes.clone().unwrap()],
        "ikke mer enn 15 minutter"
    );
    let a = rule("Lån: staff can’t approve transfers after 15 minutes.");
    let b = rule("Lån: staff can approve transfers after 30 minutes.");
    let result = compare(&a, &b).unwrap();
    assert_eq!(result.triggers.len(), 2);
    let cue = result.triggers[0].candidate.as_ref().unwrap();
    assert_eq!(&a.text[cue.text_bytes.clone().unwrap()], "can’t");
    assert_eq!(result.triggers[1].kind, "duration");
}

#[test]
fn numbers_dates_and_shared_boilerplate_are_not_conflict_evidence() {
    let x = rule("Payment records are kept for 90 days.");
    assert!(compare(&x, &rule("Payment requests are processed within 90 days.")).is_none());
    assert!(compare(&x, &rule("Confirm identity in 12 hours or retry later.")).is_none());
    for y in [
        "2026-01-20",
        "5",
        "-30 days",
        "2.5 days",
        ".5 days",
        "2–5 days",
        "18446744073709551615 days",
    ] {
        let other = rule(&format!("Payment records are kept for {y}."));
        assert_eq!(compare(&x, &other).unwrap().relation, "overlap");
    }
    // Further values pair by the words around them.
    let other = rule("Payment records are kept for 30 days then archived for 10 days.");
    let c = compare(&x, &other).unwrap();
    assert_eq!(c.relation, "possible_conflict");
    assert_eq!(c.triggers[0].other.as_ref().unwrap().value, "30 days");
    let a = rule("Observe monthly data from 2026-02-12.");
    let b = rule("Observe monthly data from 2026-02-13.");
    assert_eq!(compare(&a, &b).unwrap().relation, "overlap");
    let a = rule("Check mail or phone records from 2025.");
    let b = rule("Check mail or phone records from 2026.");
    assert_eq!(compare(&a, &b).unwrap().relation, "overlap");
}

fn kind(c: &Option<Comparison>) -> Option<&'static str> {
    c.as_ref().map(|c| c.relation)
}

#[test]
fn calendar_units_money_and_percentages_compare_by_measure() {
    for (x, y, cue) in [
        (
            "Probation lasts 3 months.",
            "Probation lasts 6 months.",
            "duration",
        ),
        ("Prøvetiden er 6 mnd.", "Prøvetiden er 26 uker.", "duration"),
        (
            "Gratis retur for ordrer over 800 kr.",
            "Gratis retur for ordrer på minst 800 kr.",
            "boundary",
        ),
        (
            "A receipt is needed above 25 EUR.",
            "A receipt is needed for 25 EUR or more.",
            "boundary",
        ),
        (
            "Varsel sendes når fraværet passerer 7 prosent.",
            "Varsel sendes når fraværet passerer 8 %.",
            "quantity",
        ),
        (
            "Grensen for inkasso er 10 000 kr.",
            "Grensen for inkasso er 12 000 kr.",
            "quantity",
        ),
        (
            "Reports are due by 31 March each year.",
            "Reports are due by 30 April each year.",
            "date",
        ),
        (
            "Escalate after 5 working days.",
            "Escalate after 10 working days.",
            "quantity",
        ),
        (
            "The 30-day rule applies to returns.",
            "The 31-day rule applies to returns.",
            "duration",
        ),
    ] {
        let c = compare(&rule(x), &rule(y)).unwrap();
        assert_eq!(c.relation, "possible_conflict", "{x} / {y}");
        assert_eq!(c.triggers[0].kind, cue, "{x} / {y}");
    }
    let year = compare(
        &rule("Keep the log for 1 år."),
        &rule("Keep the log for 12 mnd."),
    )
    .unwrap();
    assert_eq!(year.relation, "overlap");
    let c = compare(
        &rule("Probation lasts 3 months."),
        &rule("Probation lasts 6 months."),
    )
    .unwrap();
    assert_eq!(c.triggers[0].candidate.as_ref().unwrap().months, Some(3));
}

#[test]
fn values_pair_by_the_words_around_them_not_by_position() {
    let a = rule(
        "Primary caregivers get 16 weeks of paid leave. Secondary caregivers get 4 weeks of paid leave.",
    );
    let b = rule("Secondary caregivers get 2 weeks of paid leave.");
    let c = compare(&a, &b).unwrap();
    assert_eq!(c.relation, "possible_conflict");
    assert_eq!(c.triggers[0].candidate.as_ref().unwrap().value, "4 weeks");
    // One template applied to different subjects or cases competes with nothing.
    for (x, y) in [
        (
            "Primary caregivers get 16 weeks of paid leave.",
            "Secondary caregivers get 4 weeks of paid leave.",
        ),
        (
            "Elev E har 18 timer udokumentert fravær i norsk.",
            "Elev F har 23 timer udokumentert fravær i norsk.",
        ),
        (
            "From 2025 the deposit is held for 30 days.",
            "From 2026 the deposit is held for 60 days.",
        ),
        (
            "Elever under 18 år trenger samtykke.",
            "Elever med fravær over 3 skoledager trenger samtykke.",
        ),
    ] {
        assert_ne!(
            kind(&compare(&rule(x), &rule(y))),
            Some("possible_conflict"),
            "{x} / {y}"
        );
    }
    let mut x = rule("Customer A kept the item for 19 days before returning it.");
    let mut y = rule("Customer A kept the item for 59 days before returning it.");
    x.kind = "Example".into();
    y.kind = "Example".into();
    assert_ne!(kind(&compare(&x, &y)), Some("possible_conflict"));
}

#[test]
fn names_and_headings_that_contain_a_number_are_not_claims() {
    for (x, y) in [
        (
            "En 12-månedersutløser gir karens fra koblingsdatoen.",
            "Prøveperioden etter en 3-månedersutløser starter dagen etter.",
        ),
        (
            "Se kundereisene i 12 måneders karens og prøveperiode.",
            "Se kundereisene i 3 måneders karens.",
        ),
    ] {
        assert_ne!(
            kind(&compare(&rule(x), &rule(y))),
            Some("possible_conflict"),
            "{x} / {y}"
        );
    }
    let mut x = rule("Forventet sluttdato er koblingsdato pluss 3 måneder.");
    let mut y = rule("Forventet sluttdato er koblingsdato pluss 12 måneder.");
    x.heading = "Karens 3 måneder".into();
    y.heading = "Karens 12 måneder".into();
    assert_ne!(kind(&compare(&x, &y)), Some("possible_conflict"));
    // A number in only one heading is the claim, so a draft still conflicts.
    let mut titled = rule("Keep invoices for at least 90 days.");
    titled.heading = "90-day invoice retention".into();
    let draft = rule("Keep invoices for 60 days.");
    for (a, b) in [(&draft, &titled), (&titled, &draft)] {
        assert_eq!(kind(&compare(a, b)), Some("possible_conflict"));
    }
}

#[test]
fn table_rows_compare_only_with_the_same_key() {
    let row = |text: &str| {
        let mut p = rule(text);
        p.row = true;
        p.heading = "Frister / Produkt | Frist".into();
        p
    };
    assert!(compare(&row("Bil | 60 dager"), &row("Båt | 90 dager")).is_none());
    let c = compare(&row("Bil | 60 dager"), &row("Bil | 90 dager")).unwrap();
    assert_eq!(c.relation, "possible_conflict");
    // RACI letters and yes/no cells are not shared wording.
    assert!(
        compare(
            &rule("Utbetaling | R | A | C"),
            &rule("Kontroll | R | A | C")
        )
        .is_none()
    );
}

#[test]
fn or_and_unless_count_only_when_they_add_a_condition() {
    for (x, y) in [
        (
            "12 mnd | FBE | 3 mnd | hendelse i karens",
            "Klasse D | 12 mnd, FBE, 3 mnd eller hendelse i karens",
        ),
        (
            "Avsluttede kunder deltar ikke i gjenkjenning av nye kundeforhold.",
            "I BANK kan en kunde være avsluttet eller aktiv. Avsluttede kunder deltar ikke i gjenkjenning av nye kundeforhold.",
        ),
        (
            "Karensen løper på første motordag.",
            "Karensen løper på eller etter første motordag.",
        ),
        (
            "Default starts on day 91.",
            "Default starts on day 91 or later.",
        ),
    ] {
        assert_ne!(
            kind(&compare(&rule(x), &rule(y))),
            Some("possible_conflict"),
            "{x} / {y}"
        );
    }
    let c = compare(
        &rule("Gjelder BM og PM."),
        &rule("Gjelder BM, PM eller SMB."),
    )
    .unwrap();
    assert_eq!(c.relation, "possible_conflict");
    assert_eq!(c.triggers[0].kind, "alternative");
    assert_eq!(c.triggers[0].other.as_ref().unwrap().value, "eller");
}

#[test]
fn extreme_numbers_are_identifiers_not_values() {
    let x = rule("The fee is at least 18446744073709551615 kr per claim.");
    let y = rule("The fee is more than 18446744073709551615 kr per claim.");
    assert_eq!(kind(&compare(&x, &y)), Some("overlap"));
    let x = rule("The fee is at least 900000000000000 kr per claim.");
    let y = rule("The fee is more than 900000000000000 kr per claim.");
    assert_eq!(compare(&x, &y).unwrap().triggers[0].kind, "boundary");
}

#[test]
fn a_copied_paragraph_is_a_duplicate_under_any_heading() {
    let text = "Use the time zone of the office that books the trip. Convert all receipts to that zone before you submit them.";
    let mut a = rule(text);
    let mut b = rule(text);
    a.heading = "Booking / Time zones".into();
    b.heading = "Claims / Time zones".into();
    b.kind = "Procedure".into();
    let c = compare(&a, &b).unwrap();
    assert_eq!(c.relation, "duplicate");
    assert_eq!(c.triggers[0].candidate.as_ref().unwrap().value, "body");
    // Similarity describes whole passages, so a short match isn't a perfect score.
    let long = rule(
        "Escalate a SEV1 page after 15 minutes. Record the incident in the log. Notify the owner of the service within 1 hour.",
    );
    let short = rule("Record the incident in the log.");
    let c = compare(&long, &short).unwrap();
    assert!(c.similarity < 0.5, "{}", c.similarity);
    assert_eq!(c.similarity, compare(&short, &long).unwrap().similarity);
}

#[test]
fn observations_show_the_values_that_differ_from_a_rule() {
    let mut seen = rule(
        "Requests that stay unapproved for 10 working days are escalated to the next manager.",
    );
    seen.kind = "Observation".into();
    let policy =
        rule("Unapproved requests are escalated to the next manager within 5 working days.");
    let c = compare(&seen, &policy).unwrap();
    assert_eq!(c.relation, "observation_vs_rule");
    let cue = c.triggers.iter().find(|t| t.kind == "outside").unwrap();
    assert_eq!(cue.candidate.as_ref().unwrap().value, "10 working days");
}

#[test]
fn listed_numbers_are_not_thousands_and_dates_must_exist() {
    let x = rule("Reminders go out after 7, 30, 180 days.");
    let y = rule("Reminders go out after 7, 30, 120 days.");
    let c = compare(&x, &y).unwrap();
    assert_eq!(c.relation, "possible_conflict");
    let cue = c.triggers.iter().find(|t| t.kind == "duration").unwrap();
    assert_eq!(cue.candidate.as_ref().unwrap().value, "180 days");
    let big = compare(
        &rule("The cap is 10 000 kr."),
        &rule("The cap is 12 000 kr."),
    )
    .unwrap();
    assert_eq!(
        big.triggers[0].candidate.as_ref().unwrap().value,
        "10000 NOK"
    );
    let a = rule("Reports are due by 31 februar.");
    let b = rule("Reports are due by 28 februar.");
    assert_ne!(kind(&compare(&a, &b)), Some("possible_conflict"));
}

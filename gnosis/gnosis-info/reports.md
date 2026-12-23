---
type: Reference
title: Interpret lint, conflict cues and machine reports
status: draft
---
# Interpret lint, conflict cues and machine reports

Start with `gnosis lint` for structure and project requirements. It does not search for similar text. Use `gnosis lint --candidate draft.md --pack NAME` for an external draft, or `gnosis lint --overlap --pack NAME` to compare installed passages. Repeat `--pack` to select several relevant packs. Without a filter, even guide packs may appear. A passage in this guide is not evidence for a business rule.

## Read a pair

Run `gnosis demo` for a disposable example. Brackets mark the wording used by a rule, not a proposed edit. A is the candidate, B the retrieved passage. In an overlap audit both are installed passages; order does not confer authority. A dash in a cue row means no cue on that side; `?` means unknown context.

```text
possible conflict  scope: ?  effective: ?
  boundary: A >= 90 days  |  B > 90 days
  A  Retail loans default after [at least 90 days].
  B  Retail loans default after [more than 90 days].
```

At 89 days neither threshold is met; at 90 only A is met; at 91 both are met. Ask the owner what should happen on day 90 for the same population and period. Do not infer that the draft is newer policy, or that missing scope labels match.

## What the labels mean

- `duplicate`: same type, heading and extracted text. Check authority and applicability before suggesting a link.
- `overlap`: shared words, a subject/property key or comparable quantities. Not necessarily equivalent. Equal durations such as 900 seconds and 15 minutes can still have different conditions.
- `possible_conflict`: a wording cue differs. Check the highlighted amount, operator, negation, exception or alternative. Read the entire original, especially qualifications outside the excerpt.
- `observation_vs_rule`: observed behavior versus a prescription. `within` or `outside` compares a measurement to a bound only if they measure the same thing. It does not make the measurement policy.
- `different_context`: declared subject, property, scope or effective labels differ. Both may apply. `uncertain`: a label exists only on one side. Resolve context before merging. These labels can override a wording conflict while leaving its cues visible.

## Choose a representation

`lint` and `demo` accept `--output human`, `md`, `json` or `llm` (short form `-o`). Markdown is for sharing after reviewing sensitivity. `--json` is the full versioned JSON report, including fixed explanations, actions and additional locations. `-o llm` is compact JSON for a reader, not a model call. It omits explanatory prose, duplicate locations and cache statistics. Neither format sends data anywhere.

Read `outcome`, `diagnostics` and `coverage` first. A structural error blocks the check. Warnings and experimental wording findings are advisory. Exit 0 includes review and limited results, 1 indicates blocking diagnostics, 2 means invalid invocation or no completed check. `coverage.truncated` or `complete: false` means do not claim full coverage. Even an untruncated search is not proof of agreement. Check selected packs, query and comparison counts. The preview compares at most 32 groups per passage and reports at most 128 findings. Its English and Bokmål heuristics do not resolve arbitrary SQL, translations, compound constraints or all paraphrases.

For each finding, separate `reasons` (why search retrieved the pair, such as `bm25`, `exact` or `changed-quantity`) from `triggers` (what the comparison actually used). Each trigger has a `kind` and paired `candidate` and `other` cues. `value` is a label or normalized expression; `seconds` allows unit comparison. A null side is absent, not false. `duration` compares amounts, `boundary` compares operators at an equal amount, and `equal_duration` records a shared amount. `negation`, `exception` and `alternative` identify language cues. Check `deprecated` against the declared replacement.

`candidate` and `other` on the finding carry the path, heading, extracted text and context. Passage `bytes` address the original Markdown; cue `text_bytes` address the extracted `text` only. Both are zero-based UTF-8 byte ranges with an exclusive end. Use the same snapshot. Do not add the offsets together: Markdown formatting may be gone. `copies` counts grouped occurrences, not independent sources. Return the two citations, the smallest distinguishing example and one [question for the expert](authoring.md), not a verdict.

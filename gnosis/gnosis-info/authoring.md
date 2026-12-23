---
type: Reference
title: Interview the author and turn evidence into a draft
status: draft
---
# Interview the author and turn evidence into a draft

The author shapes the text, a business expert clarifies meaning, and the owner decides whether to adopt it. Ask who can settle disputed behavior if that is unclear. Reuse facts already supplied. Do not ask someone to decide a formatting detail the project already settles.

## Investigate before drafting

1. Agree on the question the pack should let a new reader answer. Identify its audience, scope, owner and exclusions. Check the [local schema](schema.md) and existing definitions before proposing a new one.
2. Break a context dump into claims. Record privately for each: exact source and revision or date, what it says, who or what it covers, and whether it is intended, observed or uncertain. Compare current code, old code, documentation and expert accounts. Code is evidence of implementation, not proof of policy. Three copies of one source are not independent votes.
3. Resolve what you can from authorized material. Show the expert only consequential gaps, in short related batches. State the competing readings neutrally, cite both, and ask for the outcome on a concrete example. Follow up on exceptions, alternative triggers and when the answer changes. Repeat until the rule is actionable or explicitly unresolved.

Example: a job uses `elapsed >= 24h` but the handbook says “more than 24 hours.” Ask: “For an unrenewed equipment loan exactly 24 hours overdue, should the late flag be on or off? Does the same answer apply at every branch, and since when?” If the expert says different branches use different rules, preserve both scopes. If the answer is unknown, name the open question and who can resolve it. Do not select the newest or most frequent text.

## Propose the smallest useful change

- Same claim and context: link to the authoritative concept instead of copying it. Keep enough context for the pack to stand alone.
- Different scope, period or purpose: retain both and make the distinction explicit. Keep deployed behavior in an `Observation` separate from a proposed `Rule`.
- Actual replacement: identify affected references and confirm the transition with the owner before marking anything deprecated. Do not edit an import.

Offer the author a short proposed passage plus its boundary case, supporting paths and unresolved questions. Keep interview notes and confidential evidence out of distributable Markdown. Preserve the language and terms used by the project. Never mark a draft verified on someone else’s behalf.

## Check before applying

For an external draft use `gnosis lint --candidate draft.md --pack NAME -o llm`. For a revision add `--replaces NAME/rules/example.md` to resolve relative links at that location and exclude only the old document. Review [the findings](reports.md) with the author. For a new pack or concept, when local writing is requested:

```sh
gnosis create equipment --owner "Library services" -d "Equipment loan rules"
gnosis new equipment rules/late-returns --type Rule --title "Late equipment returns" --body "Draft wording supplied by the author."
gnosis lint
gnosis lint --overlap --pack equipment
```

Use real confirmed wording and fill required metadata and sections, not the placeholder. `new` creates a draft and links it; it never replaces an existing concept. For a guided new concept, use [ingest](ingest.md) instead of pre-creating the target file.

Have an independent reader apply the draft to an unseen boundary case without being told the intended answer. If predictions diverge, clarify and recheck. Finish with a concise handoff: **proposed change**, **evidence**, **open decision**, **checks and limits**. Separate what changed on disk from what is merely proposed. A successful check is not approval.

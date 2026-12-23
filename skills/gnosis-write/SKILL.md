---
name: gnosis-write
description: Write or edit concepts in Gnosis knowledge packs so they follow the pack schema and stay checkable. Use when adding, moving, splitting or rewording Markdown under gnosis/PACK/.
---

# Write Gnosis concepts

## Before writing

1. `gnosis list` shows the packs. Read the pack's `index.md`, and `gnosis/gnosis-info/schema.md` if it is installed.
2. Search the packs for the subject first. If another concept already states the rule, link to it and add only what is new here.
3. Only edit local packs. Imported packs (under `[packs]` in `gnosis.toml`) are overwritten by `gnosis sync`.

## Create or edit

```sh
gnosis new PACK rules/late-returns --type Rule --title "Late equipment returns"
```

`new` writes a draft and links it from the pack index. You can also write the file yourself; then add a link to it in an index.

```markdown
---
type: Rule
title: Late equipment returns
description: When an equipment loan counts as late.
status: draft
sources:
  - resource: https://intranet.example/loan-policy
---
# Late equipment returns

A loan is late more than 24 hours after its due time, unless it was renewed before then.

## Boundary

Exactly 24 hours overdue is not late.
```

Pick the type by what the text does: `Rule` or `Policy` (what should happen), `Definition`, `Procedure`, `Decision`, `Observation` (what a system actually does), `Example` (a worked case), `Reference` or `Explanation`. If `gnosis.toml` has `[schema.*]` tables, use only those types and their required fields and headings.

## Write so it can be checked

- One claim per paragraph, with its conditions, alternatives and exceptions in the same sentence.
- Numbers with units: `90 days`, `3 mnd`, `800 kr`, `10 %`, `31 March`. Say what happens at exactly the boundary.
- Tables: put the key in the first column, one row per key.
- Cases with their own dates and values go in `type: Example` documents.
- `status` is `draft`, `stable` or `deprecated`. To move or retire a concept, keep the old file with `status: deprecated` and `superseded_by: new/path.md`.
- Link to other packs with relative paths (`../other-pack/rules/x.md`); the target must exist.

## Check

```sh
gnosis lint --pack PACK
gnosis check --candidate gnosis/PACK/rules/late-returns.md -o llm
```

Resolve lint errors. For each `possible_conflict`, compare both passages; if they disagree and you can't tell which is right, ask the owner instead of rewriting either. For a `duplicate` or a close `overlap`, link to the existing text instead of repeating it.

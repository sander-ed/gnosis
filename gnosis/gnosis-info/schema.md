---
type: Reference
title: Read the pack, concept and project schemas
status: draft
---
# Read the pack, concept and project schemas

A pack is one standalone OKF 0.3 Markdown bundle under `gnosis/NAME/`. Its root `index.md` is the entry point, not a concept. For a distributable Gnosis pack give the root a nonempty `x-gnosis-owner` and link the concepts. The owner label is not proof of identity. Example index:

```markdown
---
okf_version: "0.3"
title: Equipment loans
description: Library equipment only; excludes books.
x-gnosis-owner: Library services
---
# Equipment loans

- [Late returns](rules/late-returns.md)
```

Use lowercase hyphen-separated names. `index.md` and `log.md` are reserved at any depth; only the root index may have frontmatter among those files. Link relative to the referencing file. A leading slash refers to the bundle root. A link does not install another pack. Do not depend on files outside the bundle for its meaning.

## A concept is a typed Markdown file

Put YAML between `---` lines at the start of a UTF-8 `.md` file. A nonempty string `type` identifies a concept. A note without it is skipped with a warning, not promoted to a rule. Title, status, evidence and context are helpful, not universally required. Preserve unknown types, keys, nested data and unrelated formatting when editing.

Example `rules/late-returns.md` (fictional, not project policy):

```markdown
---
type: Rule
title: Late equipment returns
status: draft
x-gnosis-subject: equipment-loan
x-gnosis-property: late-return
x-gnosis-scope: city-library
x-gnosis-effective: "2026-01-01"
---
# Late equipment returns

At the city library, an equipment loan is late more than 24 hours after its due time, unless a renewal was approved before that time.

## Boundary

Exactly 24 hours overdue is not late. One minute later it is late without a qualifying renewal.
```

Use `Definition` for meaning, `Rule` for intended behavior, `Observation` for what was seen, `Decision` for a choice and rationale, `Metric` for a calculation with grain, population and units, and `Reference` for supporting material. These are conventions, not a closed enum. Keep one independently referenceable claim per concept where practical. Keep a condition, its units, exceptions and alternative triggers together. Use headings for context, not as a substitute for the claim.

`x-gnosis-subject` names the entity, `x-gnosis-property` the measure or attribute, `x-gnosis-scope` the applicable population and `x-gnosis-effective` the period label. Reuse established strings. These are compared as labels, not inferred time intervals or population hierarchies. Missing means unknown. Never invent values just to make a check pass.

## Read the local profile

The single project `gnosis.toml` also permits a profile. For example:

```toml
[schema.Rule]
fields = ["title", "x-gnosis-scope"]
sections = ["Boundary"]
```

For this exact type the named fields must be present and nonempty and the heading text must match exactly. A dotted name such as `review.owner` can refer to a nested value. A heading alone does not prove its contents are useful. Project rules apply to local concepts and candidates, not installed imports or `gnosis lint PATH` on a standalone bundle. Do not silently change the profile to fit a draft.

## Trace a claim

A Markdown link navigates; `sources: [{resource: "../evidence/audit.md"}]` attributes evidence. Use real, shareable references. `status: deprecated` together with `superseded_by: new-rule.md` declares a replacement. Check the target, scope and effective period; report missing targets or cycles rather than guessing. `stale_after` is a review reminder, not a claim that the text is false. A tool-created draft is not verified. See [working with authors](authoring.md).

---
type: Reference
title: Pack schema
status: stable
sources:
  - resource: https://github.com/sander-ed/gnosis/blob/main/docs/usage.md
---
# Pack schema

A pack is an OKF 0.3 bundle in `gnosis/NAME/`. Names are lowercase words joined by single hyphens. Everything is plain Markdown with YAML frontmatter; `gnosis lint` checks it.

## Pack index

`gnosis/NAME/index.md` is the only file with pack metadata. It links every concept, directly or through folder indexes.

```markdown
---
okf_version: "0.3"
title: Equipment loans
description: Library equipment only; excludes books. Use for loan periods and fees.
x-gnosis-owner: Library services
---
# Equipment loans

- [Late returns](rules/late-returns.md)
- [Rules](rules/index.md)
```

| Field | Required | Meaning |
| --- | --- | --- |
| `okf_version` | yes | `"0.3"` |
| `x-gnosis-owner` | yes | Who decides what the pack says. Free text. |
| `title` | recommended | Display name. |
| `description` | recommended | One sentence: scope, and when a reader should use the pack. |

Folder `index.md` files and `log.md` have no frontmatter. Hidden files, symlinks and executables are not part of a pack.

## Concepts

Any other `.md` file is a concept. Only `type` is required; a file without it is a note and is skipped.

| Field | Meaning | Checked by |
| --- | --- | --- |
| `type` | Kind of concept, see below. | lint, check |
| `title` | Display name and index label. | check (heading context) |
| `description` | One sentence for indexes and search. | — |
| `status` | `draft`, `stable` (default) or `deprecated`. Other values warn, and OKF readers treat them as not current. | lint |
| `superseded_by` | Path of the replacement, with `status: deprecated`. | lint, check |
| `sources` | List of `{resource, title, id}`. A resource is a URL, a path in the pack, or a free-text scope such as `all orders in 2026`. | lint |
| `resource` | URL or pack path of the asset the concept describes. A bare name such as `SALES.ORDERS` is read as a missing path; use a URL or name it in the title. | lint |
| `stale_after` | Review date (`2026-09-30`). Due is not wrong. | lint |
| `x-gnosis-subject`, `x-gnosis-property` | What the claim is about, e.g. `equipment-loan` / `late-return`. | check |
| `x-gnosis-scope`, `x-gnosis-effective` | Where and from when it applies, e.g. `city-library` / `"2026-01-01"`. | check |

## Types

Use a small, fixed set per project. `gnosis check` compares all types with each other, and treats three specially:

| Type | Use for | In `check` |
| --- | --- | --- |
| `Rule` or `Policy` | What should happen. | Prescribes behavior. |
| `Observation` | What a system or process actually does. | Compared with rules as `observation_vs_rule`. |
| `Example` | A worked case with its own dates and values. | Two examples never compete on values. |
| `Definition` | What a term means. | Text only. |
| `Procedure` or `Playbook` | Steps to follow. | Text only. |
| `Decision` | A choice and its reason. | Text only. |
| `Reference` or `Explanation` | Lookup tables, background. | Text only. |

## Writing for readers and for `check`

- One claim per paragraph. Keep its conditions, alternatives and exceptions in the same sentence.
- Write numbers with units: `90 days`, `3 mnd`, `800 kr`, `10 %`, `31 March`.
- Put the key in the first column of a table; rows with different keys are never compared.
- Link to the concept that owns a rule instead of repeating it. Keep only the local procedure.
- Name values in the heading only when the page is about that value, such as `# 3-month grace period`.
- State the boundary: what happens at exactly the threshold.

## Project schema

`gnosis.toml` can require fields and headings for local concepts. Imports keep their own rules.

```toml
[schema.Rule]
fields = ["title", "description"]
sections = ["Boundary"]

[schema.Definition]
fields = ["title", "description"]

[schema.Observation]
fields = ["title", "sources"]

[schema.Example]
[schema.Procedure]
[schema.Decision]
```

Once a project declares a schema, `gnosis lint` warns about any other type (`schema.unknown-type`), which catches typos such as `type: rule`. An empty table declares a type without requirements.

## Lineage

Attribute evidence with `sources[].resource`. Follow `superseded_by` on deprecated concepts. Keep a moved concept as a short deprecated page that points to its new path.

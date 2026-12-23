---
type: Reference
title: Pack schema
status: stable
sources:
  - resource: https://github.com/sander-ed/gnosis/blob/v0.4.1/docs/usage.md
---
# Pack schema


Each `gnosis/NAME/` is an OKF 0.3 bundle. Use lowercase hyphenated names. Its root `index.md` links concepts.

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

## Concepts

Reserve `index.md` and `log.md`. Concepts require a nonempty YAML `type`. Example `rules/late-returns.md`:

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

An equipment loan is late more than 24 hours after its due time unless renewed before that time.

## Boundary

Exactly 24 hours overdue is not late. One minute later it is late without a qualifying renewal.
```

Subject and property identify the claim. Scope and effective period distinguish contexts by label, not by calculating interval overlap.

## Project requirements

In `gnosis.toml`, require nonempty fields and exact headings for local concepts and candidates, not imports:

```toml
[schema.Rule]
fields = ["title", "x-gnosis-scope"]
sections = ["Boundary"]
```

## Lineage

Attribute evidence with `sources[].resource`. Follow `superseded_by` on deprecated concepts. `stale_after` requests review, not automatic rejection.

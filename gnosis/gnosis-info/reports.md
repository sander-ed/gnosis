---
type: Reference
title: Check reports
status: stable
sources:
  - resource: https://github.com/sander-ed/gnosis/blob/v0.4.1/crates/gnosis-cli/src/report.rs
---
# Check reports


`gnosis lint` validates structure, links and requirements. `gnosis check` compares sentences and passages across packs and types.

```sh
gnosis lint
gnosis check
gnosis check --pack equipment --pack service
gnosis check --candidate draft.md --replaces equipment/rules/late-returns.md -o llm
```

For revisions, `--replaces` resolves links at the intended location and excludes that document, not identical wording elsewhere.

## Interpret evidence

Run `gnosis demo`. A is the candidate, B the retrieved passage. Brackets highlight cues.

```text
possible conflict  scope: ?  effective: ?
  boundary: A >= 90 days  |  B > 90 days
```

At day 90 only A applies. A `possible_conflict` needs a [business decision](authoring.md), not an automatic rewrite.

## Machine output

Use `--json` for full evidence, `-o md` for Markdown or `-o llm` for compact JSON without model calls.

`reasons` explain retrieval; `triggers` explain comparison. Passage `bytes` address original Markdown. Cue `text_bytes` address extracted text.

Exit 0 can include findings. Inspect `coverage.truncated`. Even complete searches can miss paraphrases.

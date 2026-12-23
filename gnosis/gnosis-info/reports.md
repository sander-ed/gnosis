---
type: Reference
title: Check reports
status: stable
sources:
  - resource: https://github.com/sander-ed/gnosis/blob/main/crates/gnosis-cli/src/report.rs
---
# Check reports

`gnosis lint` validates structure, links and project requirements. `gnosis check` compares wording across packs and suggests where text repeats or may disagree. Neither decides which text is right.

```sh
gnosis lint
gnosis check -o llm
gnosis check --pack equipment --against service
gnosis check --candidate draft.md --replaces equipment/rules/late-returns.md -o llm
```

By default `check` audits every locally authored pack against all installed packs, including imports. `--pack` chooses what to audit, `--against` what to compare with. With `--candidate`, the draft is compared and `--pack` means the same as `--against`. Exit 0 means checked, even with findings; 1 means invalid documents; 2 means nothing was checked.

## Relations

Findings are ranked by relation in this order, then by `similarity`: the share of content words the two passages have in common, from 0 to 1.

| Relation | Meaning | Usual action |
| --- | --- | --- |
| `possible_conflict` | Similar wording with a different value, bound, negation, alternative or exception. | Settle it only if the packs do, e.g. one side is deprecated or a decision replaces it. Otherwise ask the owner. |
| `uncertain` | A possible conflict where one side has scope or effective-date labels and the other doesn't. | Clarify the context. |
| `different_context` | A possible conflict between differently labeled scopes or dates. | Check whether both can apply. |
| `observation_vs_rule` | An observation and a rule about the same thing. | If the values differ, report the gap: fix the system or the rule. |
| `duplicate` | The same text in two places: same heading, or a copied paragraph of some length. | Keep it where it belongs and link to it. |
| `overlap` | Related wording. | Link if it repeats the same content; otherwise leave it. |

## Triggers

Each finding lists `triggers`, with the value on each side (`-` when a side has none). Brackets in excerpts mark the same cues.

| Kind | Meaning |
| --- | --- |
| `duration`, `quantity`, `date` | Values differ: time, money, percentages or counts, calendar days. |
| `boundary` | Same value, different bound, such as `>= 90 days` and `> 90 days`. |
| `within`, `outside` | The observed value meets, or breaks, the rule's bound. |
| `equal_duration` | The same length written in different units. |
| `negation`, `alternative`, `exception` | `not`, `or` or `unless` on one side only, in otherwise matching wording. |
| `exact` | Identical text. |
| `shared_words`, `subject_property` | Common words, or the same `x-gnosis-subject` and `x-gnosis-property`. |
| `subject`, `property`, `scope`, `effective` | The context label differs or is missing on one side. |
| `deprecated` | A side is deprecated; the value is its replacement, if any. |

## Reading `-o llm`

```json
{"relation": "possible_conflict", "similarity": 0.6,
 "triggers": [{"kind": "boundary", "candidate": ">= 90 days", "other": "> 90 days"}],
 "candidate": {"path": "gnosis/billing/rules/a.md", "line": 8, "excerpt": "Keep invoices for [at least 90 days]."},
 "other": {"path": "gnosis/archive/rules/b.md", "line": 12, "excerpt": "...", "import": true}}
```

- `line` is where the passage starts: a paragraph, a whole list, or a table row. Open `path:line` and read the full passage before acting.
- `import: true` marks a pack from another repository. Change it at its origin, or link to it from local text.

`coverage` describes the run:

| Field | Meaning |
| --- | --- |
| `packs`, `checked`, `against`, `imports` | All packs read; the packs audited (empty for a candidate); the packs compared with; which of them are imports. |
| `documents`, `queries`, `compared` | Files read, passages checked, and passage pairs compared. |
| `findings`, `relations`, `shown` | All findings, totals per relation, and how many are listed. |
| `truncated` | `--limit` left findings out. Raise it (0 shows all) or narrow with `--pack`. |
| `complete` | Every passage was checked and every finding is listed. |

The full `--json` report also has `explanation`, `action`, `reasons` (why a pair was retrieved), byte ranges, and `coverage.bounded`: queries that matched more than 32 passages, of which only the 32 most similar were compared. A clean report doesn't prove agreement: the comparison is lexical and misses paraphrases.

## Interpret evidence

Run `gnosis demo`. A is the candidate, B the retrieved passage.

```text
possible conflict  scope: ?  effective: ?
  boundary: A >= 90 days  |  B > 90 days
```

At day 90 only A applies. A `possible_conflict` needs a [business decision](authoring.md), not an automatic rewrite.

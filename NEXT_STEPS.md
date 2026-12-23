# Gnosis release follow-up

[PR #1](https://github.com/sander-ed/gnosis/pull/1) replaces Homebrew updates
with `gnosis-pack` wheels. The CLI is still `gnosis`. A Git tag is not a
PyPI release. To try a candidate,
[build and test on macOS](docs/usage.md#test-on-macos) and
[install the local wheel with uv](docs/usage.md#install-with-uv).

## 0.5.0 (unreleased)

The workspace version is 0.5.0; no tag, wheels or PyPI release exist yet.

**`gnosis check`**

- Audits every passage. 0.4 stopped after 128 findings, so a full check saw only the first few hundred passages in alphabetical order.
- Checks locally authored packs against all installed packs. `--pack` chooses what to check, `--against` what to compare with, and `--limit` (default 50, `0` for all) cuts the ranked list.
- Ranks findings: possible conflicts first, then observations against rules, duplicates and overlaps, each by `similarity`. `coverage.findings` and `coverage.relations` count everything; `truncated` now means only that the limit left findings out. A pair found from both sides is reported once.
- Packs that are only compared with are not linted: a broken file there is a `check.skipped` warning.
- Reports `path:line`, marks imported passages, and gives `-o llm` short excerpts with bracketed cues. Check reports are `schema_version` 2.
- Compares values sentence by sentence and pairs them by the words around them: durations, calendar months and years, money, percentages, dates and counted days. It knows bounds such as `above`, `within`, `minst` and `senest`.
- Ignores numbers that name things, numbers repeated in the heading, rows with different keys, two `Example` documents, and one template applied to different subjects.
- An `or` or `unless` counts only when it adds wording in the same sentence. Differing types and single-letter words are no longer evidence. Same-document passages no longer overlap just because they share a subject and property.
- Runs in parallel, with deterministic output.

**`gnosis lint`**

- Accepts a byte order mark.
- Reports `path:line`.
- New warnings: `okf.status` (status outside OKF) and `schema.unknown-type` (type not declared in a project schema). New error: `pack.unresolved-link`, a link to a missing file or pack beside it, which `gnosis add` would refuse.
- A `gnosis/` directory makes a workspace even without `gnosis.toml`.

**Other**

- Fixes most issues from exploratory QA, among them staging cleanup, `remove` and `sync` keeping imports that local packs link to (and no longer failing on drafts in progress), invalid packs in `list` and the `add` picker, `show` with malformed neighbors and folder indexes, quoting in generated frontmatter, draft checks blocked by unrelated broken files, path validation and messages, and `ingest` flags without `--resume`.
- New [pack schema](gnosis/gnosis-info/schema.md) and two lean [skills](skills): `gnosis-check` and `gnosis-write`.

**Measured on 2026-12-23**, with labeled corpora in four non-financial domains, English and Bokmål. The labels were written independently, and the holdout set was not used for tuning.

| Holdout (114 labeled pairs) | 0.4.2 | 0.5.0 |
| --- | --- | --- |
| Repeated content found | 1/30 | 28/30 |
| Real conflicts flagged | 2/36 | 4/36 |
| Benign pairs flagged | 1/48 | 1/48 |
| Conflict warnings in total | 87 | 7 |

Most missed conflicts are paraphrases, which lexical comparison can't see. On the development set (111 pairs) 0.5.0 finds 24/31 repeats and flags 8/38 conflicts and 0/42 benign pairs.

**Speed:** a full audit of dp-risk-data (142 documents, 1,246 passages) takes 0.5 s. With 10,000 concepts the disjoint benchmark takes 0.2 s. With shared boilerplate it takes 2.4 s; 0.4.2 stopped after 5 passages in that case.

## Next

1. Conflict recall. Most misses are paraphrases and values whose subject is worded differently. Candidates are synonym lists per language, and pairing values across a table row and prose.
2. Run `scripts/benchmark.py --check` on macOS. `candidate` and `edit` were already over their 100 ms budget in 0.4.2; cache loading dominates.
3. `gnosis migrate` for 0.3 workspaces. The steps are mechanical: rewrite `gnosis.toml`, move `package.toml` into the root index, and delete `index.yml`, generated markers and `gnosis.lock`.
4. Still open from QA: U1 (no notice when a dependency's links become text), U2 (`sync --dry-run` lists packs whose pin moved without file changes), D1 (`show` omits incoming links from other packs), M2/M3 (dependency clash messages), B13 (`new` appends an index link inside an unclosed code fence), an empty `.gnosis-stage` directory that still locks the workspace, and `check` exiting 2 for a workspace whose only local pack is empty.
5. Limits found in review: one passage with more than 64 values on each side, such as a long list, only compares values by position; a status such as `Deprecated` or `final` warns in lint but is compared as current.

## PyPI delivery

1. Confirm the [PyPI trusted publisher](https://pypi.org/manage/account/publishing/)
   matches `gnosis-pack`, `sander-ed/gnosis`, `preview.yml`, environment `pypi`.
   GitHub already requires owner approval and restricts deployment to `v*` tags.
2. Review the four Linux and macOS wheels and approve the `pypi` deployment triggered by the
   [stable GitHub Release](docs/usage.md#publish-to-pypi).
3. Verify in a fresh project with `uv add --dev gnosis-pack` and `uv run gnosis -V`.

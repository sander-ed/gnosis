# Gnosis 0.4.1 user and contributor guide

Keep business rules in readable Markdown, distribute them with Git, and
check a draft before it changes what your team reads. Gnosis can show where
two passages differ. A business expert decides what should happen.

## Install with uv

The package is `gnosis-pack`. The executable is `gnosis`. The `gnosis`
package on PyPI is unrelated.

For Apple Silicon Macs, install the release wheel directly from GitHub:

```sh
uv add --dev https://github.com/sander-ed/gnosis/releases/download/v0.4.1/gnosis_pack-0.4.1-py3-none-macosx_11_0_arm64.whl
uv run gnosis demo
```

For published releases, uv selects the wheel automatically:

```sh
uv add --dev gnosis-pack
uv run gnosis demo
```

Commit `pyproject.toml` and `uv.lock` so teammates can run `uv sync --locked`.
Use a shared URL or a published version rather than a local file for shared
projects. For a standalone install, use `uv tool install gnosis-pack` and
run `gnosis demo` directly.

Wheels contain a native CLI, not a Python library. No checkout or Rust
compiler is needed. Git is required to fetch packs.

## Try it from source

From this checkout with stable Rust:

```sh
cargo run --locked -- demo
```

The demo creates a temporary pack, writes a rule, then compares a draft.
**More than 90 days** and **at least 90 days** give different answers on
day 90. The CLI shows both passages and the boundary, not a winner.
Nothing is added to your project. No model, network or account is needed
to run the built binary.

To put this checkout on your PATH:

```sh
cargo install --locked --path crates/gnosis-cli
gnosis -V
```

`cargo build` alone doesn't replace an installed CLI. If a previous install
still wins, check `type -a gnosis` or use `cargo run --locked -- <command>`.
Run `gnosis` to see the current workspace. Use `-C <directory>` to work
elsewhere. Colors follow the terminal and `NO_COLOR`; override with
`--color always` or `--color never`.

To build a wheel for your own platform, run `uv build --wheel` from this
checkout. The wheel is written to `dist/`.

## Give an assistant Gnosis context

[gnosis-info](../gnosis/gnosis-info/index.md) is the repository's only pack.
This standalone user guide covers the pack and project
schemas, how to interview an author, how to interpret comparisons and when to
pause for independent review or an owner decision.

In this checkout, start at [start-here.md](../gnosis/gnosis-info/start-here.md).
From another project:

```sh
gnosis add https://github.com/sander-ed/gnosis.git gnosis-info
gnosis show gnosis-info start-here
```

Use `--branch NAME` on `add` if the pack is on a nondefault branch.
`add` installs files, not a background agent. Give a repository-aware assistant
this instruction, or put it in the project's existing assistant instructions:

> Read `gnosis/gnosis-info/index.md` and `start-here.md` in that pack. Follow
> the pages relevant to my task. Check our `gnosis.toml` and cite our own
> concepts when answering. Ask me about unresolved business decisions rather
> than inferring policy from code.

For a chat without repository access, attach the guide's Markdown files and
only the project context you are authorized to share.

## Write a pack

In a publishing repository:

```sh
gnosis create bank-risk-default --owner "Credit Risk" -d "Retail default rules"
gnosis new bank-risk-default rules/threshold --title "Retail default threshold" \
  --body "Retail loans default after more than 90 days past due."
gnosis ls
gnosis show bank-risk-default rules/threshold
gnosis lint
```

`new` adds a draft to the local pack and links it from `index.md`. It never
overwrites a concept or edits an imported pack. Use `--type Observation` to
record what a system **does**, rather than what a rule says it **should do**.
Other types, including custom ones, work too. Edit the Markdown directly:

```markdown
---
type: Rule
title: Retail default threshold
status: draft
x-gnosis-subject: loan
x-gnosis-property: days-past-due
x-gnosis-scope: retail
x-gnosis-effective: "2026-01-01"
---
# Retail default threshold

Retail loans default after more than 90 days past due.

## Boundary

Exactly 90 days is not sufficient.
```

Commit the `gnosis/` directory and `gnosis.toml`. Each pack targets an
[OKF 0.3 bundle](https://github.com/open-knowledge-format/open-knowledge-format/blob/527e81aff55992be21507e97004286789126f88c/SPEC.md)
with a free-text `x-gnosis-owner` in its root index. Names use lowercase
Unicode words separated by hyphens. Relative Markdown links to sibling
packs declare [dependencies](#install-and-update-packs).
The optional concept fields above give comparisons explicit context. Keep
conditions, units, alternatives and exceptions together in a passage.

`show` displays direct incoming and outgoing Markdown links, declared sources
and replacements. On an import it also shows the pinned Git revision. A link,
a source attribution and a similar passage are different kinds of evidence.

### Require structure without changing OKF

Optionally add this to the project's **one** `gnosis.toml`:

```toml
[schema.Rule]
fields = ["title", "x-gnosis-scope"]
sections = ["Boundary"]
```

`gnosis lint` now requires those nonempty fields and an exact heading for
locally authored `Rule` concepts. Imports and standalone bundles don't inherit
your schema. `stale_after` review reminders and `status: deprecated` with
`superseded_by` are advisory. Being due for review is not evidence of being wrong.

For a quick check while editing, `gnosis lint --pack bank-risk-default` reads
only the named pack's files and still applies local policy. Repeat `--pack`
to check a set of packs. In contrast, `gnosis lint gnosis/bank-risk-default`
checks that directory as standalone OKF, without project requirements. Use
unfiltered `gnosis lint` in CI to check every pack, including missing imports,
root indexes and owner metadata.

## Compare a draft

```sh
gnosis check
gnosis check --candidate ./draft.md
gnosis check --candidate ./draft.md --replaces bank-risk-default/rules/threshold.md
gnosis check --candidate ./draft.md --output llm
gnosis check --pack bank-risk-default --output md
```

`lint`, `check` and `demo` accept `--output` (`-o`): `human` (default), `md` for
Markdown, `json` (also `--json`) for the full versioned report, or `llm` for
compact JSON evidence without the explanation and action templates. These
are local renderers of the same Rust rules. No model generates the text.

```text
possible conflict  scope: ?  effective: ?
  boundary: A >= 90 days  |  B > 90 days
  A  Retail loans default after [at least 90 days].
  B  Retail loans default after [more than 90 days].
```

Brackets mark the cue even without color. A is the candidate, B the retrieved
passage; neither is a verdict. `?` means unknown. In machine output, `reasons`
describe retrieval; `triggers` show the comparison cues. Cue `text_bytes`
index the extracted passage `text`, **not** the Markdown file. Passage `bytes`
index the original file. See the [report guide](../gnosis/gnosis-info/reports.md).

Use a typed Markdown file or an entire bundle for `--candidate`. For a single
file, `--replaces PACK/PATH.md` resolves links at its proposed location and
excludes that prior document, not matching text elsewhere. An in-place
candidate excludes itself. Use `gnosis check` to audit installed packs instead.
Repeat `--pack NAME` to limit the search. Neither mode installs a draft.

**Experimental, nonblocking advice.** Retrieval groups copies by wording and
context. It uses heading-weighted BM25, exact matches and subject/property
keys, with space for changed quantities and negations. It compares at most
32 groups per passage and returns at most 128 findings. Sampling can miss a
match. `coverage.truncated` signals cutoffs, not whether a claim is correct.
Inspect the original passages before choosing to reference, revise or keep both.
English and Bokmål cues cover some negations and single whole-number durations,
not arbitrary SQL, compound constraints, translations or general paraphrases.

Only these comparisons and guided draft checks open the search index. It
contains local text, lives under the user cache (override with an absolute
`GNOSIS_CACHE_DIR`), and is disposable. Each run reads current files and
reindexes changed documents by content, even for same-size edits. Loading
the index and discovering changes still cost time proportional to the workspace.
If the encoded index exceeds 256 MiB it is used in memory without being cached.

## Interview an expert

Start with local evidence, **not** a rule inferred from code:

```sh
gnosis ingest bank-risk-default ../notes.txt ../legacy.sql -i
gnosis ingest --resume ID --ask "Does this apply to business loans too?"
gnosis ingest --resume ID -i
```

Each `-i` invocation answers one stage, then stops for the next participant.
Use the ID printed at the start. Evidence is UTF-8 text, up to 16 MiB total.

1. An expert separates intent from implementation and supplies a boundary
   question and expected answer. Ask follow-ups with `--ask`.
2. An author proposes one new concept. Ingest first validates the destination
   pack with the draft and its index entry in place, in memory. Structural
   or schema errors and empty drafts go to repair **before** any content
   search. Three unsuccessful repair rounds stop the loop.
3. A valid draft is compared to all installed packs, including the existing
   contents of the destination, using the same engine as `gnosis check`.
   Possible conflicts require a named business expert's answer before review.
   A changed snapshot requires a fresh answer if conflicts remain. For
   overlap or duplicates, the reader should request a reference to the
   authoritative text rather than repeat it.
4. An independent reader predicts the outcome without seeing the expected
   answer. Use a fresh context and a different reviewer. The CLI checks
   distinct names, not people's identities.
5. The owner compares the answers and inspects the exact draft. Only
   `gnosis ingest --resume ID --accept TOKEN` writes it into the local pack.
   `--reject` or `--cancel` closes the session without applying it. Changes
   to evidence, policy, pack contents or draft invalidate earlier decisions.
   Nothing is committed, pushed or verified automatically.

For an agent or editor, omit `-i` and use `--json`. Read `request_file`, edit
the generated `reply_file` without changing its token, and submit with
`gnosis ingest --resume ID --reply`. A draft's `fields` object can supply
extra schema metadata. The CLI does not invoke an agent or execute evidence.
**Private data:** requests, answers, drafts and evidence persist in the user's
application state, outside the project (override with an absolute
`GNOSIS_STATE_DIR`). Don't commit the handoff files or log JSON containing
evidence. Only pass the current review request to the independent reader.

## Install and update packs

```sh
gnosis add https://example.org/team/knowledge.git        # interactive selection
gnosis add ../knowledge bank-risk-default --branch main # or select by name
gnosis list
gnosis sync --dry-run
gnosis sync
git diff
gnosis remove bank-risk-default
```

Choose one of the two `add` forms. The default branch is used unless specified.
Use a shared Git address for team projects: local paths are stored as absolute
paths. If a repository imports a pack, installation follows its recorded
origin to the latest revision of the tracked branch. No fallback to the
intermediary's copy. A single `gnosis.toml` records sources and revisions.

`add` follows relative Markdown links to files in sibling packs, including
transitive dependencies. For example, in `gnosis/kundeservice/svar.md`:

```markdown
Se [returfristen](../returregler/regler/frist.md).
```

Installing `kundeservice` also installs `returregler` and keeps the link.
If Git denies access to the dependency's origin or hides the repository,
the installed copy reads `Se returfristen.` instead. Gnosis does not copy
the target's contents or modify the author's files. Write labels that
make sense on their own. An inaccessible explicitly requested pack, a
missing target in a readable pack, or an invalid pack stops installation.

Access is controlled by the Git repository, not a folder or an owner label.
Keep restricted packs in separate repositories and **do not commit their
contents to a more widely readable repository**. A publisher can commit
the source and pin in `gnosis.toml` without committing the imported files.

`sync` retries links from the original Markdown, restores links when access
returns, and drops automatically installed packs no longer reachable from
an explicit import. Use `sync --dry-run` to preview affected packs.

**Imports are replaceable snapshots.** Sync replaces imported files, including
uncommitted edits and local additions, even if the origin hasn't changed.
Removal deletes the named import and its unshared dependencies. A pack
required by another import cannot be removed. Neither command removes locally authored
packs. Git cannot recover uncommitted edits overwritten by sync.
Review upstream changes through the owner's Git workflow.

Pack transport supports regular, non-executable files up to 16 MiB each and 256 MiB
per pack. Symlinks and submodules are not supported.

### Recover an interrupted write

Workspace writes stage in `.gnosis-stage/` and roll back on ordinary errors.
If a process stops during a swap, workspace commands refuse to guess which
packs are local. Once no writer is active, run `gnosis recover` in the same
project. It validates the transaction plan, files and rename sequence, then
rolls back partial swaps or keeps a complete installation. Inspect `git diff`
and run `gnosis lint` before retrying the original command.

Recovery refuses unrecognized, modified or ambiguous data. An interruption
during initial staging or final cleanup can require manual help. Preserve
the stage and working files, compare `old/`, `new/` and both manifests to
the live files, and restore a consistent snapshot with the maintainer.
Never delete the stage just to clear a lock. File locks coordinate Gnosis
writers, not arbitrary editors; several renames are not one atomic disk write.

## Inspect an existing bundle

```sh
gnosis lint ./bundle --json
```

No initialization or Git access is needed. `lint` checks Markdown encoding,
YAML frontmatter, reserved files and local references. Untyped notes and
unresolved links produce warnings. JSON locations use zero-based UTF-8 byte
ranges with an exclusive end. Exit codes for lint: `0` no blocking findings
(including limited searches), `1` structural or schema errors, `2` incomplete
check or nothing to check. This is not a full conformance test. Plain lint
does not score text. `list`, `show`, `lint`, `check` and `ingest` support `--json`.

Without a path, `lint` checks each pack separately if `gnosis.toml` exists,
otherwise the current directory as one bundle. `-C <directory>` selects the
project root for any command. Old 0.3 workspace manifests are not migrated.

## Components

| Crate | Responsibility |
| --- | --- |
| `gnosis-core` | In-memory Markdown, profiles, lineage, retrieval and comparison. No filesystem, network or CLI. |
| `gnosis-git` | Read-only branch snapshots and batched Git object reads. |
| `gnosis-workspace` | Manifest, pack ownership, origin resolution, cache, snapshots and staged writes. |
| `gnosis-ingest` | Optional, replayable interview and approval state machine. |
| `gnosis-cli` | Terminal UI, private session files and JSON handoffs. Build with `--no-default-features` to omit ingestion. |

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --all-targets --locked
cargo test -p gnosis-cli --no-default-features --locked
cargo build --locked -p gnosis-core --target wasm32-unknown-unknown
cargo run --locked --release -p gnosis-core --example retrieval -- 10000
cargo build --release --locked -p gnosis-cli
python3 scripts/benchmark.py target/release/gnosis --check
```

The retrieval harness measures synthetic in-memory workloads, not end-to-end
CLI speed or production accuracy. Run it with `100000` or `1000000` on a
machine with enough RAM. The process benchmark uses 10,000 generated concepts
in 100 packs and 20 runs per warm check. It measures cold indexing separately
and checks that a same-size edit affects exactly one indexed file. Use `--shared`
for common boilerplate and cutoff behavior instead of a disjoint full audit.
The latency budgets are targets, not performance guarantees.

### Evaluate experimental comparisons

An independent evaluator can run
`cargo run --release --locked -p gnosis-core --example quality -- /path/to/holdout.yaml`.
Keep the holdout outside the project. Use a YAML list of families with unique
`id`, `language` (`en` or `nb`), `draft` (a Markdown string) and `references`
(a list of at least six distinct passages). Each reference has `markdown` and
`judgments`: two independent Boolean labels for whether this pair merits a
possible-conflict flag, not whether either statement is true. When labels
disagree, supply an independently `adjudicated` Boolean. Both draft and
reference strings must contain frontmatter and exactly one comparable passage.

Use at least 200 held-out families in total. Keep paraphrases, translations
and source variants out of the development set. Include clean and changed
cases per language. The command reports raw denominators, unreported queries
and cutoffs. It fails on missing strata, changed-passage Recall@5 below 95%
or possible-conflict precision below 90% in either language. It cannot verify
independence, representativeness or permission to use the data. Synthetic
tests verify the evaluator, not product accuracy.

### Test on macOS

[CI](../.github/workflows/preview.yml) runs tests on Ubuntu only. It does
not build or distribute Linux packages. On an Apple Silicon Mac, run:

```sh
cargo test --workspace --all-targets --locked
cargo test -p gnosis-cli --no-default-features --locked
MACOSX_DEPLOYMENT_TARGET=11.0 MATURIN_PEP517_ARGS="--target aarch64-apple-darwin" \
  uv build --wheel --no-sources --out-dir dist/macos
uv run --isolated --no-project --python 3.13 scripts/check_release.py aarch64-apple-darwin dist/macos
```

Start with an empty `dist/macos` directory. The last command checks project
and standalone installs against a temporary offline index and writes `SHA256SUMS`.

### Publish to PyPI

Before the first release, protect the `pypi` GitHub environment with required
reviewers and restrict deployments to release tags. Configure a
[pending trusted publisher](https://pypi.org/manage/account/publishing/)
for `gnosis-pack` with owner `sander-ed`, repository `gnosis`, workflow
`preview.yml` and environment `pypi`. This does not reserve the name.

Use a new tag matching `v` plus the Cargo workspace version. Build and test
that revision locally, then attach the Apple Silicon wheel and `SHA256SUMS`
to a draft GitHub Release. Publishing the stable release starts Linux CI.
Review the assets before approving the `pypi` deployment. Only the matching
macOS ARM64 wheel is downloaded, checksum-verified and published. Tags alone,
drafts, prereleases and manual CI runs do not publish to PyPI.

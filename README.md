# Gnosis

A command-line tool for sharing business rules and definitions across Git repositories.

A **context pack** is a directory of Markdown files. People and AI assistants
can read it without installing Gnosis. Teams can maintain a pack in one
repository and review updates in another with `git diff`.

## Installation

The preview wheel targets Apple Silicon Macs. [uv](https://docs.astral.sh/uv/)
installs it without a Rust toolchain or repository checkout. Linux is tested
in CI but has no distribution yet.

Add the v0.4.1 release to a project:

```sh
uv add --dev https://github.com/sander-ed/gnosis/releases/download/v0.4.1/gnosis_pack-0.4.1-py3-none-macosx_11_0_arm64.whl
uv run gnosis demo
```

Or install it as a standalone tool:

```sh
uv tool install https://github.com/sander-ed/gnosis/releases/download/v0.4.1/gnosis_pack-0.4.1-py3-none-macosx_11_0_arm64.whl
gnosis demo
```

The demo compares two versions of a rule in a temporary workspace.
It runs offline without a model.

## Tutorial: Can we delete an invoice on day 90?

Start in an empty directory with the current CLI. If you installed it as a
project dependency, use `uv run gnosis` instead of `gnosis`.

### 1. Record the policy

```sh
gnosis create billing --owner Finance
gnosis new billing rules/retention --body "Keep invoices for at least 90 days."
gnosis show billing rules/retention
```

Open `gnosis/billing/rules/retention.md`. Gnosis wrote a draft and linked
it from `index.md`. You can edit the Markdown directly.

### 2. Compare the archive team's wording

```sh
gnosis new billing rules/archive --body "Keep invoices for more than 90 days."
gnosis lint
gnosis check
```

`gnosis lint` passes: both files are valid. `gnosis check` compares their wording
and highlights the difference:

```text
possible conflict  scope: ?  effective: ?
  boundary: A >= 90 days  |  B > 90 days
  A  Keep invoices for [at least 90 days].
  B  Keep invoices for [more than 90 days].
```

At exactly 90 days, only the first minimum is met. The `?` markers mean
the rules don't specify scope or effective date. Check with Finance before
assuming both rules apply. Findings are suggestions, not lint errors.

### 3. Check a draft before adding it

```sh
cp gnosis/billing/rules/retention.md draft.md
gnosis check --candidate draft.md
```

The copy shows up as a `duplicate`. Change `90` to `60` in `draft.md` and
run the last command again. Gnosis compares the new wording without adding
the draft to the pack. Append `--output json` for scripts or `--output llm`
for a compact report.

Once the owner confirms the rule, [share the pack through Git](docs/usage.md#install-and-update-packs).

### How overlap detection works

By default, `gnosis check` compares all installed packs and all
concept types, including custom types. A `Rule` can conflict with a
`Reference`. An `Observation` compared with a `Rule` is reported separately:
what a system does isn't necessarily what it should do.

The Rust core parses Markdown with `pulldown-cmark` and YAML frontmatter
with `serde_yaml_ng`. It compares passages, not whole files. A local index
finds exact copies, ranks shared terms with BM25 (headings count twice),
and looks up matching subject and property labels. For each retrieved pair,
Gnosis checks both the full passages and individual sentences, so surrounding
instructions need not hide a changed deadline. It reports one finding per
pair, preferring a possible conflict over a wording overlap.

No embeddings, LLM or network service are involved. Search is bounded and
can miss matches, especially when several conditions change at once.
[How to interpret a report](docs/usage.md#compare-a-draft).

[Documentation](docs/usage.md) · [Guide for AI assistants](gnosis/gnosis-info/index.md) · [MIT license](LICENSE)

# Gnosis 0.4.0

Share context packs as ordinary Markdown in Git. Consumers can read every
installed file without Gnosis. The CLI manages where imports come from and
checks document structure; it does not decide which business rules are true.

## Try it

Build the CLI from this checkout with stable Rust:

```sh
cargo install --locked --path crates/gnosis-cli
```

To install in a separate uv project instead, build a native wheel here with
`uv build --wheel`, then run `uv add --dev /path/to/the-built.whl` in that
project. Use `uv run gnosis` there. Building requires Rust; installing a compatible
wheel does not. Git is required to fetch packs. No PyPI release is assumed.

### Author a pack

In a publishing repository:

```sh
gnosis create bank-risk-default --owner "Credit Risk" -d "Retail default rules"
```

Add `gnosis/bank-risk-default/threshold.md`:

```markdown
---
type: Rule
title: Retail default threshold
status: draft
---
# Retail default threshold

For retail loans, this example uses more than 90 days past due.
Exactly 90 days is not sufficient.
```

Link it from the generated `index.md`, run `gnosis lint`, then commit the
`gnosis/` directory and `gnosis.toml`. Each pack is an [OKF 0.3 bundle](https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md)
with a free-text `x-gnosis-owner` in its root index. Names use lowercase
Unicode words separated by hyphens. Links do not install other packs.

### Install and update

```sh
gnosis add https://example.org/team/knowledge.git        # interactive selection
gnosis add ../knowledge bank-risk-default --branch main # or select by name
gnosis list
gnosis sync
git diff
gnosis remove bank-risk-default
```

Choose one of the two `add` forms. The default branch is used unless specified.
Use a shared Git address for team projects: local paths are stored as absolute
paths. If a repository imports a pack, installation follows its recorded
origin to the latest revision of the tracked branch. No fallback to the
intermediary's copy. A single `gnosis.toml` records sources and revisions.

**Imports are replaceable snapshots.** Sync replaces imported files, including
uncommitted edits and local additions, even if the origin hasn't changed.
Removal deletes the named import. Neither command removes locally authored
packs. Git cannot recover uncommitted edits overwritten by sync.
Review upstream changes through the owner's Git workflow.

Workspace writes stage in `.gnosis-stage/` and roll back on ordinary errors.
If interrupted, inspect that directory for backups before retrying. Pack
transport supports regular, non-executable files up to 16 MiB each and 256 MiB
per pack. Symlinks and submodules are not supported.

### Inspect an existing bundle

```sh
gnosis lint ./bundle --json
```

No initialization or Git access is needed. `lint` checks Markdown encoding,
YAML frontmatter, reserved files and local references. Untyped notes and
unresolved links produce warnings. JSON locations use zero-based UTF-8 byte
ranges with an exclusive end. Exit codes: `0` no blocking findings, `1`
structural errors, `2` incomplete check or nothing to check. This is not a
full conformance test or semantic comparison.

Without a path, `lint` checks each pack separately if `gnosis.toml` exists,
otherwise the current directory as one bundle. `-C <directory>` selects the
project root for any command. Old 0.3 workspace manifests are not migrated.

## Components

| Crate | Responsibility |
| --- | --- |
| `gnosis-core` | In-memory OKF metadata, Markdown, path resolution and diagnostics. No filesystem, network or CLI. |
| `gnosis-git` | Read-only branch snapshots and batched Git object reads. |
| `gnosis-workspace` | Manifest, pack ownership, origin resolution, local files and transactions. |
| `gnosis-cli` | Terminal commands, selection, human and JSON output. |

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --locked -p gnosis-core --target wasm32-unknown-unknown
```

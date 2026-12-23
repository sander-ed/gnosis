# Gnosis

A command-line tool for sharing business rules and definitions across Git repositories.

```console
$ gnosis create billing --owner Finance
Created gnosis/billing/index.md

$ gnosis new billing rules/revenue --body "Revenue excludes sales tax."
Created gnosis/billing/rules/revenue.md and linked it from index.md

$ gnosis lint
Checked 2 documents: passed
```

The `billing` directory is a **context pack**. It contains plain Markdown
that people and AI assistants can read without installing Gnosis.

Finance maintains the pack in its own repository. Other projects can
[import it](docs/usage.md#install-and-update-packs) and review updates with
`git diff`. Gnosis records the Git revision in `gnosis.toml`.

## Installation

The preview wheel targets Apple Silicon Macs. [uv](https://docs.astral.sh/uv/)
installs it without a Rust toolchain or repository checkout. Linux is tested
in CI but has no distribution yet.

For an unpublished build, replace `gnosis-pack` below with the
[URL or path to your platform's wheel](docs/usage.md#install-with-uv).

Add Gnosis to a project:

```sh
uv add --dev gnosis-pack
uv run gnosis demo
```

Or install it as a standalone tool:

```sh
uv tool install gnosis-pack
gnosis demo
```

The demo compares two versions of a rule in a temporary workspace.
It runs offline without a model.

[Documentation](docs/usage.md) · [Guide for AI assistants](gnosis/gnosis-info/index.md) · [MIT license](LICENSE)

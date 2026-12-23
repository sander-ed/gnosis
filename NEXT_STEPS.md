# Gnosis 0.4.0 release checklist

[PR #1](https://github.com/sander-ed/gnosis/pull/1) replaces Homebrew updates
with `gnosis-pack` wheels. The CLI is still `gnosis`. A Git tag is not a
PyPI release. CI tests Linux without distributing it. To try a candidate,
[build and test on macOS](docs/usage.md#test-on-macos) and
[install the local wheel with uv](docs/usage.md#install-with-uv).

## Before publishing

1. Resolve the 10,000-concept latency misses. Run `cargo build --release --locked -p gnosis-cli`
   then `python3 scripts/benchmark.py target/release/gnosis --check`. Audits
   reuse the index's normalized terms, but opening every document and loading
   the cache still dominate on macOS. Preserve detection of same-size edits.
2. Run the [independent bilingual evaluation](docs/usage.md#evaluate-experimental-comparisons)
   with at least 200 labeled families. The evaluation tool exists; the holdout is missing.
3. Confirm the [PyPI trusted publisher](https://pypi.org/manage/account/publishing/)
   matches `gnosis-pack`, `sander-ed/gnosis`, `preview.yml`, environment `pypi`.
   GitHub already requires owner approval and restricts deployment to `v*` tags.
4. Do not publish the existing `v0.4.0` tag: it contains the old six-platform
   workflow. Use a new version and tag with Linux-only CI. Attach the locally
   verified Apple Silicon wheel and `SHA256SUMS` to the draft release.
5. Only after approval, [publish the stable GitHub Release](docs/usage.md#publish-to-pypi).
   That starts CD. Review the macOS wheel and approve the `pypi` deployment.
   Verify in a fresh project with `uv add --dev gnosis-pack` and `uv run gnosis -V`.

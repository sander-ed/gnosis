# Resume Gnosis 0.4.0

Paused 2026-12-23 on `v1.5`. [PR #1](https://github.com/sander-ed/gnosis/pull/1)
is open against `main`. No merge, `v0.4.0` tag, GitHub Release or PyPI upload
has happened. The PyPI distribution is **`gnosis-pack`**; the CLI is `gnosis`.

## Start here

```sh
git switch v1.5
git pull --ff-only
gh pr checks 1
```

Both Windows runners failed six Git distribution tests: Git interpreted
canonical drive paths as SSH addresses. `dd3a81b` fixes the path passed to
Git without enabling SSH for local imports. Both Linux jobs passed on the
[fix run](https://github.com/sander-ed/gnosis/actions/runs/51314212806);
Windows and macOS were still pending at handoff. Check the latest PR head
on all six targets. For failures: `gh run view RUN_ID --log-failed`.

To try the candidate now from another uv project on this Apple Silicon Mac,
set `REPO` to this checkout's absolute path:

```sh
uv add --dev "$REPO"/target/rc-final/gnosis-pack/gnosis_pack-0.4.0-*.whl
uv run gnosis demo
```

The wheel is local and ignored by Git. On a fresh checkout, run
`uv build --wheel` and use the wheel in `dist/` instead.

## Before publishing

1. Resolve the 10,000-concept latency misses. Run `cargo build --release --locked -p gnosis-cli`
   then `python3 scripts/benchmark.py target/release/gnosis --check`. Structural
   lint, candidate checks, single edits and overlap still exceed their budgets.
2. Run the [independent English/Bokmal evaluation](docs/usage.md#evaluate-experimental-comparisons)
   with at least 200 labeled families. The evaluation tool exists; the holdout is missing.
3. Confirm the [PyPI trusted publisher](https://pypi.org/manage/account/publishing/)
   matches `gnosis-pack`, `sander-ed/gnosis`, `preview.yml`, environment `pypi`.
   GitHub already requires owner approval and restricts deployment to `v*` tags.
4. Once CI is green, merge #1 without a co-author trailer. Tag the approved
   `main` commit `v0.4.0` and push the tag. The merge retires Homebrew updates
   in this repository; the separate tap is unchanged.
5. Only after release approval, [publish a stable GitHub Release](docs/usage.md#publish-to-pypi).
   That starts CD. Review the six wheels and approve the `pypi` deployment.
   Verify in a fresh project with `uv add --dev gnosis-pack` and `uv run gnosis -V`.

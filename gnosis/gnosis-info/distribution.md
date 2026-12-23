---
type: Reference
title: Distribution
status: stable
sources:
  - resource: https://github.com/sander-ed/gnosis/blob/v0.4.1/crates/gnosis-workspace/src/dependencies.rs
---
# Distribution


```sh
gnosis add https://github.com/sander-ed/gnosis.git gnosis-info
gnosis sync --dry-run
```

In `gnosis.toml`, `[packs.NAME]` pins a revision. Its source selects the owning repository and branch, even through intermediaries.

## Dependencies

Relative Markdown links to sibling packs install dependencies transitively. For example, in `gnosis/service/help.md`:

```markdown
See the [return deadline](../returns/rules/deadline.md).
```

Denied access leaves “See the return deadline.” Keep restricted files in separate repositories, never in readable mirrors.

## Refresh

`gnosis sync` retries inaccessible dependencies and replaces imports, including uncommitted changes and extra files. Preview first.

`gnosis remove NAME` deletes an import and its unshared dependencies. Edit upstream at the origin.

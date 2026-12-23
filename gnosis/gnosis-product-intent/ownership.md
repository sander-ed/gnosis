---
type: Rule
title: Pack ownership and synchronization
status: draft
---
# Pack ownership and synchronization

In 0.4.0, the owner decides what a pack says. The origin is the repository that publishes it. An owner can be a person, team or organization; the label is not an access check.

If A imports from B and C installs through A, C follows B's tracked branch and records B's revision. If B is unavailable, do not substitute A's copy. References to other packs do not install them.

An imported folder is a replaceable snapshot. Explicit sync restores it from the origin, even if the revision is unchanged and uncommitted local edits will be lost. Git diff cannot recover those edits. Never replace a locally authored neighbor. Converting an older workspace is not sync: preserve edits or stop.

Commit the readable files and gnosis.toml so colleagues need no Gnosis installation to read the knowledge. Upstream changes go through the owner's ordinary review process.

---
type: Reference
title: Guided intake
status: stable
sources:
  - resource: https://github.com/sander-ed/gnosis/blob/v0.4.1/crates/gnosis-cli/src/ingest.rs
---
# Guided intake


`ingest` adds one new concept locally. Supply UTF-8 evidence totaling at most 16 MiB.

```sh
gnosis ingest equipment notes.txt legacy.sql -i
gnosis ingest --resume ID --ask "Which branches are in scope?"
gnosis ingest --resume ID -i
```

## Roles

The expert supplies intent and a boundary case. The author drafts the concept. Repair validation errors first.

Valid drafts undergo [comparison](reports.md) against all installed knowledge. Possible conflicts pause for a named business expert's response.

An independent reader predicts the outcome without seeing the expected answer. The owner compares both answers before accepting.

```sh
gnosis ingest --resume ID --accept TOKEN
```

Acceptance writes locally without committing. `--reject` closes without applying. Changed inputs invalidate decisions. Names are not authenticated.

## Handoffs

Resume each stage with the printed ID. Use `--json` for private handoffs. Edit only `response` in `reply_file`.

```sh
gnosis ingest --resume ID --reply --json
```

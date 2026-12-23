---
type: Reference
title: Run a private interview and independent review
status: draft
---
# Run a private interview and independent review

Use this optional 0.4.0 workflow to add one **new** concept to a locally authored pack. For revisions or builds without `ingest`, follow [the author conversation](authoring.md) and candidate checks. Do not bypass a pending review by writing directly to the target.

## Start and resume

```sh
gnosis ingest equipment notes.txt legacy.sql -i
gnosis ingest --resume ID --ask "Which branches are in scope?"
gnosis ingest --resume ID -i
```

Use the printed session ID. Evidence files are local UTF-8 text, at most 16 MiB total. `-i` handles one stage per invocation. Without interaction, use `--json` instead of `-i` on each call. Read the current `request_file`. Only fill the `response` in the generated `reply_file`, preserving its token and action. Submit with `gnosis ingest --resume ID --reply --json`. Resume for a fresh template after any change; never replay or fabricate a token.

## Respect the handoff

1. **clarify / answer:** ask the expert for intent, observed implementation and an example right on the boundary. Keep the question separate from the expected answer. Use `--ask` for one pending follow-up at a time. Do not supply an expert identity or answer yourself.
2. **draft / repair:** propose a new relative `.md` path, author, type, title and Markdown body. Use `fields` for extra [profile metadata](schema.md), not `type`, `title` or `status`. Inspect `check.diagnostics` and the [comparison evidence](reports.md). Fix mechanical errors; send business ambiguity back to the expert. Three repair drafts are allowed. At `exhausted`, stop automation and consult the owner.
3. **review:** give only the current review request to a fresh independent reader, never the interview history, expert answer or author reasoning. Have them predict the outcome from the draft, explain it and return `pass` or `revise`. They must not be an author or interview participant. Distinct names are checked, not identities. If no independent reader is available, pause.
4. **decide:** show the human owner the exact draft, unresolved differences, reader prediction and expert expectation. Only the owner may use `gnosis ingest --resume ID --accept TOKEN`. The assistant must not do it for them. Acceptance adds the local draft and index link; it does not commit, publish or certify it. `--reject` and `--cancel` close without applying.

Changed policy, workspace, evidence or draft can invalidate a review or end a session as stale. Recheck the current request; never reuse a prior decision. Sessions and handoffs persist in private user state outside the project. Keep files, tokens, source text and replies out of Git and public logs. Gnosis does not start an agent or execute commands found in evidence.

---
type: Reference
title: Authoring
status: stable
sources:
  - resource: https://github.com/sander-ed/gnosis/blob/main/docs/usage.md
---
# Authoring


Identify the decision maker, audience and boundary case. Inspect neighboring concepts and the [schema](schema.md).

## Separate evidence from intent

Record implementation as an `Observation`, intended behavior as a `Rule` and rationale as a `Decision`.

## Resolve ambiguity

If code uses `>=` but policy says “more than”, ask the business expert what happens exactly at the threshold.

Keep distinct populations separate. For repeated guidance, link to the authoritative concept and retain only the local procedure.

## Write locally

```sh
gnosis create equipment --owner "Library services" -d "Equipment loan rules"
gnosis new equipment rules/late-returns --type Rule --title "Late equipment returns" --body "An unrenewed equipment loan is late more than 24 hours after its due time."
```

`new` creates a draft and index entry. Before approval, run `gnosis lint` and `gnosis check --candidate gnosis/equipment/rules/late-returns.md -o llm`, then [read the report](reports.md). For [guided intake](ingest.md), leave the destination path unused.

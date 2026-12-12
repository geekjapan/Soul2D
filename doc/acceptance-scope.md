# Acceptance scope

This document defines compatibility obligations and their limits.
The [standalone verification report](standalone-verification.md) links each tested workflow to its evidence.
Soul2D remains incomplete and is published as source without binary distribution.

## Compatibility target

An artist must be able to create, rig, pose, animate, save and reopen an editable
model using Soul2D alone, without Cubism Editor or its SDK. INX is the working
project for this workflow. Model compatibility means that the intended
parts, controls, appearance and motion work together. A workflow that needs
a Cubism template, an Editor export or a vendor runtime to finish is incomplete.

The unit of acceptance is a modeling or animation task. Cubism Editor 5.3.04 Pro is a reference for
terminology, file behavior and comparisons. The [feature ledger](cubism-feature-ledger.md)
helps identify tasks. Full feature, menu, algorithm and pixel parity are
outside the product goal.

For each supported task, identify the input and the intended change. Verify
the result in Soul2D, including the visible pose or animation when applicable.
Check Undo, Redo, save and reopen for persistent edits. An alternative control
or algorithm can meet the goal when it produces the documented outcome.
Describe any differences, lossy conversions and unsupported combinations.
Refuse unsafe edits before changing the document or writing output.

Keep vendor results separate. A task verified in Soul2D can still have
untested Cubism import, display, editing or export. Only claim each of those
outcomes after checking it in the named application.

Native authoring, evaluated display, animation, persistence, and conversion
require separate evidence. Unsupported or unexecuted outcomes are not passes.
Features missing from available fixtures require dedicated probes.

The reference research and proposed versions are documented in
[cubism reference research](cubism-53-research.md).
Those choices do not establish that reference artifacts are installed,
licensed for a particular run, or verified.

## Exclusions

Scope exclusions must be explicit and documented rather than inferred from
missing implementation or fixtures.

- Cubism project file compatibility is outside the goal. Creating and editing
  a layered model in INX does not require a CMO3 writer. An INX animation
  can live with its model without a CAN3 export. Existing import and editing
  operations retain their documented data protection requirements.
- The Cubism external application API has a documented Soul2D mapping rather
  than a wire-compatible endpoint. Related separate vendor products have no
  promised counterpart. See [ADR 0002](adr/0002-cubism-external-api-mapping.md).
- Soul2D does not write `.moc3` or `.model3.json`, or derive `.pose3.json`
  and `.exp3.json` from a CMO3. Existing runtime metadata exports cover
  `.cdi3.json` and `.physics3.json`. Vendor acceptance remains separate.
  Reading runtime assets does not change these writer exclusions.
  See [ADR 0004](adr/0004-no-moc3-writer.md).

## Format boundaries

| Direction | Acceptance obligation |
| --- | --- |
| CMO3 and CAN3 back to their source formats | Persist supported edits and preserve unrelated source and opaque container data. |
| INX to INX | Preserve supported model and animation semantics, images, and unknown data. |
| CMO3 or runtime model3 with linked CAN3 to INX | Preserve the declared hierarchy, geometry, parameters and animation mapping. Report the effects that were sampled or omitted. |
| INX to CMO3 with CAN3 | Outside scope. Keep the model and its editable animation in INX. |

See the [conversion map](format-conversion-map.md) for documented losses.

CAN3 is a separate animation project and requires an explicit model association.
A stored source path does not authorize automatic discovery or attachment.
Unknown fields and INX-native features require preservation, a defined mapping,
or an explicit refusal. Silent semantic loss is not successful conversion.

## Comparison requirements

A vendor acceptance run requires the following fixed inputs:

- Exact Editor and Core versions, artifact hashes, and legitimate environments.
- Input identities, reference provenance, and reproducible commands.
- Parameter poses, animation times, edited cases, and deterministic reset rules.
- Coordinate spaces, timing units, render settings, and image conventions.
- Numerical tolerances, discrete equality rules, and failure aggregation.
- Save/reopen checks and observations through the shared GUI and protocol state.

The [comparison contract](vendor-comparison-contract.md) contains proposed
criteria. Proposed criteria and historical results do not establish a current
vendor verdict. Criteria must be settled before the corresponding comparison.

## Current acceptance boundary

The source contains bounded native editing, evaluation, playback, rendering,
and automation implementations. Complete feature coverage, conversion mappings,
vendor comparisons, and desktop workflows still require evidence.

Private fixtures, local receipts, and past test counts are not public
reproduction prerequisites. The [development goal](development-goal.md)
remains broader than individual implemented operations.

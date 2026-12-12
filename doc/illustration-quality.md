# Named illustration checks

On 12 December 2026 the reviewed splits met the requested **90% minimum IoU for every named Part**.
The bust had seven Parts and the full body had twenty. Neutral INX rendering matched all 363,168
reference pixels across RGBA. Each full-body side has an upper arm, forearm, hand, thigh, shin and foot.

## Inputs and scoring

[Kenney's Modular Character Pack](https://opengameart.org/content/modular-character-pack) supplies the CC0
artist-drawn sprites. Use the original `Kenney_characterPack_1.zip`, SHA-256
`ff08976d4b93c10cca1e2d67a99588fa82e63737676be543d6f5929606c13b93`.
[The reference compositor](../rust/examples/split-reference.rs) assembles two front views with different
hair, skin, eye, mouth and shirt choices. Each named visible region comes from the placed artist layers,
independently of the provider. A nontransparent pixel belongs to the topmost layer with alpha at least 128.
If all contributions are faint the first visible contribution owns it. Coordinates and left/right refer to
the image. `Head` includes the visible face and ears. `Chest` is the visible torso. Hair is a single front mass.

The proposing process sees the flattened source. For each name, compare the predicted mask at threshold
128 to the corresponding reference region. Divide intersection by union, including false positives. A
missing name scores zero. Reject gaps, duplicate coverage, extra names or any reviewed score below 0.90
before rounding. The benchmark uses no hidden fill. Check the full source-sized grid-meshed render
including alpha and background. Both input PNGs have zero RGB under zero alpha.

**Prototype** shows the original automatic placements in `3c1d56f`. **Split before** is the current
automatic layout. **Split after** replays the same visually reviewed correction points from the live
MCP session. Some already accurate automatic regions score slightly higher than the retained corrections.
The second experiment starts with the reviewed meshes. Rename every mesh to a generic label beginning
with `Layer 943` and infer roles using `useNames:false`. **Role before** groups the original masks by
predicted name. **Role after** groups them by the accepted name. Both scores use the same visible
boundaries. All 7 and 20 identities matched without a label change. Equal columns reflect this result.
This distinguishes naming accuracy from the accuracy of the boundaries.

### Bust

| Visible Part | Prototype | Split before | Split after | Role before | Role after |
| --- | ---: | ---: | ---: | ---: | ---: |
| Head | 88.05% | 99.73% | 99.66% | 99.66% | 99.66% |
| Eye.L | 100.00% | 100.00% | 100.00% | 100.00% | 100.00% |
| Eye.R | 100.00% | 100.00% | 100.00% | 100.00% | 100.00% |
| Mouth | 98.16% | 98.77% | 98.77% | 98.77% | 98.77% |
| HairFront | 99.72% | 99.80% | 99.58% | 99.58% | 99.58% |
| Neck | 0.00% | 98.91% | 99.43% | 99.43% | 99.43% |
| Chest | 99.98% | 99.98% | 99.98% | 99.98% | 99.98% |

### Full body

| Visible Part | Prototype | Split before | Split after | Role before | Role after |
| --- | ---: | ---: | ---: | ---: | ---: |
| Head | 73.25% | 99.76% | 99.66% | 99.66% | 99.66% |
| Eye.L | 0.00% | 100.00% | 100.00% | 100.00% | 100.00% |
| Eye.R | 0.00% | 100.00% | 100.00% | 100.00% | 100.00% |
| Mouth | 0.00% | 98.64% | 97.98% | 97.98% | 97.98% |
| HairFront | 41.18% | 99.75% | 99.65% | 99.65% | 99.65% |
| Neck | 0.00% | 99.54% | 99.37% | 99.37% | 99.37% |
| Chest | 0.00% | 93.63% | 95.70% | 95.70% | 95.70% |
| Pelvis | 0.00% | 57.41% | 92.80% | 92.80% | 92.80% |
| UpperArm.L | 27.36% | 89.64% | 94.24% | 94.24% | 94.24% |
| UpperArm.R | 28.65% | 89.46% | 93.03% | 93.03% | 93.03% |
| Forearm.L | 0.00% | 86.42% | 95.99% | 95.99% | 95.99% |
| Forearm.R | 0.00% | 87.70% | 96.02% | 96.02% | 96.02% |
| Hand.L | 0.00% | 85.86% | 95.80% | 95.80% | 95.80% |
| Hand.R | 0.00% | 87.03% | 95.80% | 95.80% | 95.80% |
| Thigh.L | 48.29% | 73.04% | 98.51% | 98.51% | 98.51% |
| Thigh.R | 48.02% | 72.41% | 98.25% | 98.25% | 98.25% |
| Shin.L | 0.00% | 69.30% | 98.43% | 98.43% | 98.43% |
| Shin.R | 0.00% | 69.15% | 98.43% | 98.43% | 98.43% |
| Foot.L | 0.00% | 99.97% | 99.85% | 99.85% | 99.85% |
| Foot.R | 0.00% | 99.97% | 99.85% | 99.85% | 99.85% |

## Evidence and limitations

| Input | Size | Minimum reviewed IoU | Changed RGBA pixels | Source and neutral render SHA-256 |
| --- | --- | ---: | ---: | --- |
| Bust | 248 × 300 | 98.77% | 0 | `f62f7fb04fe4cd8b971616b64b7964bdbe796cb75aa6eb997ce603b023d2fa2a` |
| Full body | 512 × 564 | 92.80% | 0 | `819fdd9034bcdfd7082be0fe1f5d4cf29f920c1537684675d2861b9587356a00` |

The MCP operator inspected overlays, iterated marker positions and used per-region feedback on the two
development examples. The algorithm uses silhouette, contrast and distance. The only inference service
enabled by the test host was the local CPU provider. No uploads or paid inference were requested. The
verifier simulates the approval side of the controlled fixtures and replays the saved markers. No external
artist review is claimed. In the editor a person retains the decision to apply. See
[consent and review](part-split.md#local-provider-and-consent).

### Desktop and ACP checks

On 2026-12-12 a live Codex operator used the [local ACP adapter](standalone-automation.md)
and two production Linux editor sessions under Xvfb. The test host toggled the default-off provider
and simulated the reviewer clicks in isolated windows. The operator inspected the source, called
`split_propose`, read both overlays and every mask before and after the marker correction, and left
the proposal unapplied. All intersections and unions matched the tables above. The operator also
ran geometry-only recognition on the meshes renamed to `Layer 943` onward. All 7 and 20 labels
matched. These additional turns completed 28 and 54 MCP calls respectively.

The initial desktop check caught a gap in the explicit grid test. **Mesh each new part** used
contours and lost 2,499 RGBA pixels on the bust. With the reviewed-region grid default, each Part
had 25 vertices. Applying from **Preview all parts** took one history entry and both neutral poses
matched their sources byte for byte. The test host checked **Ignore existing part names**, enabled
renaming and both controls, and accepted the matching roles in **Part recognition**. Undo and Redo
restored the expected states. In each reopened INX the role mapping, grids and targets matched.
The SHA-256 prefixes of the PNGs for positive face turn and hair sway matched before and after
reopening (`734467ca31` and `bed3e90b6a` for the bust, `a5f16dfd2e` and `8cfecc8598` for the full body).

This is a reproducible check on two deliberately constructed front views. It does not measure expected
performance on unseen artists, profiles, complex clothing, overlapping figures or occluded anatomy.
The automatic pelvis, lower legs and hands in particular need inspection. Hidden edge extension has
a separate small opaque/translucent boundary test, including provenance and Undo/Redo.

## Reproduce locally

```sh
./tools/build-rust-core.sh --locked --features gui --bins --example split-reference
python3 -I tools/verify-illustrations.py /path/to/Kenney_characterPack_1.zip --out out/illustration-check
```

Use a new output directory on every run. The [verifier](../tools/verify-illustrations.py) checks the
archive hash before unpacking individual files. It writes local reference masks, automatic and reviewed
overlays, the replayable plan and per-identity counts in each `result.json`. The plan contains a local
path. The verifier also checks refused providers and stale reviews, single-step apply, Undo/Redo, plan
replay in a fresh host with proposals off, skeleton binding, 19 bones and four standard controls.
It saves the skeleton and fitted-grid versions separately. Both `Face::Turn X` and `Hair::Sway` change
the picture independently and reproduce the same moved pixels after reopen with the provider disabled.

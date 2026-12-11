---
version: 1
slug: "src-routes-page-svelte"
primary_target: "src/routes/+page.svelte"
related_targets: []
---

Scope: main window (scan + explore + reclaim). Mode: Operate.
Job: find the biggest space consumers fast; reclaim regenerable dev artifacts safely.

## Direction contract
THESIS: disk usage as a data field: a black/white barcode treemap where density is size; refuses the colorful-tiles dashboard.
OWN-WORLD: pure #000/#fff only, no grey fills (opacity for de-focus), one monospace face, tabular columns, hairline 1px rules, vertical-bar hatch whose pitch encodes size; reclaimable = solid inverted white.
STORY: user sees what fills the disk, sees which blocks are regenerable, sends them to trash with confidence.
FIRST VIEWPORT: top status line (path, used/total, files, time, scan); left 70% two-level treemap; right column top files / reclaimable lists with totals; isolated permanent-delete at the column foot.
FORM: ikeda-datamatics challenger (fused), seed e881b065. Signature: live canvas barcode strobe while scanning; one-frame inversion on completion; disabled under reduced motion.
FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance

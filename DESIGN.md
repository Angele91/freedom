---
name: freedom
description: Developer-aware disk analysis, drawn as a black/white barcode field where density is size.
colors:
  ink: "#fff"
  ground: "#000"
  dim: "rgba(255, 255, 255, 0.62)"
  rule: "rgba(255, 255, 255, 0.22)"
typography:
  display:
    fontFamily: "JetBrains Mono Variable, ui-monospace, SF Mono, Menlo, Consolas, monospace"
    fontSize: "72px"
    fontWeight: 200
    lineHeight: 1
    letterSpacing: "-0.04em"
  headline:
    fontFamily: "JetBrains Mono Variable, ui-monospace, SF Mono, Menlo, Consolas, monospace"
    fontSize: "34px"
    fontWeight: 300
    lineHeight: 1.2
    letterSpacing: "-0.03em"
  title:
    fontFamily: "JetBrains Mono Variable, ui-monospace, SF Mono, Menlo, Consolas, monospace"
    fontSize: "15px"
    fontWeight: 500
    lineHeight: 1.5
  body:
    fontFamily: "JetBrains Mono Variable, ui-monospace, SF Mono, Menlo, Consolas, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.5
    fontFeature: "\"zero\" 1, \"tnum\" 1"
  label:
    fontFamily: "JetBrains Mono Variable, ui-monospace, SF Mono, Menlo, Consolas, monospace"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: 1.5
rounded:
  none: "0px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "12px"
  lg: "16px"
  xl: "48px"
components:
  button-primary:
    backgroundColor: "{colors.ink}"
    textColor: "{colors.ground}"
    rounded: "{rounded.none}"
    padding: "5px 12px"
  button-primary-hover:
    backgroundColor: "{colors.ground}"
    textColor: "{colors.ink}"
  button-ghost:
    backgroundColor: "{colors.ground}"
    textColor: "{colors.ink}"
    rounded: "{rounded.none}"
    padding: "5px 12px"
  button-ghost-hover:
    backgroundColor: "{colors.ink}"
    textColor: "{colors.ground}"
  button-quiet:
    backgroundColor: "{colors.ground}"
    textColor: "{colors.dim}"
    rounded: "{rounded.none}"
    padding: "8px 12px"
  button-disabled:
    backgroundColor: "{colors.ground}"
    textColor: "{colors.dim}"
  tab-active:
    backgroundColor: "{colors.ink}"
    textColor: "{colors.ground}"
    height: "32px"
  tab-inactive:
    backgroundColor: "{colors.ground}"
    textColor: "{colors.dim}"
    height: "32px"
  list-row-selected:
    backgroundColor: "{colors.ink}"
    textColor: "{colors.ground}"
  tag:
    backgroundColor: "{colors.ink}"
    textColor: "{colors.ground}"
    padding: "0 4px"
  checkbox:
    size: "12px"
    rounded: "{rounded.none}"
---

# Design System: freedom

## Overview

**Creative North Star: "The Data Field"**

Disk usage is rendered as a field of hairline vertical bars on pure black, in the datamatics register: the screen is an instrument readout, not a dashboard. Size is never a color; it is bar density. A file that a tool can rebuild is not tinted; it turns solid white. The whole app speaks in one monospace voice, lower-case, with tabular numerals and slashed zeros, at a dense 12px base.

Depth, emphasis and state are all made of the same two values. Selection inverts (white ground, black text). De-focus lowers opacity rather than introducing a grey fill. Structure is drawn with 1px lines: full white for frame edges, translucent white for interior dividers. Motion is stepped, never eased: the scanning field ticks at about 12 fps, and a completed scan flashes the whole frame negative for one 70ms beat. Both are disabled under reduced motion.

**Key Characteristics:**
- Two values only: #000 ground, #fff ink; everything in between is alpha on white.
- One face: JetBrains Mono, lower-case copy, tabular numerals, slashed zero.
- Size encoded as hatch pitch (2px dense to 11px sparse); reclaimable encoded as solid white.
- Inversion is the universal state change: hover, selection, active tab, primary button.
- 1px hairlines everywhere, square corners everywhere.

## Colors

A strict monochrome: black ground, white ink, and two alpha steps of white for secondary text and lines.

### Primary
- **Signal White** (ink): all primary text, frame rules, hatch bars, the reclaimable fill, and the inverted ground of every selected or active element.

### Neutral
- **Field Black** (ground): the only background. Also the text color whenever an element inverts.
- **Dimmed Ink** (dim): secondary text (paths' parent segments, metadata, hints, labels, inactive tabs, quiet buttons).
- **Hairline** (rule): interior dividers (row separators, status-bar separators, tab dividers, crumb underline rule) and quiet/disabled button borders.

### Named Rules
**The Two-Value Rule.** Only #000 and #fff are fills. Any intermediate tone is white at reduced alpha on black (text, lines) or opacity on a whole element (de-focus, at 0.38). Never introduce a grey or a hue.

**The Solid-Means-Rebuildable Rule.** A solid white block in a data view means "a tool can regenerate this." Do not use solid white fill as decoration inside data displays; outside them it means selection or the primary action.

## Typography

**Display Font:** JetBrains Mono Variable (with ui-monospace, SF Mono, Menlo, Consolas)
**Body Font:** same
**Label/Mono Font:** same

**Character:** A single monospace face carries everything, from the 72px hairline wordmark to 11px tile labels; hierarchy comes from size and weight extremes (200 to 600), not from a second family.

### Hierarchy
- **Display** (200, 72px, 1, -0.04em): the app name on the start screen only.
- **Headline** (300, 34px, 1.2, -0.03em): live counters while scanning (files, folders, size, elapsed).
- **Title** (500, 15px): names of scan targets in a list.
- **Body** (400, 12px, 1.5): everything else: status line, rows, buttons, detail bar. Lede copy steps up to 14px in dim ink, max 36ch.
- **Label** (400, 11px): counter captions, row sub-labels (artifact kind), treemap tile labels.
- **Emphasis** (600, inherit size): figures that matter inside a line (free space, totals, the brand in the status bar). Use `<b>` in ink against dim surrounding text.

### Named Rules
**The Tabular Rule.** Numerals are always tabular with slashed zero (`font-variant-numeric: tabular-nums; font-feature-settings: "zero" 1`), and sizes are right-aligned in columns.

**The Lower-Case Rule.** All interface copy is lower-case, including the product name and button labels. Never uppercase, never title case.

## Layout

A fixed full-window desktop grid with no page scroll (`html, body { overflow: hidden }`); only lists scroll.

- **Results view:** 36px status line across the top; below it a flexible map column and a side column of `minmax(320px, 30%)`. The map column stacks a 32px breadcrumb bar, the treemap (12px/16px inset), and a detail footer (min 64px). The side column stacks 32px tabs, a list header, the scrolling list, and an action footer.
- **Start view:** two columns, `minmax(420px, 0.9fr)` intro and 1.1fr idle barcode field; intro padding 56px 48px 40px, targets pushed to the bottom with `margin-top: auto`.
- **Scanning view:** barcode field fills the top; a readout below with five equal counter columns separated by hairlines (28px 40px 32px padding).
- **Rhythm:** 4 / 8 / 12 / 16px for gaps and gutters, 48px for major separations on the start screen. Rows are tight (6px vertical padding).
- **Below 860px:** start collapses to one column and hides the idle field; results stack with the side column as a 300px bottom panel; counters go to three columns; hints hide (also below 1000px in the detail bar).

## Elevation & Depth

Flat. There are no shadows. Depth is expressed by inversion (a selected row, active tab or reclaimable tile becomes white ground) and by opacity (non-selected treemap leaves drop to 0.38 when something is selected). Selection on the treemap is a 2px white outline offset 2px; hover is a 1px outline offset 1px. Overlap order is set only with z-index on those outlined tiles.

### Named Rules
**The Inversion-Is-Depth Rule.** To raise something, invert it; to lower something, reduce its opacity. Never add a shadow, blur or tint.

## Shapes

Square corners everywhere (0 radius). Every border is 1px. Two weights of line: solid white for structural frame edges (status bar bottom, column splits, footers, top-level treemap tiles, buttons) and the translucent hairline for interior divisions. The recurring geometric motif is the 1px vertical bar repeated on a pitch, used as treemap hatch, the volume usage meter, the legend swatch, the bar caps on the primary wide button, and the canvas field.

## Components

### Buttons
Inverting slabs: every button swaps ink and ground on hover.
- **Shape:** square, 1px white border.
- **Primary:** white fill, black text, 500 weight, 5px 12px. Small variant 2px 10px; wide variant full width, 8px vertical, centered, with a hatch cap (14px of 1px bars on a 3px pitch) inset at each end.
- **Ghost:** black fill, white text; inverts to white on hover.
- **Quiet:** ghost with hairline border and dim text; used for "delete permanently", always separated from the trash action (28px spacer inline, 14px gap in a stack).
- **Danger (confirm step only):** primary fill plus a double ring (1px black, then 1px white) so the confirmation reads as heavier than a normal primary.
- **Disabled:** black fill, dim text, hairline border (not faded by opacity).
- **Focus:** 1px white outline, 2px offset (global `:focus-visible`).

### Tabs
Two equal tabs in a 32px bar, divided by hairlines. Active tab inverts to white; inactive is dim text. A tab may carry a bold total after its label.

### Lists
Rows of path, sub-label and right-aligned size. The parent part of a path is dim, the leaf segment is ink; long paths truncate from the left (rtl ellipsis) so the leaf survives. Hover underlines the path (3px offset). Selected row inverts. Checkboxes are 12px hollow squares that fill white when on (fill black inside an inverted row).

### Status Line and Breadcrumbs
A single-line 36px header of facts separated by 1px x 14px hairline ticks, with buttons pushed right. Breadcrumbs use dim segments, "/" separators, and ink for the current segment; hover underlines.

### Treemap (signature)
Two-level squarified treemap. Top-level tiles have a white 1px frame and an 18px header (name left, dim size right). Leaves are filled with 1px vertical bars whose pitch runs from 2px (largest) to 11px (smallest), scaled by square root of size. Reclaimable leaves are solid white with black text. A folder that contains some reclaimable content shows a solid white band rising from its base in proportion. Aggregated remainder tiles use a horizontal hatch and are inert. Labels sit on black (or white) chips so they stay legible over hatch.

### Barcode Field (signature)
Canvas field of 1px vertical bars on black: each band's density follows a data sample, with a dotted sine trace through it. Ticks at ~12 fps while active, frozen still under reduced motion. Used as the idle start-screen panel and the live scan display.

### Usage Meter
A 7px strip of 1px bars on a 3px pitch filling to the used percentage, with a 1px baseline and an end tick marking capacity.

## Do's and Don'ts

### Do:
- **Do** encode magnitude as bar pitch or density, never as color or tint.
- **Do** invert (white ground, black text) for hover, selection, active and primary states.
- **Do** use the `dim` alpha for secondary text and `rule` alpha for interior lines; reserve solid white lines for frame edges.
- **Do** keep permanent delete visually quieter and physically separated from move to trash, and require a confirm step.
- **Do** step animation in frames and disable it, plus the completion inversion, under `prefers-reduced-motion`.
- **Do** truncate paths from the left so the final segment stays visible.

### Don't:
- **Don't** introduce any hue, grey fill, gradient fade, or shadow.
- **Don't** round corners or use borders thicker than 1px (exceptions: the 2px treemap selection outline and the danger button's 1px black + 1px white ring, drawn as a spread-only box-shadow, which is a hairline, not a shadow).
- **Don't** add a second typeface or uppercase copy.
- **Don't** use solid white fill inside a data view for anything other than "rebuildable" or selection.

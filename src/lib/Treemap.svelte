<script lang="ts">
  import { bytes, type ViewNode } from "./api";
  import { squarify, type Rect } from "./treemap";

  let {
    view,
    selected = null,
    onselect,
    onopen,
    onhover,
  }: {
    view: ViewNode;
    selected?: number | null;
    onselect: (n: ViewNode) => void;
    onopen: (n: ViewNode) => void;
    onhover: (n: ViewNode | null) => void;
  } = $props();

  let w = $state(0);
  let h = $state(0);
  const HEAD = 18;
  const PAD = 3;

  type Tile = Rect & { node: ViewNode; depth: number; leaf: boolean; pitch: number; key: string };

  const tiles = $derived.by(() => {
    if (!w || !h) return [] as Tile[];
    const out: Tile[] = [];
    const max = Math.max(...view.children.flatMap((c) => (c.children.length ? c.children : [c])).map((c) => c.size), 1);
    const pitch = (s: number) => 2 + Math.round((1 - Math.sqrt(s / max)) * 9);
    for (const t of squarify(view.children, { x: 0, y: 0, w, h })) {
      const n = t.item;
      const hasKids = n.children.length > 0 && t.w > 40 && t.h > HEAD + 16;
      out.push({ ...t, node: n, depth: 1, leaf: !hasKids, pitch: pitch(n.size), key: `${n.id}-${n.other}` });
      if (hasKids) {
        for (const c of squarify(n.children, { x: t.x + PAD, y: t.y + HEAD, w: t.w - PAD * 2, h: t.h - HEAD - PAD })) {
          out.push({ ...c, node: c.item, depth: 2, leaf: true, pitch: pitch(c.item.size), key: `${c.item.id}-${c.item.other}-${n.id}` });
        }
      }
    }
    return out;
  });

  // Snap the reclaimable band to full height when the hatch left above it
  // would be a sliver under 4px.
  const recPct = (n: ViewNode, h: number) => {
    const r = n.size ? n.rec / n.size : 0;
    return (1 - r) * h < 4 ? 100 : r * 100;
  };
  const label = (t: Tile) => t.w > 64 && t.h > (t.leaf ? 34 : 14);
</script>

<div class="map" bind:clientWidth={w} bind:clientHeight={h} class:focus={selected !== null} role="group" aria-label="space map">
  {#each tiles as t (t.key)}
    {@const n = t.node}
    <button
      class="tile d{t.depth}"
      class:leaf={t.leaf}
      class:rec={n.kind > 0}
      class:other={n.other}
      class:sel={!n.other && selected === n.id}
      class:band={t.leaf && !n.kind && n.rec > 0}
      style="left:{t.x}px;top:{t.y}px;width:{t.w}px;height:{t.h}px;--pitch:{t.pitch}px;--r:{recPct(n, t.h)}%"
      disabled={n.other}
      title={n.other ? `${n.name} · ${bytes(n.size)}` : undefined}
      onclick={(e) => { e.stopPropagation(); onselect(n); }}
      ondblclick={(e) => { e.stopPropagation(); if (n.is_dir) onopen(n); }}
      onmouseenter={() => onhover(n)}
      onmouseleave={() => onhover(null)}
      onfocus={() => onhover(n)}
      onkeydown={(e) => { if (e.key === "Enter" && n.is_dir) { e.preventDefault(); onopen(n); } }}
    >
      {#if label(t)}
        {#if t.leaf}
          <span class="n">{n.name}</span>
          {#if t.h > 34}<span class="s">{bytes(n.size)}</span>{/if}
        {:else}
          <span class="head"><span class="hn">{n.name}</span>{#if t.w > 150}<span class="hs">{bytes(n.size)}</span>{/if}</span>
        {/if}
      {/if}
    </button>
  {/each}
</div>

<style>
  .map { position: relative; width: 100%; height: 100%; }
  .tile {
    position: absolute;
    overflow: hidden;
    border: 1px solid #000;
    color: #fff;
    font-size: 11px;
    line-height: 14px;
  }
  .tile.d1 { border: 1px solid #fff; }
  .tile.leaf { background: repeating-linear-gradient(90deg, #fff 0 1px, transparent 1px var(--pitch)); }
  .tile.d1.leaf { border-color: #fff; }
  .tile.rec { background: #fff; color: #000; }
  /* Reclaimable share of a mixed folder: a solid band rising from the base. */
  .tile.band { background: linear-gradient(to top, #fff var(--r), transparent var(--r)), repeating-linear-gradient(90deg, #fff 0 1px, transparent 1px var(--pitch)); }
  .tile.band .s { background: #fff; color: #000; }
  .tile.other { background: repeating-linear-gradient(0deg, rgba(255,255,255,.45) 0 1px, transparent 1px 4px); opacity: 1; }
  .n, .s { position: absolute; left: 4px; padding: 0 3px; white-space: nowrap; max-width: calc(100% - 8px); overflow: hidden; text-overflow: ellipsis; background: #000; }
  .n { top: 2px; }
  .s { bottom: 3px; }
  .head { position: absolute; left: 4px; right: 4px; top: 1px; display: flex; gap: 8px; white-space: nowrap; }
  .hn { min-width: 0; overflow: hidden; text-overflow: ellipsis; background: #000; padding: 0 3px; }
  .hs { flex: none; margin-left: auto; color: var(--dim); background: #000; padding: 0 3px; }
  .rec .n, .rec .s { background: #fff; color: #000; }
  .tile:not(:disabled):hover { outline: 1px solid #fff; outline-offset: 1px; z-index: 2; }
  .focus .tile.leaf:not(.sel) { opacity: 0.38; }
  .tile.sel { outline: 2px solid #fff; outline-offset: 2px; z-index: 3; opacity: 1; }
</style>

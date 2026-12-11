<script lang="ts">
  // A field of hairline bars. Each sample (bytes found in one 100 ms tick)
  // becomes a band whose bar density follows its size; a sine trace runs
  // through the lattice. Frozen to a still under reduced motion.
  import { onMount } from "svelte";

  let { samples = [] as number[], active = false, seed = 7 }: { samples?: number[]; active?: boolean; seed?: number } = $props();

  let canvas: HTMLCanvasElement;
  let w = $state(0);
  let h = $state(0);

  function rand(s: number) {
    return () => ((s = (s * 1664525 + 1013904223) >>> 0) / 4294967296);
  }

  function draw(t: number) {
    if (!canvas || !w || !h) return;
    const dpr = window.devicePixelRatio || 1;
    if (canvas.width !== Math.round(w * dpr)) { canvas.width = Math.round(w * dpr); canvas.height = Math.round(h * dpr); }
    const g = canvas.getContext("2d")!;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.fillStyle = "#000";
    g.fillRect(0, 0, w, h);
    g.fillStyle = "#fff";

    const data = samples.length ? samples : Array.from({ length: 64 }, (_, i) => 1 + Math.abs(Math.sin(i * 0.7 + seed)) * 40);
    const max = Math.max(...data, 1);
    const bandW = Math.max(6, Math.floor(w / Math.max(data.length, 48)));
    const r = rand(seed);
    let x = w;
    for (let i = data.length - 1; i >= 0 && x > 0; i--) {
      const v = Math.log1p(data[i]) / Math.log1p(max); // 0..1
      const pitch = 2 + Math.round((1 - v) * 9);
      const top = Math.round(h * (1 - (0.25 + 0.75 * v)));
      for (let bx = x - bandW; bx < x; bx += pitch) {
        if (r() < 0.12 + 0.5 * v) g.fillRect(Math.round(bx), top, 1, h - top);
      }
      x -= bandW;
    }
    // Sine lattice trace.
    g.fillStyle = "#fff";
    const phase = t / 900;
    for (let px = 0; px < w; px += 2) {
      const y = h * 0.5 + Math.sin(px / 46 + phase) * h * 0.18 * Math.sin(px / 310 + phase * 0.3);
      g.fillRect(px, Math.round(y), 1, 1);
    }
  }

  onMount(() => {
    const ro = new ResizeObserver(([e]) => { w = e.contentRect.width; h = e.contentRect.height; draw(0); });
    ro.observe(canvas.parentElement!);
    const still = matchMedia("(prefers-reduced-motion: reduce)");
    let raf = 0;
    let last = 0;
    const loop = (t: number) => {
      // Step frames (~12 fps): the field ticks, it does not glide.
      if (t - last > 83) { draw(active && !still.matches ? t : 0); last = t; }
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => { cancelAnimationFrame(raf); ro.disconnect(); };
  });
</script>

<div class="field" aria-hidden="true"><canvas bind:this={canvas} style:width="{w}px" style:height="{h}px"></canvas></div>

<style>
  .field { position: relative; width: 100%; height: 100%; overflow: hidden; }
  canvas { position: absolute; inset: 0; display: block; }
</style>

<script lang="ts">
  import { onMount, tick } from "svelte";
  import { api, bytes, count, listen, isTauri, type Done, type Entry, type NodeInfo, type Progress, type ViewNode, type Volume } from "$lib/api";
  import Barcode from "$lib/Barcode.svelte";
  import Treemap from "$lib/Treemap.svelte";

  type Phase = "start" | "scanning" | "ready";
  let phase = $state<Phase>("start");

  // start
  let home = $state<string | null>(null);
  let volumes = $state<Volume[]>([]);
  let startError = $state("");

  // scanning
  let progress = $state<Progress | null>(null);
  let samples = $state<number[]>([]);
  let lastBytes = 0;
  let scanPath = $state("");

  // ready
  let done = $state<Done | null>(null);
  let volume = $state<Volume | null>(null);
  let kinds = $state<[string, string][]>([]);
  let cur = $state(0);
  let view = $state<ViewNode | null>(null);
  let info = $state<NodeInfo | null>(null);
  let selected = $state<NodeInfo | null>(null);
  let hover = $state<ViewNode | null>(null);
  let tab = $state<"reclaim" | "files">("reclaim");
  let rec = $state<Entry[]>([]);
  let files = $state<Entry[]>([]);
  let checked = $state<Set<number>>(new Set());
  let confirm = $state<null | { ids: number[]; size: number; from: "list" | "detail" }>(null);
  let busy = $state(false);
  let notice = $state("");

  const recTotal = $derived(rec.reduce((a, e) => a + e.size, 0));
  const checkedSize = $derived(rec.filter((e) => checked.has(e.id)).reduce((a, e) => a + e.size, 0));
  const kindLabel = (k: number) => kinds[k]?.[0] ?? "";
  const kindRegen = (k: number) => kinds[k]?.[1] ?? "";

  onMount(() => {
    api.homeDir().then((h) => (home = h));
    api.volumes().then((v) => (volumes = v));
    api.kinds().then((k) => (kinds = k));
    // Browser preview only: ?autoscan jumps straight to results (used for screenshots).
    if (!isTauri && location.search.includes("autoscan")) setTimeout(() => scan("/Users/demo"), 50);
    const offs = [
      listen<Progress>("scan-progress", (p) => {
        progress = p;
        samples = [...samples.slice(-199), Math.max(0, p.bytes - lastBytes)];
        lastBytes = p.bytes;
      }),
      listen<Done>("scan-done", async (d) => {
        done = d;
        await openNode(0);
        volume = await api.volumeFor(d.root);
        phase = "ready";
        flash();
      }),
    ];
    return () => offs.forEach((p) => p.then((off) => off()));
  });

  function flash() {
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    document.body.classList.add("invert");
    setTimeout(() => document.body.classList.remove("invert"), 70);
  }

  async function scan(path: string) {
    startError = "";
    scanPath = path;
    samples = [];
    lastBytes = 0;
    progress = null;
    selected = null;
    checked = new Set();
    confirm = null;
    notice = "";
    try {
      await api.startScan(path);
      phase = "scanning";
    } catch (e) {
      startError = String(e);
    }
  }

  async function pick() {
    const p = await api.pickFolder();
    if (p) scan(p);
  }

  async function openNode(id: number) {
    cur = id;
    const [v, i, r, f] = await Promise.all([api.view(id), api.node(id), api.reclaimable(id), api.topFiles(id)]);
    view = v;
    info = i;
    rec = r;
    files = f;
    checked = new Set([...checked].filter((c) => r.some((e) => e.id === c)));
    if (selected && !i.ancestors.some(([a]) => a === selected!.id) && selected.id !== id) {
      // keep selection only if still inside the view
      selected = r.some((e) => e.id === selected!.id) || f.some((e) => e.id === selected!.id) ? selected : null;
    } else selected = null;
  }

  async function select(id: number) {
    confirm = null;
    selected = selected?.id === id ? null : await api.node(id);
  }

  function up() {
    if (!info || info.ancestors.length < 2) return;
    openNode(info.ancestors[info.ancestors.length - 2][0]);
  }

  function toggle(id: number) {
    const s = new Set(checked);
    s.has(id) ? s.delete(id) : s.add(id);
    checked = s;
  }
  function toggleAll() {
    checked = checked.size === rec.length ? new Set() : new Set(rec.map((e) => e.id));
  }

  async function act(kind: "trash" | "delete", ids: number[]) {
    if (!ids.length || busy) return;
    busy = true;
    try {
      const r = kind === "trash" ? await api.trash(ids) : await api.remove(ids);
      const verb = kind === "trash" ? "moved to trash" : "deleted";
      notice = `${r.removed} ${r.removed === 1 ? "item" : "items"} ${verb} · ${bytes(r.freed)} freed` + (r.failed.length ? ` · ${r.failed.length} failed: ${r.failed[0]}` : "");
      confirm = null;
      selected = null;
      checked = new Set();
      await openNode(cur);
      if (done) volume = await api.volumeFor(done.root);
    } catch (e) {
      notice = `could not remove: ${e}`;
    } finally {
      busy = false;
    }
  }

  function onkey(e: KeyboardEvent) {
    if (phase !== "ready" || (e.target as HTMLElement)?.tagName === "INPUT") return;
    if (e.key === "Escape") {
      if (confirm) confirm = null;
      else if (selected) selected = null;
      else up();
    } else if (e.key === "Backspace") up();
  }

  const used = (v: Volume) => v.total - v.available;
  const pct = (a: number, b: number) => (b ? Math.round((a / b) * 100) : 0);
  const secs = (ms: number) => (ms / 1000).toFixed(1) + " s";
  const tail = (p: string) => {
    const parts = p.split("/");
    return { head: parts.slice(0, -1).join("/"), last: parts[parts.length - 1] };
  };
</script>

<svelte:window onkeydown={onkey} />

{#if phase === "start"}
  <main class="start">
    <section class="intro">
      <h1>freedom</h1>
      <p class="lede">find what fills the disk.<br />reclaim what your tools can rebuild.</p>

      <div class="targets">
        {#if home}
          <button class="target" onclick={() => scan(home!)}>
            <span class="t-name">home</span>
            <span class="t-path">{home}</span>
            <span class="t-meta">recommended · fastest</span>
          </button>
        {/if}
        {#each volumes as v (v.mount)}
          <button class="target" onclick={() => scan(v.mount)}>
            <span class="t-name">{v.name.toLowerCase() || v.mount}</span>
            <span class="t-path">{v.mount}</span>
            <span class="t-meta">{bytes(used(v))} of {bytes(v.total)} used · {bytes(v.available)} free</span>
            <span class="usage" style="--u:{pct(used(v), v.total)}%" aria-label="{pct(used(v), v.total)}% used"></span>
          </button>
        {/each}
        <button class="target" onclick={pick}>
          <span class="t-name">choose a folder</span>
          <span class="t-path">scan any directory</span>
        </button>
      </div>
      {#if startError}<p class="err">{startError}</p>{/if}
      {#if !isTauri}<p class="demo">preview mode · synthetic data</p>{/if}
    </section>
    <section class="idle"><Barcode seed={11} /></section>
  </main>
{:else if phase === "scanning"}
  <main class="scanning">
    <div class="wave"><Barcode {samples} active={true} /></div>
    <div class="readout">
      <div class="cols">
        <div><span class="k">files</span><span class="v">{count(progress?.files ?? 0)}</span></div>
        <div><span class="k">folders</span><span class="v">{count(progress?.dirs ?? 0)}</span></div>
        <div><span class="k">size</span><span class="v">{bytes(progress?.bytes ?? 0)}</span></div>
        <div><span class="k">unreadable</span><span class="v">{count(progress?.errors ?? 0)}</span></div>
        <div><span class="k">elapsed</span><span class="v">{secs(progress?.elapsed_ms ?? 0)}</span></div>
      </div>
      <div class="current">
        <span class="k">scanning {scanPath}</span>
        <span class="path"><bdi>{progress?.current || " "}</bdi></span>
      </div>
      <button class="btn ghost" onclick={() => api.cancelScan()}>stop and show results</button>
    </div>
  </main>
{:else if view && info}
  <div class="app">
    <header class="status">
      <span class="brand">freedom</span>
      <span class="sep"></span>
      <span class="root" title={done?.root}>{done?.root}</span>
      {#if volume}<span class="sep"></span><span><b>{bytes(volume.available)}</b> free of {bytes(volume.total)}</span>{/if}
      <span class="sep"></span>
      <span>{count(done?.items ?? 0)} files</span>
      <span class="sep"></span>
      <span>{secs(done?.elapsed_ms ?? 0)}</span>
      {#if done?.errors}
        <span class="sep"></span>
        <span class="dim" title="folders the app could not read. on macos, grant full disk access in system settings › privacy & security to include them.">{count(done.errors)} unreadable</span>
      {/if}
      {#if done?.cancelled}<span class="sep"></span><span class="dim">partial scan</span>{/if}
      <span class="grow"></span>
      <button class="btn small" onclick={() => done && scan(done.root)}>rescan</button>
      <button class="btn small ghost" onclick={() => (phase = "start")}>new scan</button>
    </header>

    <section class="mapcol">
      <nav class="crumbs" aria-label="location">
        {#each info.ancestors as [id, name], i (id)}
          {#if i > 0}<span class="slash">/</span>{/if}
          <button class:here={id === cur} onclick={() => openNode(id)}>{name}</button>
        {/each}
        <span class="grow"></span>
        <span class="dim">{bytes(info.size)} · {count(info.items)} files</span>
      </nav>

      <div class="mapwrap" onclick={() => (selected = null)} role="presentation">
        {#if view.children.length}
          <Treemap
            {view}
            selected={selected?.id ?? null}
            onselect={(n) => select(n.id)}
            onopen={(n) => openNode(n.id)}
            onhover={(n) => (hover = n)}
          />
        {:else}
          <p class="empty">this folder is empty.</p>
        {/if}
      </div>

      <footer class="detail" aria-live="polite">
        {#if selected}
          <div class="d-main">
            <span class="d-path" title={selected.path}><bdi>{selected.path}</bdi></span>
            <span class="d-meta">
              <b>{bytes(selected.size)}</b>{#if selected.is_dir} · {count(selected.items)} files{/if}
              {#if selected.kind}<span class="tag">{selected.kind_label}</span> rebuilt by {selected.kind_regen}{/if}
            </span>
          </div>
          {#if confirm?.from === "detail"}
            <div class="d-actions">
              <span class="warn">delete {bytes(selected.size)} permanently? this cannot be undone.</span>
              <button class="btn danger" disabled={busy} onclick={() => act("delete", [selected!.id])}>delete forever</button>
              <button class="btn ghost" onclick={() => (confirm = null)}>cancel</button>
            </div>
          {:else}
            <div class="d-actions">
              {#if selected.is_dir}<button class="btn ghost" onclick={() => openNode(selected!.id)}>open</button>{/if}
              <button class="btn ghost" onclick={() => api.reveal(selected!.id)}>{navigator.platform.startsWith("Mac") ? "reveal in finder" : "show in folder"}</button>
              <button class="btn" disabled={busy} onclick={() => act("trash", [selected!.id])}>move to trash</button>
              <span class="isolate"></span>
              <button class="btn ghost quiet" onclick={() => (confirm = { ids: [selected!.id], size: selected!.size, from: "detail" })}>delete permanently</button>
            </div>
          {/if}
        {:else if hover && !hover.other}
          <div class="d-main">
            <span class="d-path">{hover.name}</span>
            <span class="d-meta"><b>{bytes(hover.size)}</b>{#if hover.is_dir} · {count(hover.items)} files{/if}{#if hover.kind}<span class="tag">{kindLabel(hover.kind)}</span>{kindRegen(hover.kind)}{/if}</span>
          </div>
          <span class="hint">click to select · double-click to open</span>
        {:else}
          <div class="d-main">
            <span class="d-meta legend">
              <span class="lg"><span class="sw bars"></span>denser bars = larger</span>
              <span class="lg"><span class="sw solid"></span>solid white = rebuilt by a tool</span>
            </span>
          </div>
          <span class="hint">esc / backspace to go up</span>
        {/if}
      </footer>
    </section>

    <aside class="side">
      <div class="tabs" role="tablist">
        <button role="tab" aria-selected={tab === "reclaim"} class:on={tab === "reclaim"} onclick={() => (tab = "reclaim")}><span class="tl">reclaimable</span><b>{bytes(recTotal)}</b></button>
        <button role="tab" aria-selected={tab === "files"} class:on={tab === "files"} onclick={() => (tab = "files")}>largest files</button>
      </div>

      {#if tab === "reclaim"}
        {#if rec.length}
          <div class="listhead">
            <button class="chk" class:on={checked.size === rec.length} aria-label="select all" onclick={toggleAll}></button>
            <span>{rec.length} folders tools can rebuild</span>
          </div>
          <ul class="list">
            {#each rec as e (e.id)}
              {@const p = tail(e.path)}
              <li class:sel={selected?.id === e.id} class:checked={checked.has(e.id)}>
                <button class="chk" class:on={checked.has(e.id)} aria-label="select {e.path}" onclick={() => toggle(e.id)}></button>
                <button class="row" onclick={() => select(e.id)}>
                  <span class="r-path"><bdi><span class="r-head">{p.head ? p.head + "/" : ""}</span>{p.last}</bdi></span>
                  <span class="r-kind">{kindLabel(e.kind)}</span>
                  <span class="r-size">{bytes(e.size)}</span>
                </button>
              </li>
            {/each}
          </ul>
        {:else}
          <p class="empty side-empty">nothing here that a tool can rebuild. check largest files instead.</p>
        {/if}
      {:else}
        <ul class="list">
          {#each files as e (e.id)}
            {@const p = tail(e.path)}
            <li class:sel={selected?.id === e.id}>
              <button class="row nochk" onclick={() => select(e.id)}>
                <span class="r-path"><bdi><span class="r-head">{p.head ? p.head + "/" : ""}</span>{p.last}</bdi></span>
                <span class="r-size">{bytes(e.size)}</span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}

      <div class="sidefoot">
        {#if notice}<p class="notice">{notice}</p>{/if}
        {#if tab === "reclaim"}
          {#if confirm?.from === "list"}
            <p class="warn">delete {confirm.ids.length} folders ({bytes(confirm.size)}) permanently? this cannot be undone.</p>
            <div class="pair">
              <button class="btn danger" disabled={busy} onclick={() => act("delete", confirm!.ids)}>delete forever</button>
              <button class="btn ghost" onclick={() => (confirm = null)}>cancel</button>
            </div>
          {:else}
            <p class="sum"><span>{checked.size} selected</span><b>{bytes(checkedSize)}</b></p>
            <button class="btn wide" disabled={!checked.size || busy} onclick={() => act("trash", [...checked])}>move {checked.size || ""} to trash</button>
            <button class="btn ghost quiet wide" disabled={!checked.size || busy} onclick={() => (confirm = { ids: [...checked], size: checkedSize, from: "list" })}>delete permanently</button>
          {/if}
        {/if}
      </div>
    </aside>
  </div>
{/if}

<style>
  /* ---------- start ---------- */
  .start { height: 100vh; display: grid; grid-template-columns: minmax(420px, 0.9fr) 1.1fr; }
  .intro { padding: 56px 48px 40px; display: flex; flex-direction: column; border-right: 1px solid #fff; overflow: auto; }
  h1 { font-size: 72px; font-weight: 200; letter-spacing: -0.04em; line-height: 1; }
  .lede { margin-top: 20px; font-size: 14px; color: var(--dim); max-width: 36ch; }
  .targets { margin-top: auto; padding-top: 48px; display: flex; flex-direction: column; border-top: 1px solid #fff; }
  .target { display: grid; grid-template-columns: 1fr auto; gap: 2px 16px; padding: 14px 0; border-bottom: 1px solid var(--rule); position: relative; }
  .target:hover, .target:focus-visible { background: #fff; color: #000; outline: none; padding-inline: 10px; margin-inline: -10px; }
  .target:hover .t-path, .target:hover .t-meta { color: #000; }
  .t-name { font-size: 15px; font-weight: 500; }
  .t-path { grid-column: 1; color: var(--dim); }
  .t-meta { grid-column: 2; grid-row: 1 / span 2; align-self: center; color: var(--dim); text-align: right; }
  .usage { grid-column: 1 / -1; height: 7px; margin-top: 8px; border-bottom: 1px solid currentColor; background: repeating-linear-gradient(90deg, currentColor 0 1px, transparent 1px 3px) 0 0 / var(--u) 100% no-repeat; position: relative; }
  .usage::after { content: ""; position: absolute; right: 0; bottom: 0; width: 1px; height: 7px; background: currentColor; }
  .err { margin-top: 16px; }
  .demo { margin-top: 16px; color: var(--dim); }
  .idle { position: relative; }

  /* ---------- scanning ---------- */
  .scanning { height: 100vh; display: grid; grid-template-rows: 1fr auto; }
  .wave { position: relative; border-bottom: 1px solid #fff; }
  .readout { padding: 28px 40px 32px; display: grid; gap: 22px; }
  .cols { display: grid; grid-template-columns: repeat(5, 1fr); }
  .cols > div { display: flex; flex-direction: column; border-left: 1px solid var(--rule); padding-left: 14px; }
  .cols > div:first-child { border-left: 0; padding-left: 0; }
  .k { color: var(--dim); font-size: 11px; }
  .v { font-size: 34px; font-weight: 300; letter-spacing: -0.03em; line-height: 1.2; }
  .current { display: flex; flex-direction: column; min-width: 0; }
  .current .path { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; direction: rtl; text-align: left; }
  .scanning .btn { justify-self: start; }

  /* ---------- app ---------- */
  .app { height: 100vh; display: grid; grid-template-columns: 1fr minmax(320px, 30%); grid-template-rows: 36px 1fr; }
  .status { grid-column: 1 / -1; display: flex; align-items: center; gap: 12px; padding: 0 12px 0 16px; border-bottom: 1px solid #fff; white-space: nowrap; overflow: hidden; }
  .brand { font-weight: 600; }
  .sep { width: 1px; height: 14px; background: var(--rule); flex: none; }
  .root { overflow: hidden; text-overflow: ellipsis; min-width: 60px; }
  .status b { font-weight: 600; }
  .grow { flex: 1; }
  .dim { color: var(--dim); }

  .mapcol { display: grid; grid-template-rows: 32px 1fr auto; min-width: 0; min-height: 0; }
  .crumbs { display: flex; align-items: center; gap: 4px; padding: 0 16px; border-bottom: 1px solid var(--rule); white-space: nowrap; overflow: hidden; }
  .crumbs button { color: var(--dim); padding: 2px 0; }
  .crumbs button:hover { color: #fff; text-decoration: underline; text-underline-offset: 3px; }
  .crumbs button.here { color: #fff; }
  .slash { color: var(--dim); }
  .mapwrap { position: relative; margin: 12px 16px; min-height: 0; }
  .empty { color: var(--dim); padding: 16px 0; }

  .detail { border-top: 1px solid #fff; padding: 10px 16px; min-height: 64px; display: flex; align-items: center; gap: 16px; }
  .d-main { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .d-path { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; direction: rtl; text-align: left; }
  .d-meta { color: var(--dim); display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .d-meta b { color: #fff; font-weight: 600; }
  .tag { background: #fff; color: #000; padding: 0 4px; }
  .d-actions { display: flex; gap: 8px; align-items: center; flex: none; }
  .isolate { width: 28px; }
  .hint { color: var(--dim); flex: none; }
  .legend { gap: 6px 20px; }
  .lg { display: inline-flex; align-items: center; gap: 8px; white-space: nowrap; }
  .sw { display: inline-block; width: 22px; height: 10px; border: 1px solid #fff; }
  .sw.bars { background: repeating-linear-gradient(90deg, #fff 0 1px, transparent 1px 3px); }
  .sw.solid { background: #fff; }
  .warn { color: #fff; }

  .btn { border: 1px solid #fff; background: #fff; color: #000; padding: 5px 12px; font-weight: 500; white-space: nowrap; }
  .btn:not(:disabled):hover { background: #000; color: #fff; }
  .btn.ghost { background: #000; color: #fff; }
  .btn.ghost:not(:disabled):hover { background: #fff; color: #000; }
  .btn.quiet { border-color: var(--rule); color: var(--dim); }
  .btn.danger { background: #fff; color: #000; box-shadow: 0 0 0 1px #000, 0 0 0 2px #fff; }
  .btn.small { padding: 2px 10px; }
  .btn.wide { width: 100%; padding: 8px 12px; text-align: center; }
  .btn:disabled { opacity: 1; background: #000; color: var(--dim); border-color: var(--rule); }
  /* Bar caps on the primary action, the field's own button grammar. */
  .btn.wide:not(.ghost) { position: relative; padding-inline: 32px; }
  .btn.wide:not(.ghost)::before, .btn.wide:not(.ghost)::after { content: ""; position: absolute; top: 5px; bottom: 5px; width: 14px; background: repeating-linear-gradient(90deg, currentColor 0 1px, transparent 1px 3px); }
  .btn.wide:not(.ghost)::before { left: 8px; }
  .btn.wide:not(.ghost)::after { right: 8px; }

  /* ---------- side ---------- */
  .side { border-left: 1px solid #fff; display: grid; grid-template-rows: 32px auto 1fr auto; min-height: 0; min-width: 0; }
  .tabs { display: flex; border-bottom: 1px solid var(--rule); }
  .tabs button { flex: 1; padding: 0 12px; white-space: nowrap; overflow: hidden; display: flex; align-items: center; gap: 6px; min-width: 0; color: var(--dim); border-right: 1px solid var(--rule); text-align: left; }
  .tabs button:last-child { border-right: 0; }
  .tabs button.on { background: #fff; color: #000; }
  .tabs button .tl { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .tabs button b { font-weight: 600; flex: none; }
  .listhead { display: flex; gap: 10px; align-items: center; padding: 8px 12px; color: var(--dim); border-bottom: 1px solid var(--rule); }
  .list { list-style: none; overflow: auto; min-height: 0; }
  .list li { display: flex; align-items: center; gap: 10px; padding: 0 12px; border-bottom: 1px solid rgba(255,255,255,.1); }
  .list li.sel { background: #fff; color: #000; }
  .list li.sel .r-head, .list li.sel .r-kind { color: rgba(0,0,0,.6); }
  .list li.sel .chk { border-color: #000; }
  .list li.sel .chk.on { background: #000; }
  .row { flex: 1; min-width: 0; display: grid; grid-template-columns: 1fr auto; gap: 0 10px; padding: 6px 0; }
  .r-path { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; direction: rtl; text-align: left; }
  .r-head { color: var(--dim); }
  .r-kind { grid-row: 2; color: var(--dim); font-size: 11px; }
  .r-size { grid-column: 2; grid-row: 1 / span 2; align-self: center; text-align: right; }
  .list li:not(.sel) .row:hover .r-path { text-decoration: underline; text-underline-offset: 3px; }
  .chk { width: 12px; height: 12px; border: 1px solid #fff; flex: none; }
  .chk.on { background: #fff; }
  .side-empty { padding: 16px 12px; }
  .sidefoot { border-top: 1px solid #fff; padding: 12px; display: flex; flex-direction: column; gap: 8px; }
  .sidefoot .quiet { margin-top: 14px; }
  .sum { display: flex; justify-content: space-between; color: var(--dim); }
  .sum b { color: #fff; font-weight: 600; }
  .notice { color: var(--dim); overflow-wrap: anywhere; }
  .pair { display: flex; gap: 8px; }

  @media (max-width: 860px) {
    .start { grid-template-columns: 1fr; }
    .idle { display: none; }
    .cols { grid-template-columns: repeat(3, 1fr); row-gap: 16px; }
    .app { grid-template-columns: 1fr; grid-template-rows: 36px 1fr 300px; }
    .side { border-left: 0; border-top: 1px solid #fff; }
    .hint { display: none; }
  }
  @media (max-width: 1000px) {
    .detail .hint { display: none; }
  }
</style>

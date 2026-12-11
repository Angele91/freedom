// Synthetic data for previewing the UI in a plain browser (no Tauri).
// Every name and size here is invented.

type N = { id: number; name: string; size: number; items: number; is_dir: boolean; kind: number; parent: number; children: number[]; gone?: boolean };

const KINDS: [string, string][] = [
  ["", ""],
  ["node_modules", "npm / pnpm / yarn install"],
  ["rust target", "cargo build"],
  ["xcode deriveddata", "rebuilt by xcode on next build"],
  ["xcode device support", "re-copied when a device connects"],
  ["app cache", "apps recreate their caches"],
  ["package cache", "re-downloaded on next install"],
  ["python env / cache", "pip install / python recreates it"],
  ["web build cache", "next dev / vite / turbo rebuild it"],
  ["gradle build", "gradle build"],
  ["cocoapods", "pod install"],
  ["simulator cache", "recreated by xcode"],
];

const G = 1e9, M = 1e6;
type Spec = [string, number, number?, Spec[]?];
const spec: Spec = ["/Users/demo", 0, 0, [
  ["Library", 0, 0, [
    ["Developer", 0, 0, [["Xcode", 0, 0, [["DerivedData", 41 * G, 3], ["iOS DeviceSupport", 14 * G, 4], ["Archives", 6 * G]]], ["CoreSimulator", 0, 0, [["Devices", 22 * G], ["Caches", 9 * G, 11]]]]],
    ["Application Support", 34 * G], ["Containers", 30 * G], ["Caches", 22 * G, 5], ["Mail", 4 * G],
  ]],
  ["code", 0, 0, [
    ["web-shop", 0, 0, [["node_modules", 2.1 * G, 1], [".next", 0.9 * G, 8], ["src", 80 * M]]],
    ["engine", 0, 0, [["target", 18 * G, 2], ["src", 40 * M]]],
    ["api", 0, 0, [["node_modules", 1.4 * G, 1], ["dist", 120 * M]]],
    ["ml-notebooks", 0, 0, [[".venv", 6.2 * G, 7], ["data", 11 * G]]],
    ["mobile", 0, 0, [["ios", 0, 0, [["Pods", 2.4 * G, 10]]], ["android", 0, 0, [["build", 3.1 * G, 9], [".gradle", 1.2 * G, 9]]], ["node_modules", 1.8 * G, 1]]],
    ["cli-tools", 0, 0, [["target", 9.3 * G, 2]]],
  ]],
  ["Movies", 0, 0, [["Final Cut Library.fcpbundle", 36 * G], ["screen recordings", 18 * G]]],
  ["Downloads", 0, 0, [["Xcode_16.dmg", 11 * G], ["ubuntu-24.04.iso", 6 * G], ["misc", 14 * G]]],
  ["Pictures", 0, 0, [["Photos Library.photoslibrary", 12 * G]]],
  [".cargo", 0, 0, [["registry", 4.6 * G, 6]]],
  [".npm", 3.3 * G, 6],
  ["Documents", 8 * G],
]];

const nodes: N[] = [];
function build(s: Spec, parent: number): number {
  const [name, size, kind = 0, kids] = s;
  const id = nodes.length;
  nodes.push({ id, name, size, items: 0, is_dir: !!kids || kind > 0, kind, parent, children: [] });
  if (kids) {
    for (const k of kids) nodes[id].children.push(build(k, id));
    nodes[id].size = nodes[id].children.reduce((a, c) => a + nodes[c].size, 0);
    nodes[id].items = nodes[id].children.reduce((a, c) => a + nodes[c].items, 0);
  } else {
    nodes[id].items = nodes[id].is_dir ? Math.round(size / 180000) : 1;
  }
  nodes[id].children.sort((a, b) => nodes[b].size - nodes[a].size);
  return id;
}
build(spec, -1);
nodes[0].is_dir = true;

const recOf = (id: number): number => (nodes[id].gone ? 0 : nodes[id].kind ? nodes[id].size : nodes[id].children.reduce((a, c) => a + recOf(c), 0));
const kids = (id: number) => nodes[id].children.filter((c) => !nodes[c].gone);
const rel = (id: number) => {
  const p: string[] = [];
  for (let c = id; c > 0; c = nodes[c].parent) p.push(nodes[c].name);
  return p.reverse().join("/");
};
const entry = (id: number) => ({ id, path: rel(id), size: nodes[id].size, items: nodes[id].items, is_dir: nodes[id].is_dir, kind: nodes[id].kind });

function view(id: number, depth: number, max: number): unknown {
  const n = nodes[id];
  const ch = depth > 0 ? kids(id) : [];
  const out = ch.slice(0, max).map((c) => view(c, depth - 1, Math.max(6, max >> 1)));
  const rest = ch.slice(max);
  if (rest.length) out.push({ id, name: `${rest.length} smaller`, size: rest.reduce((a, c) => a + nodes[c].size, 0), rec: rest.reduce((a, c) => a + recOf(c), 0), items: 0, is_dir: false, kind: 0, other: true, children: [] });
  return { id, name: n.name, size: n.size, rec: recOf(id), items: n.items, is_dir: n.is_dir, kind: n.kind, other: false, children: out };
}

function remove(ids: number[]) {
  let freed = 0;
  for (const id of ids) {
    const n = nodes[id];
    if (!n || n.gone || id === 0) continue;
    n.gone = true;
    freed += n.size;
    for (let c = n.parent; c >= 0; c = nodes[c].parent) {
      nodes[c].size -= n.size;
      nodes[c].items -= n.items;
    }
  }
  return { freed, removed: ids.length, failed: [] };
}

const listeners: Record<string, ((p: unknown) => void)[]> = {};
export function mockListen(ev: string, cb: (p: unknown) => void) {
  (listeners[ev] ??= []).push(cb);
  return Promise.resolve(() => (listeners[ev] = listeners[ev].filter((f) => f !== cb)));
}
const emit = (ev: string, p: unknown) => listeners[ev]?.forEach((f) => f(p));

let cancelled = false;
function fakeScan(path: string) {
  cancelled = false;
  const total = nodes[0].size, files = nodes[0].items;
  const t0 = performance.now(), dur = 2600;
  const tick = () => {
    const t = Math.min(1, (performance.now() - t0) / dur);
    const e = 1 - Math.pow(1 - t, 2);
    emit("scan-progress", { files: Math.round(files * e), dirs: Math.round(41000 * e), bytes: Math.round(total * e * (0.9 + Math.random() * 0.1)), errors: 3, current: path + "/" + rel(1 + Math.floor(Math.random() * (nodes.length - 1))), elapsed_ms: performance.now() - t0 });
    if (t < 1 && !cancelled) setTimeout(tick, 100);
    else emit("scan-done", { root: path, size: total, items: files, dirs: 41213, errors: 3, elapsed_ms: performance.now() - t0, cancelled });
  };
  setTimeout(tick, 100);
}

export async function mockInvoke<T>(cmd: string, a: Record<string, any> = {}): Promise<T> {
  const r = ((): unknown => {
    switch (cmd) {
      case "start_scan": nodes[0].name = a.path; return fakeScan(a.path);
      case "cancel_scan": cancelled = true; return;
      case "get_view": return view(a.id, a.depth, a.maxChildren);
      case "get_node": {
        const n = nodes[a.id];
        const anc: [number, string][] = [];
        for (let c = a.id; c >= 0; c = nodes[c].parent) anc.unshift([c, nodes[c].name]);
        return { id: n.id, name: n.name, path: nodes[0].name + (a.id ? "/" + rel(a.id) : ""), size: n.size, items: n.items, is_dir: n.is_dir, kind: n.kind, kind_label: KINDS[n.kind][0], kind_regen: KINDS[n.kind][1], ancestors: anc };
      }
      case "top_files": {
        const out: number[] = [];
        const walk = (id: number) => kids(id).forEach((c) => (nodes[c].is_dir && nodes[c].children.length ? walk(c) : out.push(c)));
        walk(a.id);
        return out.filter((c) => !nodes[c].kind).sort((x, y) => nodes[y].size - nodes[x].size).slice(0, a.limit).map(entry);
      }
      case "reclaimable": {
        const out: number[] = [];
        const walk = (id: number) => kids(id).forEach((c) => (nodes[c].kind ? out.push(c) : walk(c)));
        walk(a.id);
        return out.sort((x, y) => nodes[y].size - nodes[x].size).slice(0, a.limit).map(entry);
      }
      case "kinds": return KINDS;
      case "home_dir": return "/Users/demo";
      case "volumes": return [{ name: "Macintosh HD", mount: "/", total: 494 * G, available: 61 * G }, { name: "Archive", mount: "/Volumes/Archive", total: 2000 * G, available: 1210 * G }];
      case "volume_for": return { name: "Macintosh HD", mount: "/", total: 494 * G, available: 61 * G + (nodes.filter((n) => n.gone && !nodes[n.parent]?.gone).reduce((s, n) => s + n.size, 0)) };
      case "reveal": return;
      case "trash_items":
      case "delete_items": return remove(a.ids);
    }
  })();
  return r as T;
}

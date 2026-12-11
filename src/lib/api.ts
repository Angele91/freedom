import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import { mockInvoke, mockListen } from "./mock";

export type ViewNode = {
  id: number;
  name: string;
  size: number;
  items: number;
  /** Bytes in the subtree that tools can rebuild. */
  rec: number;
  is_dir: boolean;
  kind: number;
  other: boolean;
  children: ViewNode[];
};
export type Entry = { id: number; path: string; size: number; items: number; is_dir: boolean; kind: number };
export type NodeInfo = {
  id: number;
  name: string;
  path: string;
  size: number;
  items: number;
  is_dir: boolean;
  kind: number;
  kind_label: string;
  kind_regen: string;
  ancestors: [number, string][];
};
export type Volume = { name: string; mount: string; total: number; available: number };
export type Progress = { files: number; dirs: number; bytes: number; errors: number; current: string; elapsed_ms: number };
export type Done = { root: string; size: number; items: number; dirs: number; errors: number; elapsed_ms: number; cancelled: boolean };
export type RemoveResult = { freed: number; removed: number; failed: string[] };

/** Outside Tauri (plain browser preview) the app runs on synthetic data. */
export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return isTauri ? tauriInvoke<T>(cmd, args) : mockInvoke<T>(cmd, args);
}

export function listen<T>(event: string, cb: (payload: T) => void): Promise<() => void> {
  return isTauri ? tauriListen<T>(event, (e) => cb(e.payload)) : mockListen(event, cb as (p: unknown) => void);
}

export const api = {
  startScan: (path: string) => call<void>("start_scan", { path }),
  cancelScan: () => call<void>("cancel_scan"),
  view: (id: number, depth = 2, maxChildren = 40) => call<ViewNode>("get_view", { id, depth, maxChildren }),
  node: (id: number) => call<NodeInfo>("get_node", { id }),
  topFiles: (id: number, limit = 60) => call<Entry[]>("top_files", { id, limit }),
  reclaimable: (id: number, limit = 300) => call<Entry[]>("reclaimable", { id, limit }),
  kinds: () => call<[string, string][]>("kinds"),
  homeDir: () => call<string | null>("home_dir"),
  volumes: () => call<Volume[]>("volumes"),
  volumeFor: (path: string) => call<Volume | null>("volume_for", { path }),
  reveal: (id: number) => call<void>("reveal", { id }),
  trash: (ids: number[]) => call<RemoveResult>("trash_items", { ids }),
  remove: (ids: number[]) => call<RemoveResult>("delete_items", { ids }),
  pickFolder: async (): Promise<string | null> => {
    if (!isTauri) return "/Users/demo/code";
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ directory: true, multiple: false });
    return typeof r === "string" ? r : null;
  },
};

/** "41.2 gb" — decimal units, lowercase, one decimal. */
export function bytes(n: number): string {
  const u = ["b", "kb", "mb", "gb", "tb"];
  let i = 0;
  let v = n;
  while (v >= 1000 && i < u.length - 1) {
    v /= 1000;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(1)} ${u[i]}`;
}

export const count = (n: number) => n.toLocaleString("en-US");

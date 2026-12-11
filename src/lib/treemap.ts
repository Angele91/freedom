export type Rect = { x: number; y: number; w: number; h: number };

/** Squarified treemap (Bruls et al.). Items must be sorted by size, desc. */
export function squarify<T extends { size: number }>(items: T[], r: Rect): (Rect & { item: T })[] {
  const out: (Rect & { item: T })[] = [];
  let rest = items.filter((i) => i.size > 0);
  let { x, y, w, h } = r;
  let total = rest.reduce((a, i) => a + i.size, 0);
  while (rest.length && w > 0 && h > 0 && total > 0) {
    const horiz = w >= h;
    const side = horiz ? h : w;
    const scale = (w * h) / total;
    let row: T[] = [];
    let best = Infinity;
    let rowSum = 0;
    for (const it of rest) {
      const s = rowSum + it.size * scale;
      const cand = [...row, it];
      const thick = s / side;
      const worst = Math.max(...cand.map((c) => {
        const len = (c.size * scale) / thick;
        return Math.max(len / thick, thick / len);
      }));
      if (worst > best) break;
      best = worst;
      row = cand;
      rowSum = s;
    }
    const thick = rowSum / side;
    let off = 0;
    for (const it of row) {
      const len = (it.size * scale) / thick;
      out.push(horiz ? { item: it, x, y: y + off, w: thick, h: len } : { item: it, x: x + off, y, w: len, h: thick });
      off += len;
    }
    if (horiz) { x += thick; w -= thick; } else { y += thick; h -= thick; }
    total -= row.reduce((a, i) => a + i.size, 0);
    rest = rest.slice(row.length);
  }
  return out;
}

//! Squarified treemap layout (Bruls, Huizing, van Wijk).

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Lay out `sizes` (sorted largest first) inside `r`. Returns one rect per
/// input, in input order; zero sizes get an empty rect.
pub fn squarify(sizes: &[u64], r: Rect) -> Vec<Rect> {
    let mut out = vec![Rect::default(); sizes.len()];
    let (mut x, mut y, mut w, mut h) = (r.x as f64, r.y as f64, r.w as f64, r.h as f64);
    let mut i = 0;
    let mut total: f64 = sizes.iter().map(|&s| s as f64).sum();
    while i < sizes.len() && w > 0.0 && h > 0.0 && total > 0.0 {
        if sizes[i] == 0 {
            i += 1;
            continue;
        }
        let horiz = w >= h;
        let side = if horiz { h } else { w };
        let scale = (w * h) / total;
        let mut end = i;
        let mut best = f64::INFINITY;
        let mut row_sum = 0.0;
        while end < sizes.len() && sizes[end] > 0 {
            let s = row_sum + sizes[end] as f64 * scale;
            let thick = s / side;
            let worst = sizes[i..=end]
                .iter()
                .map(|&v| {
                    let len = v as f64 * scale / thick;
                    (len / thick).max(thick / len)
                })
                .fold(0.0, f64::max);
            if worst > best {
                break;
            }
            best = worst;
            row_sum = s;
            end += 1;
        }
        let thick = row_sum / side;
        let mut off = 0.0;
        for k in i..end {
            let len = sizes[k] as f64 * scale / thick;
            out[k] = if horiz {
                Rect { x: x as f32, y: (y + off) as f32, w: thick as f32, h: len as f32 }
            } else {
                Rect { x: (x + off) as f32, y: y as f32, w: len as f32, h: thick as f32 }
            };
            off += len;
        }
        if horiz {
            x += thick;
            w -= thick;
        } else {
            y += thick;
            h -= thick;
        }
        total -= sizes[i..end].iter().map(|&s| s as f64).sum::<f64>();
        i = end;
    }
    out
}

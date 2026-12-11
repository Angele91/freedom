//! Usage: cargo run --release --example bench -- <path>
use freedom_lib::scan::{scan, Progress};
use std::time::Instant;

fn main() {
    let path = std::env::args().nth(1).expect("path");
    let p = Progress::default();
    let t = Instant::now();
    let tree = scan(std::path::Path::new(&path), &p);
    let el = t.elapsed();
    let root = &tree.nodes[0];
    println!(
        "{} files, {} dirs, {:.1} GB, {} errors in {:.2?} ({} nodes)",
        root.items,
        p.dirs.load(std::sync::atomic::Ordering::Relaxed),
        root.size as f64 / 1e9,
        p.errors.load(std::sync::atomic::Ordering::Relaxed),
        el,
        tree.nodes.len()
    );
    let mut kinds = vec![0u64; freedom_lib::artifacts::KINDS.len()];
    for n in &tree.nodes {
        if n.kind != 0 { kinds[n.kind as usize] += n.size; }
    }
    for (i, k) in freedom_lib::artifacts::KINDS.iter().enumerate().skip(1) {
        println!("  {:<22} {:>8.2} GB", k.label, kinds[i] as f64 / 1e9);
    }
}

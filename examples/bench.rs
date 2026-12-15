//! Usage: cargo run --release --example bench -- <path>
//! Full scan, then save the index, load it, and refresh it incrementally.
use freedom::{index, scan};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

fn main() {
    let path = std::env::args().nth(1).expect("path");
    let root = std::path::Path::new(&path);

    let p = scan::Progress::default();
    let t = Instant::now();
    let tree = scan::scan(root, &p);
    println!(
        "full scan:  {} files, {} dirs, {:.1} GB, {} unreadable, {} nodes in {:.2?}",
        tree.nodes[0].items,
        p.dirs.load(Relaxed),
        tree.nodes[0].size as f64 / 1e9,
        p.errors.load(Relaxed),
        tree.nodes.len(),
        t.elapsed()
    );
    let mut kinds = vec![0u64; freedom::artifacts::KINDS.len()];
    for n in &tree.nodes {
        if n.kind != 0 {
            kinds[n.kind as usize] += n.size;
        }
    }
    for (i, k) in freedom::artifacts::KINDS.iter().enumerate().skip(1) {
        println!("  {:<22} {:>8.2} GB", k.label, kinds[i] as f64 / 1e9);
    }

    let t = Instant::now();
    index::save(&tree).expect("save index");
    println!("save index: {:.2?}", t.elapsed());

    let t = Instant::now();
    let (loaded, _) = index::load(root).expect("load index");
    println!("load index: {} nodes in {:.2?}", loaded.nodes.len(), t.elapsed());

    let p2 = scan::Progress::default();
    let t = Instant::now();
    let fresh = scan::refresh(&loaded, &scan::Changes { check_mtimes: true, ..Default::default() }, &p2);
    println!(
        "refresh:    {:.1} GB, {} files in {:.2?} ({} files re-read)",
        fresh.nodes[0].size as f64 / 1e9,
        fresh.nodes[0].items,
        t.elapsed(),
        p2.files.load(Relaxed)
    );
}

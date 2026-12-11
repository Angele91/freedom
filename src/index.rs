//! Saved index: a scanned [`Tree`] written to the user's cache folder, so the
//! next launch shows results at once and only re-reads what changed.
//!
//! Format (little endian): magic `FRDM`, version, root path, saved-at time,
//! total size and file count (so the start screen can list indexes by reading
//! the header only), node count, then the nodes.

use crate::scan::{Node, Tree};
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 4] = b"FRDM";
const VERSION: u32 = 1;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Saved {
    pub root: PathBuf,
    pub saved_at: SystemTime,
    pub size: u64,
    pub items: u64,
}

/// Where indexes live: the platform cache folder plus `freedom/`.
pub fn cache_dir() -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    }?;
    Some(base.join("freedom"))
}

fn file_for(root: &Path) -> Option<PathBuf> {
    let mut h = DefaultHasher::new();
    root.hash(&mut h);
    Some(cache_dir()?.join(format!("{:016x}.idx", h.finish())))
}

pub fn save(tree: &Tree) -> io::Result<()> {
    let path = file_for(&tree.root_path).ok_or_else(|| io::Error::other("no cache folder"))?;
    fs::create_dir_all(path.parent().unwrap())?;
    // Write to a temp file and rename, so a crash never leaves half an index.
    let tmp = path.with_extension("tmp");
    {
        let mut w = BufWriter::new(File::create(&tmp)?);
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        put_str(&mut w, &tree.root_path.to_string_lossy())?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        w.write_all(&now.to_le_bytes())?;
        w.write_all(&tree.nodes[0].size.to_le_bytes())?;
        w.write_all(&tree.nodes[0].items.to_le_bytes())?;
        w.write_all(&(tree.nodes.len() as u32).to_le_bytes())?;
        for n in &tree.nodes {
            put_str(&mut w, &n.name)?;
            for v in [n.size, n.items, n.rec] {
                w.write_all(&v.to_le_bytes())?;
            }
            for v in [n.parent, n.first, n.count] {
                w.write_all(&v.to_le_bytes())?;
            }
            w.write_all(&n.mtime.to_le_bytes())?;
            let flags = u8::from(n.is_dir) | u8::from(n.group) << 1 | u8::from(n.gone) << 2;
            w.write_all(&[n.kind, flags])?;
        }
        w.flush()?;
    }
    fs::rename(tmp, path)
}

fn read_header(r: &mut impl Read) -> io::Result<Saved> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC || get_u32(r)? != VERSION {
        return Err(io::Error::other("not a freedom index of this version"));
    }
    let root = PathBuf::from(get_str(r)?);
    let saved_at = UNIX_EPOCH + Duration::from_secs(get_u64(r)?);
    let size = get_u64(r)?;
    let items = get_u64(r)?;
    Ok(Saved { root, saved_at, size, items })
}

/// The saved index for `root`, if any.
pub fn load(root: &Path) -> Option<(Tree, Saved)> {
    let mut r = BufReader::new(File::open(file_for(root)?).ok()?);
    let saved = read_header(&mut r).ok()?;
    if saved.root != root {
        return None;
    }
    let count = get_u32(&mut r).ok()? as usize;
    let mut nodes = Vec::with_capacity(count);
    for _ in 0..count {
        let name: Box<str> = get_str(&mut r).ok()?.into();
        let (size, items, rec) = (get_u64(&mut r).ok()?, get_u64(&mut r).ok()?, get_u64(&mut r).ok()?);
        let (parent, first, cnt) = (get_u32(&mut r).ok()?, get_u32(&mut r).ok()?, get_u32(&mut r).ok()?);
        let mtime = get_u64(&mut r).ok()? as i64;
        let mut kf = [0u8; 2];
        r.read_exact(&mut kf).ok()?;
        nodes.push(Node {
            name,
            size,
            items,
            rec,
            parent,
            first,
            count: cnt,
            kind: kf[0],
            is_dir: kf[1] & 1 != 0,
            group: kf[1] & 2 != 0,
            gone: kf[1] & 4 != 0,
            mtime,
        });
    }
    (!nodes.is_empty()).then(|| (Tree { root_path: root.to_path_buf(), nodes }, saved))
}

/// Every saved index, newest first (headers only).
pub fn list() -> Vec<Saved> {
    let Some(dir) = cache_dir() else { return Vec::new() };
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Saved> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "idx"))
        .filter_map(|e| read_header(&mut BufReader::new(File::open(e.path()).ok()?)).ok())
        .collect();
    out.sort_by(|a, b| b.saved_at.cmp(&a.saved_at));
    out
}

fn put_str(w: &mut impl Write, s: &str) -> io::Result<()> {
    w.write_all(&(s.len() as u32).to_le_bytes())?;
    w.write_all(s.as_bytes())
}
fn get_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn get_u64(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}
fn get_str(r: &mut impl Read) -> io::Result<String> {
    let n = get_u32(r)? as usize;
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    String::from_utf8(b).map_err(io::Error::other)
}

/// "2 h ago"
pub fn ago(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).unwrap_or_default().as_secs();
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86400 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86400),
    }
}

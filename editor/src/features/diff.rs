//! Line diffs and folder comparison, and the recovery copies of unsaved files kept in case the IDE stops.

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Same,
    Del,
    Add,
}

pub fn line_diff<'a>(a: &'a [&'a str], b: &'a [&'a str]) -> Vec<(Op, usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let max = n + m;
    let offset = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    'outer: for d in 0..=max as isize {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let idx = (k + offset) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) { v[idx + 1] } else { v[idx - 1] + 1 };
            let mut y = x - k;
            while (x as usize) < n && (y as usize) < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x as usize >= n && y as usize >= m {
                trace.push(v.clone());
                break 'outer;
            }
            k += 2;
        }
    }
    let mut ops = Vec::new();
    let (mut x, mut y) = (n as isize, m as isize);
    for d in (1..trace.len() - 1).rev() {
        let d = d as isize - 1;
        let k = x - y;
        let pv = &trace[(d + 1) as usize];
        let prev_k = if k == -(d + 1) || (k != d + 1 && pv[(k - 1 + offset) as usize] < pv[(k + 1 + offset) as usize]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = pv[(prev_k + offset) as usize];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            ops.push((Op::Same, (x - 1) as usize, (y - 1) as usize));
            x -= 1;
            y -= 1;
        }
        if x == prev_x {
            ops.push((Op::Add, x as usize, (y - 1) as usize));
        } else {
            ops.push((Op::Del, (x - 1) as usize, y as usize));
        }
        x = prev_x;
        y = prev_y;
    }
    while x > 0 && y > 0 {
        ops.push((Op::Same, (x - 1) as usize, (y - 1) as usize));
        x -= 1;
        y -= 1;
    }
    ops.reverse();
    ops
}

pub fn unified(a: &str, b: &str, a_name: &str, b_name: &str, context: usize) -> String {
    let al: Vec<&str> = a.lines().collect();
    let bl: Vec<&str> = b.lines().collect();
    let ops = line_diff(&al, &bl);
    if ops.iter().all(|o| o.0 == Op::Same) {
        return String::new();
    }
    let mut out = format!("--- {a_name}\n+++ {b_name}\n");
    let changed: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| o.0 != Op::Same).map(|(i, _)| i).collect();
    let mut i = 0;
    while i < changed.len() {
        let start = changed[i].saturating_sub(context);
        let mut end = changed[i];
        while i < changed.len() && changed[i] <= end + 2 * context {
            end = changed[i];
            i += 1;
        }
        let end = (end + context + 1).min(ops.len());
        let hunk = &ops[start..end];
        let a_start = hunk.iter().find(|o| o.0 != Op::Add).map_or_else(|| hunk[0].1, |o| o.1);
        let b_start = hunk.iter().find(|o| o.0 != Op::Del).map_or_else(|| hunk[0].2, |o| o.2);
        let a_len = hunk.iter().filter(|o| o.0 != Op::Add).count();
        let b_len = hunk.iter().filter(|o| o.0 != Op::Del).count();
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            if a_len == 0 { a_start } else { a_start + 1 },
            a_len,
            if b_len == 0 { b_start } else { b_start + 1 },
            b_len
        ));
        for o in hunk {
            match o.0 {
                Op::Same => out.push_str(&format!(" {}\n", al[o.1])),
                Op::Del => out.push_str(&format!("-{}\n", al[o.1])),
                Op::Add => out.push_str(&format!("+{}\n", bl[o.2])),
            }
        }
    }
    out
}

#[derive(Debug, Serialize, PartialEq)]
pub struct FolderEntry {
    pub path: String,
    pub status: String,
    pub left_size: Option<u64>,
    pub right_size: Option<u64>,
}

fn listing(root: &Path) -> BTreeMap<String, PathBuf> {
    crate::walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| {
            !matches!(e.file_name().to_str(), Some(".git" | "node_modules" | "target" | ".venv" | "__pycache__"))
        })
        .flatten()
        .filter(|e| e.file_type().is_file())
        .take(100_000)
        .map(|e| (e.path().strip_prefix(root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/"), e.into_path()))
        .collect()
}

pub fn compare_folders(a: &Path, b: &Path) -> Result<Vec<FolderEntry>, String> {
    if !a.is_dir() || !b.is_dir() {
        return Err("both paths must be folders".into());
    }
    let (la, lb) = (listing(a), listing(b));
    let mut out = Vec::new();
    let keys: std::collections::BTreeSet<&String> = la.keys().chain(lb.keys()).collect();
    for k in keys {
        let (pa, pb) = (la.get(k), lb.get(k));
        let size = |p: Option<&PathBuf>| p.and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len());
        let (sa, sb) = (size(pa), size(pb));
        let status = match (pa, pb) {
            (Some(_), None) => "left-only",
            (None, Some(_)) => "right-only",
            (Some(x), Some(y)) => {
                if sa != sb || std::fs::read(x).ok() != std::fs::read(y).ok() {
                    "different"
                } else {
                    "same"
                }
            }
            _ => continue,
        };
        out.push(FolderEntry { path: k.clone(), status: status.into(), left_size: sa, right_size: sb });
    }
    Ok(out)
}

fn recovery_dir() -> PathBuf {
    crate::settings::config_dir().join("recovery")
}

fn recovery_file(path: &str) -> PathBuf {
    let mut h = 0xcbf29ce484222325u64;
    for b in path.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    recovery_dir().join(format!("{h:016x}.json"))
}

#[derive(Serialize, serde::Deserialize)]
pub struct Recovered {
    pub path: String,
    pub text: String,
    pub time: u64,
}

pub fn recovery_save(path: &str, text: &str) -> Result<(), String> {
    std::fs::create_dir_all(recovery_dir()).map_err(|e| e.to_string())?;
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let data =
        serde_json::to_string(&Recovered { path: path.into(), text: text.into(), time }).map_err(|e| e.to_string())?;
    let f = recovery_file(path);
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, f).map_err(|e| e.to_string())
}

pub fn recovery_clear(path: &str) {
    let _ = std::fs::remove_file(recovery_file(path));
}

pub fn recovery_list() -> Vec<Recovered> {
    let mut out: Vec<Recovered> = std::fs::read_dir(recovery_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    out.retain(|r: &Recovered| std::fs::read_to_string(&r.path).map_or(true, |disk| disk != r.text));
    out.sort_by_key(|a| std::cmp::Reverse(a.time));
    out
}

struct Hunk {
    s: usize,
    e: usize,
    lines: Vec<String>,
}

fn hunks(base: &[&str], other: &[&str]) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    let mut cur: Option<Hunk> = None;
    for (op, x, y) in line_diff(base, other) {
        match op {
            Op::Same => {
                if let Some(h) = cur.take() {
                    out.push(h);
                }
            }
            Op::Del => {
                let h = cur.get_or_insert(Hunk { s: x, e: x, lines: Vec::new() });
                h.e = x + 1;
            }
            Op::Add => {
                let h = cur.get_or_insert(Hunk { s: x, e: x, lines: Vec::new() });
                h.lines.push(other[y].to_string());
            }
        }
    }
    out.extend(cur);
    out
}

fn apply_side(base: &[&str], side: &[&Hunk], start: usize, end: usize) -> Vec<String> {
    let mut seg = Vec::new();
    let mut p = start;
    for h in side {
        seg.extend(base[p..h.s].iter().map(|l| l.to_string()));
        seg.extend(h.lines.iter().cloned());
        p = h.e;
    }
    seg.extend(base[p..end].iter().map(|l| l.to_string()));
    seg
}

#[derive(Serialize)]
pub struct Merged {
    pub text: String,
    pub conflicts: usize,
}

pub fn merge3(base: &str, ours: &str, theirs: &str, ours_name: &str, theirs_name: &str) -> Merged {
    let b: Vec<&str> = base.lines().collect();
    let o: Vec<&str> = ours.lines().collect();
    let t: Vec<&str> = theirs.lines().collect();
    let ha = hunks(&b, &o);
    let hb = hunks(&b, &t);
    let (mut i, mut j, mut pos, mut conflicts) = (0, 0, 0, 0);
    let mut out: Vec<String> = Vec::new();
    loop {
        let first = match (ha.get(i), hb.get(j)) {
            (None, None) => break,
            (Some(a), Some(c)) => {
                if a.s <= c.s {
                    a
                } else {
                    c
                }
            }
            (Some(a), None) => a,
            (None, Some(c)) => c,
        };
        let start = first.s;
        let mut end = first.e;
        let (mut sa, mut sb): (Vec<&Hunk>, Vec<&Hunk>) = (Vec::new(), Vec::new());
        loop {
            let mut grew = false;
            while let Some(h) = ha.get(i).filter(|h| h.s <= end && h.s >= start) {
                end = end.max(h.e);
                sa.push(h);
                i += 1;
                grew = true;
            }
            while let Some(h) = hb.get(j).filter(|h| h.s <= end && h.s >= start) {
                end = end.max(h.e);
                sb.push(h);
                j += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        out.extend(b[pos..start].iter().map(|l| l.to_string()));
        let va = apply_side(&b, &sa, start, end);
        let vb = apply_side(&b, &sb, start, end);
        if sb.is_empty() || va == vb {
            out.extend(va);
        } else if sa.is_empty() {
            out.extend(vb);
        } else {
            conflicts += 1;
            out.push(format!("<<<<<<< {ours_name}"));
            out.extend(va);
            out.push("||||||| base".into());
            out.extend(b[start..end].iter().map(|l| l.to_string()));
            out.push("=======".into());
            out.extend(vb);
            out.push(format!(">>>>>>> {theirs_name}"));
        }
        pos = end;
    }
    out.extend(b[pos..].iter().map(|l| l.to_string()));
    let mut text = out.join("\n");
    if ours.ends_with('\n') || (ours.is_empty() && theirs.ends_with('\n')) {
        text.push('\n');
    }
    Merged { text, conflicts }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_unified_patches() {
        let a = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let b = "a\nB\nc\nd\ne\nf\ng\nh\ni\n";
        let p = unified(a, b, "a/x", "b/x", 1);
        assert_eq!(p, "--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n@@ -8,1 +8,2 @@\n h\n+i\n");
        assert_eq!(unified(a, a, "x", "y", 3), "");
        assert!(unified("", "new\n", "x", "y", 3).contains("@@ -0,0 +1,1 @@\n+new"));
    }

    #[test]
    fn three_way_merge() {
        let base = "a\nb\nc\nd\ne\n";
        let m = merge3(base, "a\nB\nc\nd\ne\n", "a\nb\nc\nd\nE\n", "ours", "theirs");
        assert_eq!(m.text, "a\nB\nc\nd\nE\n");
        assert_eq!(m.conflicts, 0);
        let m = merge3(base, "a\nX\nc\nd\ne\n", "a\nY\nc\nd\ne\n", "ours", "theirs");
        assert_eq!(m.conflicts, 1);
        assert!(m.text.contains("<<<<<<< ours\nX\n||||||| base\nb\n=======\nY\n>>>>>>> theirs"));
        let m = merge3(base, "a\nb\nc\nd\ne\nf\n", "z\na\nb\nc\nd\ne\n", "o", "t");
        assert_eq!((m.text.as_str(), m.conflicts), ("z\na\nb\nc\nd\ne\nf\n", 0));
    }
}

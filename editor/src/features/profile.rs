//! Profiles from perf, Chrome CPU profiles, Java Flight Recorder and Python's pstats, turned into one call tree.

use super::toolsets::quote;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Frame {
    pub name: String,
    pub value: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Frame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stat {
    pub name: String,
    pub self_value: u64,
    pub total_value: u64,
    pub calls: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub kind: String,
    pub unit: String,
    pub total: u64,
    pub root: Frame,
    pub stats: Vec<Stat>,
    pub text: String,
    pub created: u64,
    pub label: String,
}

pub fn from_folded(lines: impl Iterator<Item = (Vec<String>, u64)>, kind: &str, unit: &str) -> Profile {
    let mut root = Frame { name: "all".into(), value: 0, children: Vec::new() };
    let mut selfs: HashMap<String, u64> = HashMap::new();
    let mut totals: HashMap<String, u64> = HashMap::new();
    for (stack, n) in lines {
        if n == 0 || stack.is_empty() {
            continue;
        }
        root.value += n;
        let mut node = &mut root;
        let mut seen = std::collections::HashSet::new();
        for f in &stack {
            let i = match node.children.iter().position(|c| &c.name == f) {
                Some(i) => i,
                None => {
                    node.children.push(Frame { name: f.clone(), value: 0, children: Vec::new() });
                    node.children.len() - 1
                }
            };
            node = &mut node.children[i];
            node.value += n;
            if seen.insert(f.clone()) {
                *totals.entry(f.clone()).or_default() += n;
            }
        }
        *selfs.entry(stack.last().cloned().unwrap_or_default()).or_default() += n;
    }
    sort_tree(&mut root);
    let mut stats: Vec<Stat> = totals
        .into_iter()
        .map(|(name, total_value)| Stat {
            self_value: selfs.get(&name).copied().unwrap_or(0),
            name,
            total_value,
            calls: 0,
        })
        .collect();
    stats.sort_by(|a, b| b.self_value.cmp(&a.self_value).then(b.total_value.cmp(&a.total_value)));
    Profile {
        kind: kind.into(),
        unit: unit.into(),
        total: root.value,
        root,
        stats,
        text: String::new(),
        created: now(),
        label: String::new(),
    }
}

fn sort_tree(f: &mut Frame) {
    f.children.sort_by_key(|a| std::cmp::Reverse(a.value));
    for c in &mut f.children {
        sort_tree(c);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn parse_folded(text: &str) -> Vec<(Vec<String>, u64)> {
    text.lines()
        .filter_map(|l| {
            let (stack, n) = l.trim().rsplit_once(' ')?;
            let n: u64 = n.parse().ok()?;
            Some((stack.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(), n))
        })
        .collect()
}

pub fn collapse_perf(text: &str) -> Vec<(Vec<String>, u64)> {
    let mut out: HashMap<Vec<String>, u64> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();
    let mut in_sample = false;
    for l in text.lines().chain(std::iter::once("")) {
        if l.trim().is_empty() {
            if in_sample && !stack.is_empty() {
                stack.reverse();
                *out.entry(std::mem::take(&mut stack)).or_default() += 1;
            }
            stack.clear();
            in_sample = false;
            continue;
        }
        if !l.starts_with(char::is_whitespace) {
            in_sample = true;
            continue;
        }
        let parts: Vec<&str> = l.split_whitespace().collect();
        if parts.len() >= 2 {
            let sym = parts[1..parts.len() - usize::from(parts.len() > 2 && parts[parts.len() - 1].starts_with('('))]
                .join(" ");
            let sym = sym.split('+').next().unwrap_or(&sym).to_string();
            if sym != "[unknown]" {
                stack.push(sym);
            }
        }
    }
    out.into_iter().collect()
}

pub fn parse_cpuprofile(text: &str) -> Result<Vec<(Vec<String>, u64)>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let nodes = v["nodes"].as_array().ok_or("not a .cpuprofile")?;
    let mut by_id: HashMap<i64, (String, Option<i64>)> = HashMap::new();
    for n in nodes {
        let id = n["id"].as_i64().unwrap_or(0);
        let cf = &n["callFrame"];
        let fname = cf["functionName"].as_str().filter(|s| !s.is_empty()).unwrap_or("(anonymous)");
        let url = cf["url"].as_str().unwrap_or("");
        let file = url.rsplit('/').next().unwrap_or("");
        let name = if file.is_empty() {
            fname.to_string()
        } else {
            format!("{fname} ({file}:{})", cf["lineNumber"].as_i64().unwrap_or(0) + 1)
        };
        by_id.entry(id).or_insert((String::new(), None)).0 = name;
        for c in n["children"].as_array().into_iter().flatten() {
            if let Some(cid) = c.as_i64() {
                by_id.entry(cid).or_insert((String::new(), None)).1 = Some(id);
            }
        }
    }
    let mut counts: HashMap<i64, u64> = HashMap::new();
    for s in v["samples"].as_array().into_iter().flatten() {
        *counts.entry(s.as_i64().unwrap_or(0)).or_default() += 1;
    }
    let mut out = Vec::new();
    for (id, n) in counts {
        let mut stack = Vec::new();
        let mut cur = Some(id);
        while let Some(c) = cur {
            let Some((name, parent)) = by_id.get(&c) else { break };
            if !matches!(name.as_str(), "(root)" | "") {
                stack.push(name.clone());
            }
            cur = *parent;
        }
        stack.reverse();
        if !stack.iter().all(|s| s == "(idle)" || s == "(program)") {
            out.push((stack, n));
        }
    }
    Ok(out)
}

pub fn parse_jfr(text: &str) -> Vec<(Vec<String>, u64)> {
    let mut out: HashMap<Vec<String>, u64> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();
    let mut in_trace = false;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with("stackTrace = [") {
            in_trace = true;
            stack.clear();
            continue;
        }
        if in_trace {
            if t.starts_with(']') {
                in_trace = false;
                stack.reverse();
                if !stack.is_empty() {
                    *out.entry(std::mem::take(&mut stack)).or_default() += 1;
                }
                continue;
            }
            if t == "..." {
                continue;
            }
            let frame = t.split("  line:").next().unwrap_or(t).trim().to_string();
            if !frame.is_empty() {
                stack.push(frame);
            }
        }
    }
    out.into_iter().collect()
}

pub const PY_STATS: &str = r#"import json, pstats, sys
s = pstats.Stats(sys.argv[1])
out = []
for (f, l, n), (cc, nc, tt, ct, callers) in s.stats.items():
    name = f"{n} ({f.rsplit('/', 1)[-1]}:{l})" if f != '~' else n
    out.append({"name": name, "calls": nc, "self": tt, "total": ct, "callers": [f"{c[2]} ({c[0].rsplit('/', 1)[-1]}:{c[1]})" if c[0] != '~' else c[2] for c in callers]})
print(json.dumps(out))
"#;

pub fn from_pstats(json_text: &str) -> Result<Profile, String> {
    let rows: Vec<Value> = serde_json::from_str(json_text).map_err(|e| e.to_string())?;
    let us = |v: &Value| (v.as_f64().unwrap_or(0.0) * 1_000_000.0) as u64;
    let mut stats: Vec<Stat> = rows
        .iter()
        .map(|r| Stat {
            name: r["name"].as_str().unwrap_or("").into(),
            self_value: us(&r["self"]),
            total_value: us(&r["total"]),
            calls: r["calls"].as_u64().unwrap_or(0),
        })
        .collect();
    stats.sort_by_key(|a| std::cmp::Reverse(a.self_value));
    let callers: HashMap<String, Vec<String>> = rows
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap_or("").to_string(),
                r["callers"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(String::from)).collect(),
            )
        })
        .collect();
    let total_of: HashMap<&str, u64> = stats.iter().map(|s| (s.name.as_str(), s.total_value)).collect();
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for (callee, cs) in &callers {
        for c in cs {
            children.entry(c.clone()).or_default().push(callee.clone());
        }
    }
    let roots: Vec<&Stat> = stats.iter().filter(|s| callers.get(&s.name).is_none_or(|c| c.is_empty())).collect();
    fn build(
        name: &str,
        children: &HashMap<String, Vec<String>>,
        total_of: &HashMap<&str, u64>,
        depth: usize,
        seen: &mut Vec<String>,
    ) -> Frame {
        let mut f = Frame { name: name.into(), value: total_of.get(name).copied().unwrap_or(0), children: Vec::new() };
        if depth < 40 && !seen.iter().any(|s| s == name) {
            seen.push(name.into());
            for c in children.get(name).into_iter().flatten().take(50) {
                f.children.push(build(c, children, total_of, depth + 1, seen));
            }
            seen.pop();
        }
        f
    }
    let mut root = Frame { name: "all".into(), value: 0, children: Vec::new() };
    for r in roots {
        let f = build(&r.name, &children, &total_of, 0, &mut Vec::new());
        root.value += f.value;
        root.children.push(f);
    }
    sort_tree(&mut root);
    Ok(Profile {
        kind: "cpu".into(),
        unit: "µs".into(),
        total: root.value,
        root,
        stats,
        text: String::new(),
        created: now(),
        label: String::new(),
    })
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Request {
    pub tool: String,
    pub program: String,
    pub args: Vec<String>,
    pub duration: u32,
    pub pid: Option<u32>,
}

pub struct Plan {
    pub command: String,
    pub output: PathBuf,
    pub tool: String,
}

fn tmp(ext: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "cascade-ide-profile-{}-{}.{ext}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ))
}

pub fn tools() -> Vec<(&'static str, &'static str, bool)> {
    let has = |b: &str| crate::which::which(b).is_ok();
    vec![
        ("cprofile", "Python CPU (cProfile)", has("python3") || has("python")),
        ("pyspy", "Python CPU flame graph (py-spy)", has("py-spy")),
        ("tracemalloc", "Python memory allocations (tracemalloc)", has("python3") || has("python")),
        ("perf", "Native CPU flame graph (perf)", has("perf")),
        ("node", "Node.js CPU (--cpu-prof)", has("node")),
        ("jfr", "Java Flight Recorder", has("java") && has("jfr")),
        ("massif", "Native heap (Valgrind massif)", has("valgrind")),
        ("memcheck", "Native memory errors and leaks (Valgrind memcheck)", has("valgrind")),
        ("gotest", "Go CPU (go test -cpuprofile)", has("go")),
    ]
}

pub fn plan(req: &Request, root: &Path) -> Result<Plan, String> {
    let prog = if req.program.is_empty() {
        return Err("choose a program or script to profile".into());
    } else {
        quote(&req.program)
    };
    let args: String = req.args.iter().map(|a| format!(" {}", quote(a))).collect();
    let py = if crate::which::which("python3").is_ok() { "python3" } else { "python" };
    let (command, output) = match req.tool.as_str() {
        "cprofile" => {
            let out = tmp("prof");
            let script = tmp("py");
            std::fs::write(&script, PY_STATS).map_err(|e| e.to_string())?;
            let o = quote(&out.to_string_lossy());
            (
                format!(
                    "{py} -m cProfile -o {o} {prog}{args}; {py} {} {o} > {o}.json",
                    quote(&script.to_string_lossy())
                ),
                PathBuf::from(format!("{}.json", out.to_string_lossy())),
            )
        }
        "pyspy" => {
            let out = tmp("folded");
            let target = match req.pid {
                Some(p) => format!("--pid {p} --duration {}", req.duration.max(5)),
                None => format!("-- {py} {prog}{args}"),
            };
            (format!("py-spy record --format raw -o {} {target}", quote(&out.to_string_lossy())), out)
        }
        "tracemalloc" => {
            let out = tmp("txt");
            let wrapper = tmp("py");
            std::fs::write(&wrapper, format!("import runpy, sys, tracemalloc\ntracemalloc.start(25)\nsys.argv = sys.argv[1:]\ntry:\n    runpy.run_path(sys.argv[0], run_name='__main__')\nfinally:\n    snap = tracemalloc.take_snapshot()\n    with open({:?}, 'w') as f:\n        for s in snap.statistics('traceback')[:400]:\n            frames = ';'.join(f\"{{fr.filename.rsplit('/', 1)[-1]}}:{{fr.lineno}}\" for fr in reversed(s.traceback))\n            f.write(f\"{{frames}} {{s.size}}\\n\")\n", out.to_string_lossy())).map_err(|e| e.to_string())?;
            (format!("{py} {} {prog}{args}", quote(&wrapper.to_string_lossy())), out)
        }
        "perf" => {
            let data = tmp("data");
            let out = PathBuf::from(format!("{}.txt", data.to_string_lossy()));
            let d = quote(&data.to_string_lossy());
            let target = match req.pid {
                Some(p) => format!("-p {p} -- sleep {}", req.duration.max(5)),
                None => format!("-- {prog}{args}"),
            };
            (
                format!(
                    "perf record -F 999 -g -o {d} {target}; perf script -i {d} > {}",
                    quote(&out.to_string_lossy())
                ),
                out,
            )
        }
        "node" => {
            let dir = tmp("d");
            (
                format!(
                    "mkdir -p {0} && node --cpu-prof --cpu-prof-dir={0} {prog}{args}",
                    quote(&dir.to_string_lossy())
                ),
                dir,
            )
        }
        "jfr" => {
            let f = tmp("jfr");
            let out = PathBuf::from(format!("{}.txt", f.to_string_lossy()));
            let fq = quote(&f.to_string_lossy());
            let run = if req.program.ends_with(".jar") { format!("-jar {prog}") } else { prog.clone() };
            (
                format!(
                    "java -XX:StartFlightRecording=filename={fq},settings=profile {run}{args}; jfr print --events jdk.ExecutionSample {fq} > {}",
                    quote(&out.to_string_lossy())
                ),
                out,
            )
        }
        "massif" => {
            let f = tmp("massif");
            let out = PathBuf::from(format!("{}.txt", f.to_string_lossy()));
            (
                format!(
                    "valgrind --tool=massif --massif-out-file={0} {prog}{args}; ms_print {0} > {1}",
                    quote(&f.to_string_lossy()),
                    quote(&out.to_string_lossy())
                ),
                out,
            )
        }
        "memcheck" => {
            let out = tmp("txt");
            (
                format!(
                    "valgrind --tool=memcheck --leak-check=full --show-leak-kinds=all --log-file={} {prog}{args}",
                    quote(&out.to_string_lossy())
                ),
                out,
            )
        }
        "gotest" => {
            let out = tmp("pprof");
            let txt = PathBuf::from(format!("{}.txt", out.to_string_lossy()));
            (
                format!(
                    "go test -run . -cpuprofile {0} {prog} && go tool pprof -traces {0} > {1}",
                    quote(&out.to_string_lossy()),
                    quote(&txt.to_string_lossy())
                ),
                txt,
            )
        }
        t => return Err(format!("unknown profiler `{t}`")),
    };
    let _ = root;
    Ok(Plan { command, output, tool: req.tool.clone() })
}

pub fn parse_pprof_traces(text: &str) -> Vec<(Vec<String>, u64)> {
    let mut out = Vec::new();
    for block in text.split("-----------+-------------------------------------------------------") {
        let mut lines = block.lines().map(str::trim).filter(|l| !l.is_empty());
        let Some(first) = lines.next() else { continue };
        let mut parts = first.split_whitespace();
        let Some(v) = parts.next() else { continue };
        let val = v.trim_end_matches("ms").trim_end_matches('s').parse::<f64>().ok();
        let Some(val) = val else { continue };
        let mut stack: Vec<String> =
            parts.collect::<Vec<_>>().join(" ").split_whitespace().take(1).map(String::from).collect();
        stack.extend(lines.map(|l| l.to_string()));
        stack.reverse();
        out.push((stack, (val * 1000.0) as u64));
    }
    out
}

pub fn result(plan: &Plan) -> Result<Profile, String> {
    let mut p = match plan.tool.as_str() {
        "cprofile" => {
            from_pstats(&std::fs::read_to_string(&plan.output).map_err(|e| format!("no profile was written: {e}"))?)?
        }
        "pyspy" => from_folded(
            parse_folded(&std::fs::read_to_string(&plan.output).map_err(|e| e.to_string())?).into_iter(),
            "cpu",
            "samples",
        ),
        "tracemalloc" => from_folded(
            parse_folded(&std::fs::read_to_string(&plan.output).map_err(|e| e.to_string())?).into_iter(),
            "memory",
            "bytes",
        ),
        "perf" => from_folded(
            collapse_perf(&std::fs::read_to_string(&plan.output).map_err(|e| e.to_string())?).into_iter(),
            "cpu",
            "samples",
        ),
        "node" => {
            let f = std::fs::read_dir(&plan.output)
                .map_err(|e| e.to_string())?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|x| x == "cpuprofile"))
                .ok_or("no .cpuprofile was written")?;
            from_folded(
                parse_cpuprofile(&std::fs::read_to_string(f).map_err(|e| e.to_string())?)?.into_iter(),
                "cpu",
                "samples",
            )
        }
        "jfr" => from_folded(
            parse_jfr(&std::fs::read_to_string(&plan.output).map_err(|e| e.to_string())?).into_iter(),
            "cpu",
            "samples",
        ),
        "gotest" => from_folded(
            parse_pprof_traces(&std::fs::read_to_string(&plan.output).map_err(|e| e.to_string())?).into_iter(),
            "cpu",
            "µs",
        ),
        "massif" | "memcheck" => {
            let text = std::fs::read_to_string(&plan.output).map_err(|e| e.to_string())?;
            let mut p =
                from_folded(std::iter::empty(), if plan.tool == "massif" { "heap" } else { "memcheck" }, "bytes");
            p.text = text;
            p
        }
        _ => return Err("unknown profiler".into()),
    };
    p.label = plan.tool.clone();
    Ok(p)
}

pub fn snapshots_dir(root: &Path) -> PathBuf {
    root.join(".cascade-ide").join("profiles")
}

pub fn save_snapshot(root: &Path, p: &Profile) -> Result<PathBuf, String> {
    let dir = snapshots_dir(root);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let f = dir.join(format!("{}-{}.json", p.created, p.label));
    std::fs::write(&f, serde_json::to_string(p).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(f)
}

#[derive(Serialize)]
pub struct Delta {
    pub name: String,
    pub before: u64,
    pub after: u64,
    pub change: i64,
}

pub fn compare(a: &Profile, b: &Profile) -> Vec<Delta> {
    let ma: HashMap<&str, u64> = a.stats.iter().map(|s| (s.name.as_str(), s.self_value)).collect();
    let mb: HashMap<&str, u64> = b.stats.iter().map(|s| (s.name.as_str(), s.self_value)).collect();
    let mut names: Vec<&str> = ma.keys().chain(mb.keys()).copied().collect();
    names.sort();
    names.dedup();
    let mut out: Vec<Delta> = names
        .into_iter()
        .map(|n| {
            let (x, y) = (ma.get(n).copied().unwrap_or(0), mb.get(n).copied().unwrap_or(0));
            Delta { name: n.into(), before: x, after: y, change: y as i64 - x as i64 }
        })
        .filter(|d| d.change != 0)
        .collect();
    out.sort_by_key(|d| -d.change.abs());
    out.truncate(500);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_trees_from_all_formats() {
        let p =
            from_folded(parse_folded("main;work;hash 30\nmain;work 10\nmain;idle 5\n").into_iter(), "cpu", "samples");
        assert_eq!(p.total, 45);
        assert_eq!(p.root.children[0].name, "main");
        assert_eq!(p.root.children[0].children[0].value, 40);
        assert_eq!(p.stats[0].name, "hash");
        assert_eq!(p.stats.iter().find(|s| s.name == "main").unwrap().total_value, 45);
        let perf = "prog 123 1.0: cycles:\n\t  401000 hash+0x10 (/bin/prog)\n\t  402000 work+0x5 (/bin/prog)\n\t  403000 main (/bin/prog)\n\nprog 123 1.1: cycles:\n\t  402000 work+0x5 (/bin/prog)\n\t  403000 main (/bin/prog)\n";
        let c = from_folded(collapse_perf(perf).into_iter(), "cpu", "samples");
        assert_eq!(c.total, 2);
        assert_eq!(c.root.children[0].name, "main");
        let cpu = r#"{"nodes":[{"id":1,"callFrame":{"functionName":"(root)","url":"","lineNumber":-1},"children":[2]},{"id":2,"callFrame":{"functionName":"main","url":"file:///a/app.js","lineNumber":0},"children":[3]},{"id":3,"callFrame":{"functionName":"loop","url":"file:///a/app.js","lineNumber":4}}],"samples":[3,3,2]}"#;
        let n = from_folded(parse_cpuprofile(cpu).unwrap().into_iter(), "cpu", "samples");
        assert_eq!(n.root.children[0].name, "main (app.js:1)");
        assert_eq!(n.root.children[0].children[0].value, 2);
        let jfr = "jdk.ExecutionSample {\n  stackTrace = [\n    a.B.hot()  line: 10\n    a.B.main(String[])  line: 3\n  ]\n}\n";
        assert_eq!(parse_jfr(jfr), vec![(vec!["a.B.main(String[])".to_string(), "a.B.hot()".to_string()], 1)]);
        let ps = r#"[{"name":"main (a.py:1)","calls":1,"self":0.001,"total":0.5,"callers":[]},{"name":"work (a.py:5)","calls":3,"self":0.499,"total":0.499,"callers":["main (a.py:1)"]}]"#;
        let q = from_pstats(ps).unwrap();
        assert_eq!(q.stats[0].name, "work (a.py:5)");
        assert_eq!(q.root.children[0].children[0].name, "work (a.py:5)");
        assert_eq!(compare(&p, &c).len(), 3);
    }
}

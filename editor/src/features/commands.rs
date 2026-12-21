//! The editor features' commands for the interface: search and replace, to-dos, local history, refactorings, test
//! runs, profiling, version control and the rest, each run off the interface thread.

use super::http;
use super::local_history::{Revision, Store};
use super::refactor::{self, Refactoring};
use super::search::{self, Query, Replaced, SearchResult};
use super::testrun;
use super::todo::{self, Item};
use super::toolsets::{self, Event, Suggestion, Tool, Toolset};
use super::vcs;
use crate::ipc::{AppState, byte_to_utf16, project_root, utf16_to_byte};
use crate::lang::{self, Language};
use lwlaf::{App as AppHandle, State};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

type R<T> = Result<T, String>;

fn root(state: &AppState) -> R<PathBuf> {
    project_root(state).ok_or_else(|| "open a folder first".to_string())
}

fn buffers(b: HashMap<String, String>) -> HashMap<PathBuf, String> {
    b.into_iter().map(|(k, v)| (PathBuf::from(k), v)).collect()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> R<T> + Send + 'static) -> R<T> {
    lwlaf::host::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn language(path: &str, language: Option<String>) -> R<&'static Language> {
    language
        .as_deref()
        .and_then(lang::by_id)
        .or_else(|| lang::for_path(Path::new(path)))
        .ok_or_else(|| "this file type does not support refactoring".to_string())
}

#[derive(Serialize)]
pub struct EditOut {
    start: usize,
    end: usize,
    text: String,
}

#[derive(Serialize)]
pub struct RefactorOut {
    edits: Vec<EditOut>,
    cursor: Option<usize>,
    warnings: Vec<String>,
    text: String,
}

fn out(text: &str, r: Refactoring) -> RefactorOut {
    let new_text = refactor::apply(text, &r.edits);
    RefactorOut {
        cursor: r.cursor.map(|c| byte_to_utf16(&new_text, c)),
        edits: r
            .edits
            .into_iter()
            .map(|e| EditOut { start: byte_to_utf16(text, e.start), end: byte_to_utf16(text, e.end), text: e.text })
            .collect(),
        warnings: r.warnings,
        text: new_text,
    }
}

pub async fn search_text(
    state: State<'_, AppState>,
    query: Query,
    buffers: HashMap<String, String>,
) -> R<SearchResult> {
    let root = root(&state)?;
    blocking(move || search::search(&root, &query, &self::buffers(buffers))).await
}

pub async fn replace_text(
    state: State<'_, AppState>,
    query: Query,
    replacement: String,
    only: Option<Vec<String>>,
    buffers: HashMap<String, String>,
) -> R<Vec<Replaced>> {
    let root = root(&state)?;
    blocking(move || {
        let only: Option<Vec<PathBuf>> = only.map(|v| v.into_iter().map(PathBuf::from).collect());
        search::replace(&root, &query, &replacement, only.as_deref(), &self::buffers(buffers))
    })
    .await
}

pub async fn todos(state: State<'_, AppState>, words: Vec<String>) -> R<Vec<Item>> {
    let root = root(&state)?;
    blocking(move || Ok(todo::scan(&root, &words))).await
}

pub fn local_history_list(state: State<AppState>, path: Option<String>) -> R<Vec<Revision>> {
    let root = root(&state)?;
    Ok(Store::new(&root).list(path.as_deref().map(Path::new)))
}

pub fn local_history_content(state: State<AppState>, hash: String) -> R<String> {
    let root = root(&state)?;
    Store::new(&root).content(&hash).ok_or_else(|| "this revision is no longer stored".to_string())
}

pub fn local_history_label(state: State<AppState>, name: String) -> R<()> {
    let root = root(&state)?;
    let name = name.trim();
    if name.is_empty() {
        return Err("give the label a name".into());
    }
    Store::new(&root).label(&name.chars().take(200).collect::<String>());
    Ok(())
}

pub fn record_save(state: &AppState, path: &Path, old: Option<&str>, new: &str) {
    let Some(root) = project_root(state) else { return };
    if !path.starts_with(&root) || new.len() > 4 * 1024 * 1024 {
        return;
    }
    let store = Store::new(&root);
    if let Some(old) = old
        && !store.has(path)
    {
        store.record(path, old, "initial");
    }
    store.record(path, new, "save");
}

pub fn record_delete(state: &AppState, path: &Path) {
    let Some(root) = project_root(state) else { return };
    let store = Store::new(&root);
    let files: Vec<PathBuf> = if path.is_dir() {
        crate::walkdir::WalkDir::new(path)
            .max_depth(12)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .take(2000)
            .collect()
    } else {
        vec![path.to_path_buf()]
    };
    for f in files {
        if std::fs::metadata(&f).is_ok_and(|m| m.len() <= 4 * 1024 * 1024)
            && let Ok(text) = std::fs::read_to_string(&f)
        {
            store.record_delete(&f, &text);
        }
    }
}

pub fn prune_history(root: PathBuf) {
    std::thread::spawn(move || Store::new(&root).prune(30, 256 * 1024 * 1024));
}

pub fn refactor_extract_variable(
    path: String,
    language: Option<String>,
    text: String,
    start: usize,
    end: usize,
    name: String,
    all: bool,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    let r =
        refactor::extract_variable(l, &text, utf16_to_byte(&text, start), utf16_to_byte(&text, end), name.trim(), all)?;
    Ok(out(&text, r))
}

pub fn refactor_inline_variable(path: String, language: Option<String>, text: String, offset: usize) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    let r = refactor::inline_variable(l, &text, utf16_to_byte(&text, offset))?;
    Ok(out(&text, r))
}

pub fn refactor_extract_method(
    path: String,
    language: Option<String>,
    text: String,
    start: usize,
    end: usize,
    name: String,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    let r = refactor::extract_method(l, &text, utf16_to_byte(&text, start), utf16_to_byte(&text, end), name.trim())?;
    Ok(out(&text, r))
}

#[derive(Serialize)]
pub struct Usage {
    path: PathBuf,
    line: u32,
    col: u32,
    line_text: String,
}

#[derive(Serialize)]
pub struct SafeDelete {
    name: String,
    usages: Vec<Usage>,
    refactoring: RefactorOut,
}

pub async fn refactor_safe_delete(
    state: State<'_, AppState>,
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    buffers: HashMap<String, String>,
) -> R<SafeDelete> {
    let l = self::language(&path, language)?;
    let root = project_root(&state);
    blocking(move || {
        let (name, start, end) = refactor::safe_delete_plan(l, &text, utf16_to_byte(&text, offset))?;
        let file = PathBuf::from(&path);
        let mut usages: Vec<Usage> = Vec::new();
        let mut local = lang::index::references_in(l, &text, &name, &file);
        local.retain(|r| r.start < start || r.start >= end);
        let mut all = local;
        if let Some(root) = root {
            let mut b = self::buffers(buffers);
            b.insert(file.clone(), text.clone());
            let refs = lang::index::find_references(&root, &name, b)
                .recv_timeout(std::time::Duration::from_secs(60))
                .map_err(|_| "search timed out".to_string())?;
            all.extend(refs.into_iter().filter(|r| r.path != file));
        }
        usages.extend(all.into_iter().map(|r| Usage {
            path: r.path,
            line: r.line,
            col: r.col,
            line_text: r.line_text,
        }));
        let r = Refactoring {
            edits: vec![refactor::Edit { start, end, text: String::new() }],
            cursor: Some(start),
            warnings: if usages.is_empty() {
                Vec::new()
            } else {
                vec![format!("`{name}` is still used in {} place(s)", usages.len())]
            },
        };
        Ok(SafeDelete { name, usages, refactoring: out(&text, r) })
    })
    .await
}

pub fn codegen_fields(path: String, language: Option<String>, text: String, offset: usize) -> R<super::codegen::Class> {
    let l = self::language(&path, language)?;
    super::codegen::class_at(l, &text, utf16_to_byte(&text, offset))
}

pub fn codegen_generate(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    kind: super::codegen::Gen,
    fields: Option<Vec<String>>,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    let r = super::codegen::generate(l, &text, utf16_to_byte(&text, offset), kind, fields.as_deref())?;
    Ok(out(&text, r))
}

#[derive(Default)]
struct ToolCache {
    root: Option<PathBuf>,
    sets: Vec<Toolset>,
    tools: HashMap<String, Tool>,
}

#[derive(Default)]
pub struct FeatureState {
    tools: std::sync::Arc<Mutex<ToolCache>>,
    http: std::sync::Arc<Mutex<http::Session>>,
    test_runs: Mutex<HashMap<u32, (testrun::Plan, crate::ipc::Capture)>>,
    usages: std::sync::Arc<Mutex<super::usages::UsageIndex>>,
    dap: std::sync::Arc<Mutex<HashMap<u32, std::sync::Arc<super::dap::Session>>>>,
    dap_seq: std::sync::Arc<std::sync::atomic::AtomicU32>,
    profiles: Mutex<HashMap<u32, super::profile::Plan>>,
}

fn lock(c: &Mutex<ToolCache>) -> std::sync::MutexGuard<'_, ToolCache> {
    c.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn detect_cached(c: &Mutex<ToolCache>, root: &Path, refresh: bool) -> Vec<Toolset> {
    {
        let g = lock(c);
        if !refresh && g.root.as_deref() == Some(root) {
            return g.sets.clone();
        }
    }
    let sets = toolsets::detect(root);
    let mut g = lock(c);
    g.root = Some(root.to_path_buf());
    g.tools = sets.iter().flat_map(|s| s.tools.iter().map(|t| (t.id.clone(), t.clone()))).collect();
    g.sets = sets.clone();
    sets
}

pub async fn toolsets_detect(
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    refresh: Option<bool>,
) -> R<Vec<Toolset>> {
    let root = root(&state)?;
    let c = features.tools.clone();
    blocking(move || Ok(detect_cached(&c, &root, refresh.unwrap_or(false)))).await
}

pub async fn toolsets_suggest(
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    event: Event,
    file: Option<String>,
    output: Option<String>,
) -> R<Vec<Suggestion>> {
    let root = root(&state)?;
    let c = features.tools.clone();
    blocking(move || {
        let sets = detect_cached(&c, &root, false);
        let file = file.map(PathBuf::from);
        let out = toolsets::suggest(&root, &sets, event, file.as_deref(), output.as_deref());
        let mut g = lock(&c);
        for s in &out {
            g.tools.insert(s.tool.id.clone(), s.tool.clone());
        }
        Ok(out)
    })
    .await
}

pub fn toolset_run(
    app: AppHandle,
    state: State<AppState>,
    features: State<FeatureState>,
    id: String,
    file: Option<String>,
    confirmed: Option<bool>,
) -> R<u32> {
    let root = root(&state)?;
    let tool = lock(&features.tools)
        .tools
        .get(&id)
        .cloned()
        .ok_or("this tool is no longer available; refresh the toolsets")?;
    if tool.confirm && confirmed != Some(true) {
        return Err(format!("`{}` changes the project or the system; confirm before running it", tool.label));
    }
    let cmd = toolsets::render(&root, &tool, file.as_deref().map(Path::new))?;
    let cwd = root.join(&tool.cwd);
    if !cwd.starts_with(&root) || !cwd.is_dir() {
        return Err("the tool's folder no longer exists".into());
    }
    Ok(crate::ipc::start_tool_job(&app, &state, cmd, &tool.label, &cwd, Vec::new()))
}

pub fn set_keymap(state: State<AppState>, name: String) -> R<()> {
    if !super::keymaps::NAMES.iter().any(|(n, _)| *n == name) {
        return Err(format!("unknown keymap `{name}`"));
    }
    let path = crate::settings::config_dir().join("settings.json");
    crate::settings::ensure_file(&path, crate::settings::SETTINGS_TEMPLATE).map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    std::fs::write(&path, super::keymaps::set_in_settings(&text, &name)).map_err(|e| e.to_string())?;
    crate::ipc::invalidate_config(&state);
    Ok(())
}

pub fn code_optimize_imports(path: String, language: Option<String>, text: String) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    let r = super::inspections::optimize_imports(l, &text, &path)?;
    Ok(out(&text, r))
}

#[derive(Serialize)]
pub struct ProjectFinding {
    path: PathBuf,
    line: u32,
    col: u32,
    kind: &'static str,
    message: String,
    line_text: String,
}

pub async fn code_inspect_project(
    state: State<'_, AppState>,
    buffers: HashMap<String, String>,
) -> R<Vec<ProjectFinding>> {
    let root = root(&state)?;
    blocking(move || {
        let buffers = self::buffers(buffers);
        let files = super::search::text_files(&root, &[], &[]);
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
        let chunk = files.len().div_ceil(threads).max(1);
        let buffers = std::sync::Arc::new(buffers);
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                let part = part.to_vec();
                let buffers = buffers.clone();
                std::thread::spawn(move || {
                    let mut out = Vec::new();
                    for p in part {
                        let Some(l) = lang::for_path(&p) else { continue };
                        let text = match buffers.get(&p) {
                            Some(t) => t.clone(),
                            None => match std::fs::read_to_string(&p) {
                                Ok(t) if t.len() < 2 * 1024 * 1024 => t,
                                _ => continue,
                            },
                        };
                        let a = crate::lang::analyze::analyze(l, &text);
                        for f in super::inspections::inspect(l, &text, &p.to_string_lossy(), &a) {
                            let ls = text[..f.start].rfind('\n').map_or(0, |i| i + 1);
                            let le = text[f.start..].find('\n').map_or(text.len(), |i| f.start + i);
                            out.push(ProjectFinding {
                                path: p.clone(),
                                line: f.line,
                                col: f.col,
                                kind: f.kind,
                                message: f.message,
                                line_text: text[ls..le].trim().chars().take(200).collect(),
                            });
                        }
                    }
                    out
                })
            })
            .collect();
        let mut all: Vec<ProjectFinding> = handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect();
        all.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
        all.truncate(20_000);
        Ok(all)
    })
    .await
}

fn scan_project<T: Send + 'static>(
    root: &Path,
    buffers: HashMap<PathBuf, String>,
    needle: String,
    f: fn(&'static Language, &str, &Path, &str) -> Vec<T>,
) -> Vec<T> {
    let files = super::search::text_files(root, &[], &[]);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let chunk = files.len().div_ceil(threads).max(1);
    let buffers = std::sync::Arc::new(buffers);
    let handles: Vec<_> = files
        .chunks(chunk)
        .map(|part| {
            let part = part.to_vec();
            let buffers = buffers.clone();
            let needle = needle.clone();
            std::thread::spawn(move || {
                let mut out = Vec::new();
                for p in part {
                    let Some(l) = lang::for_path(&p) else { continue };
                    let text = match buffers.get(&p) {
                        Some(t) => t.clone(),
                        None => match std::fs::read_to_string(&p) {
                            Ok(t) if t.len() < 2 * 1024 * 1024 => t,
                            _ => continue,
                        },
                    };
                    if text.contains(needle.as_str()) {
                        out.extend(f(l, &text, &p, &needle));
                    }
                }
                out
            })
        })
        .collect();
    handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
}

#[derive(Serialize)]
pub struct Loc {
    path: PathBuf,
    line: u32,
    col: u32,
    kind: String,
}

fn defs(state: &AppState, name: &str, kinds: &[crate::lang::SymKind]) -> Vec<Loc> {
    crate::ipc::index_definitions(state, name)
        .into_iter()
        .filter(|(_, s)| kinds.contains(&s.kind))
        .take(8)
        .map(|(p, s)| Loc { path: p, line: s.line, col: s.col, kind: s.kind.label().to_string() })
        .collect()
}

const FN_KINDS: &[crate::lang::SymKind] = &[crate::lang::SymKind::Function, crate::lang::SymKind::Method];
const TYPE_KINDS: &[crate::lang::SymKind] = &[
    crate::lang::SymKind::Class,
    crate::lang::SymKind::Struct,
    crate::lang::SymKind::Interface,
    crate::lang::SymKind::Trait,
    crate::lang::SymKind::Enum,
    crate::lang::SymKind::Type,
];

#[derive(Serialize)]
pub struct CallersOut {
    name: String,
    callers: Vec<super::hierarchy::Caller>,
}

pub async fn hierarchy_callers(
    state: State<'_, AppState>,
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    name: Option<String>,
    buffers: HashMap<String, String>,
) -> R<CallersOut> {
    let root = root(&state)?;
    let name = match name {
        Some(n) => n,
        None => {
            let l = self::language(&path, language)?;
            super::hierarchy::function_at(l, &text, utf16_to_byte(&text, offset))
                .map(|x| x.0)
                .ok_or("put the cursor on a function")?
        }
    };
    let mut b = self::buffers(buffers);
    b.insert(PathBuf::from(&path), text);
    let n2 = name.clone();
    let mut callers = blocking(move || Ok(scan_project(&root, b, n2, super::hierarchy::callers_in))).await?;
    callers.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    Ok(CallersOut { name, callers })
}

#[derive(Serialize)]
pub struct CalleeOut {
    name: String,
    count: usize,
    line: u32,
    col: u32,
    member: bool,
    defs: Vec<Loc>,
}

#[derive(Serialize)]
pub struct CalleesOut {
    name: String,
    callees: Vec<CalleeOut>,
}

pub fn hierarchy_callees(
    state: State<AppState>,
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    name: Option<String>,
) -> R<CalleesOut> {
    let (text, offset, path) = match name {
        Some(n) => {
            let d = defs(&state, &n, FN_KINDS)
                .into_iter()
                .next()
                .ok_or_else(|| format!("`{n}` is not defined in this project"))?;
            let t = std::fs::read_to_string(&d.path).map_err(|e| e.to_string())?;
            let off = t.split_inclusive('\n').take(d.line as usize - 1).map(str::len).sum::<usize>() + d.col as usize;
            (t, off, d.path.to_string_lossy().to_string())
        }
        None => {
            let off = utf16_to_byte(&text, offset);
            (text, off, path)
        }
    };
    let l = self::language(&path, language)?;
    let (fname, list) = super::hierarchy::callees_in(l, &text, offset)?;
    let callees = list
        .into_iter()
        .map(|c| {
            let d = defs(&state, &c.name, FN_KINDS);
            CalleeOut { name: c.name, count: c.count, line: c.line, col: c.col, member: c.member, defs: d }
        })
        .collect();
    Ok(CalleesOut { name: fname, callees })
}

#[derive(Serialize)]
pub struct SuperOut {
    name: String,
    defs: Vec<Loc>,
}

#[derive(Serialize)]
pub struct TypesOut {
    name: String,
    kind: String,
    supertypes: Vec<SuperOut>,
    subtypes: Vec<super::hierarchy::TypeRef>,
}

pub async fn hierarchy_types(
    state: State<'_, AppState>,
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    name: Option<String>,
    buffers: HashMap<String, String>,
) -> R<TypesOut> {
    let root = root(&state)?;
    let (name, kind) = match name {
        Some(n) => (n, String::new()),
        None => {
            let l = self::language(&path, language.clone())?;
            let (n, k, _) = super::hierarchy::type_at(l, &text, utf16_to_byte(&text, offset))
                .ok_or("put the cursor on a class, interface or type")?;
            (n, k)
        }
    };
    let mut supers: Vec<String> = Vec::new();
    if let Ok(l) = self::language(&path, language) {
        supers.extend(super::hierarchy::supertypes_in(l, &text, &name));
    }
    for d in defs(&state, &name, TYPE_KINDS) {
        if d.path.to_string_lossy() == path {
            continue;
        }
        if let (Some(l), Ok(t)) = (lang::for_path(&d.path), std::fs::read_to_string(&d.path)) {
            for s in super::hierarchy::supertypes_in(l, &t, &name) {
                if !supers.contains(&s) {
                    supers.push(s);
                }
            }
        }
    }
    let mut b = self::buffers(buffers);
    b.insert(PathBuf::from(&path), text);
    let n2 = name.clone();
    let mut subtypes = blocking(move || Ok(scan_project(&root, b, n2, super::hierarchy::subtypes_in))).await?;
    subtypes.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
    let supertypes = supers.into_iter().map(|s| SuperOut { defs: defs(&state, &s, TYPE_KINDS), name: s }).collect();
    Ok(TypesOut { name, kind, supertypes, subtypes })
}

pub fn terminal_shells() -> Vec<super::terminal::Shell> {
    super::terminal::shells()
}

pub async fn terminal_history(limit: Option<usize>) -> R<Vec<String>> {
    blocking(move || Ok(super::terminal::history(limit.unwrap_or(3000).min(20_000)))).await
}

pub async fn terminal_complete(
    state: State<'_, AppState>,
    line: String,
    cwd: Option<String>,
) -> R<super::terminal::Completion> {
    let dir = cwd
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| project_root(&state))
        .unwrap_or_else(|| PathBuf::from("."));
    blocking(move || Ok(super::terminal::complete(&line, &dir))).await
}

#[derive(Serialize)]
pub struct HttpRequestInfo {
    index: usize,
    name: Option<String>,
    method: String,
    url: String,
    line: usize,
}

pub fn http_requests(text: String) -> Vec<HttpRequestInfo> {
    http::parse(&text)
        .requests
        .into_iter()
        .enumerate()
        .map(|(index, r)| HttpRequestInfo { index, name: r.name, method: r.method, url: r.url, line: r.line })
        .collect()
}

pub fn http_envs(state: State<'_, AppState>, path: String) -> R<Vec<String>> {
    Ok(http::env_names(Path::new(&path), &root(&state)?))
}

fn http_prepare(
    state: &AppState,
    session: &http::Session,
    path: &str,
    text: &str,
    line: usize,
    env: Option<&str>,
) -> R<(http::Request, http::Resolved, PathBuf, PathBuf)> {
    let root = root(state)?;
    let file = http::parse(text);
    let i = http::at_line(&file, line).ok_or("no request at the cursor")?;
    let req = file.requests[i].clone();
    let path = Path::new(path);
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| root.clone());
    let env = http::env_vars(path, &root, env);
    let resolved = http::resolve(&req, &http::Vars { file: &file.vars, env: &env, session }, &dir, &root)?;
    Ok((req, resolved, dir, root))
}

fn http_session(s: &Mutex<http::Session>) -> std::sync::MutexGuard<'_, http::Session> {
    s.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub async fn http_run(
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    path: String,
    text: String,
    line: usize,
    env: Option<String>,
) -> R<http::Response> {
    let shared = features.http.clone();
    let mut session = http_session(&shared).clone();
    let (req, resolved, dir, root) = http_prepare(&state, &session, &path, &text, line, env.as_deref())?;
    if let Some(m) = resolved.missing.first() {
        return Err(format!(
            "unresolved variable {{{{{m}}}}}; define it in the file, http-client.env.json or a response handler"
        ));
    }
    blocking(move || {
        let resp = http::send(&req, resolved, &mut session, &dir, &root)?;
        *http_session(&shared) = session;
        Ok(resp)
    })
    .await
}

pub fn http_curl(
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    path: String,
    text: String,
    line: usize,
    env: Option<String>,
) -> R<String> {
    let session = http_session(&features.http).clone();
    let (_, resolved, _, _) = http_prepare(&state, &session, &path, &text, line, env.as_deref())?;
    Ok(http::to_curl(&resolved))
}

pub fn http_from_curl(command: String) -> R<String> {
    http::from_curl(&command)
}

pub fn http_reset(features: State<'_, FeatureState>) {
    *http_session(&features.http) = http::Session::default();
}

pub fn tests_discover(path: String, language: Option<String>, text: String) -> Vec<testrun::TestItem> {
    language
        .as_deref()
        .and_then(lang::by_id)
        .or_else(|| lang::for_path(Path::new(&path)))
        .map(|l| testrun::discover(l, &path, &text))
        .unwrap_or_default()
}

#[derive(Serialize)]
pub struct TestRunInfo {
    id: u32,
    framework: testrun::Framework,
    label: String,
    command: String,
}

pub fn tests_run(
    app: AppHandle,
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    target: testrun::Target,
) -> R<TestRunInfo> {
    let root = root(&state)?;
    let plan = testrun::plan(&root, &target)?;
    let capture: crate::ipc::Capture = Default::default();
    let id = crate::ipc::start_job_with(
        &app,
        &state,
        plan.command.clone(),
        &plan.label,
        &plan.cwd,
        None,
        Some(capture.clone()),
    );
    let info = TestRunInfo { id, framework: plan.framework, label: plan.label.clone(), command: plan.command.clone() };
    features.test_runs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, (plan, capture));
    Ok(info)
}

#[derive(Serialize)]
pub struct TestResultsOut {
    outcomes: Vec<testrun::Outcome>,
    coverage: Vec<testrun::FileCoverage>,
}

pub async fn tests_results(features: State<'_, FeatureState>, id: u32) -> R<TestResultsOut> {
    let (plan, capture) = features
        .test_runs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&id)
        .ok_or("unknown test run")?;
    blocking(move || {
        let out = std::mem::take(&mut *capture.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        Ok(TestResultsOut { outcomes: testrun::results(&plan, &out), coverage: testrun::coverage(&plan) })
    })
    .await
}

pub async fn vcs_blame(state: State<'_, AppState>, path: String, text: Option<String>) -> R<Vec<vcs::BlameLine>> {
    let root = root(&state)?;
    blocking(move || vcs::blame(&root, &path, text.as_deref())).await
}

pub async fn vcs_log(
    state: State<'_, AppState>,
    path: Option<String>,
    rev: Option<String>,
    limit: Option<usize>,
    skip: Option<usize>,
    query: Option<String>,
) -> R<Vec<vcs::Commit>> {
    let root = root(&state)?;
    blocking(move || {
        vcs::log(&root, path.as_deref(), rev.as_deref(), limit.unwrap_or(200), skip.unwrap_or(0), query.as_deref())
    })
    .await
}

pub async fn vcs_show(state: State<'_, AppState>, rev: String) -> R<vcs::CommitDetails> {
    let root = root(&state)?;
    blocking(move || vcs::show(&root, &rev)).await
}

pub async fn vcs_file_at(state: State<'_, AppState>, rev: String, path: String) -> R<String> {
    let root = root(&state)?;
    blocking(move || vcs::file_at(&root, &rev, &path)).await
}

pub async fn vcs_diff(state: State<'_, AppState>, rev: String, path: Option<String>) -> R<String> {
    let root = root(&state)?;
    blocking(move || vcs::diff(&root, &rev, path.as_deref())).await
}

pub async fn vcs_branches(state: State<'_, AppState>) -> R<Vec<vcs::Branch>> {
    let root = root(&state)?;
    blocking(move || vcs::branches(&root)).await
}

pub async fn vcs_stashes(state: State<'_, AppState>) -> R<Vec<vcs::Stash>> {
    let root = root(&state)?;
    blocking(move || vcs::stashes(&root)).await
}

pub async fn vcs_stash_files(state: State<'_, AppState>, index: usize) -> R<Vec<vcs::Changed>> {
    let root = root(&state)?;
    blocking(move || vcs::stash_files(&root, index)).await
}

pub async fn vcs_conflicts(state: State<'_, AppState>) -> R<Vec<String>> {
    let root = root(&state)?;
    blocking(move || vcs::conflicts(&root)).await
}

pub async fn vcs_conflict_versions(state: State<'_, AppState>, path: String) -> R<vcs::Conflict> {
    let root = root(&state)?;
    blocking(move || vcs::conflict_versions(&root, &path)).await
}

pub async fn vcs_state(state: State<'_, AppState>) -> R<vcs::RepoState> {
    let root = root(&state)?;
    blocking(move || vcs::repo_state(&root)).await
}

pub fn vcs_run(
    app: AppHandle,
    state: State<'_, AppState>,
    op: String,
    args: serde_json::Value,
    confirmed: Option<bool>,
) -> R<u32> {
    let root = root(&state)?;
    if vcs::destructive(&op, &args) && confirmed != Some(true) {
        return Err(format!("git {op} discards work; confirm it first"));
    }
    let cmd = vcs::command(&root, &op, &args)?;
    Ok(crate::ipc::start_job_with(
        &app,
        &state,
        cmd,
        &format!("Git · {op}"),
        &root,
        Some(crate::process::Sandbox::Standard),
        None,
    ))
}

pub fn scratch_new(ext: String, text: Option<String>) -> R<String> {
    super::scratch::create_in(&super::scratch::dir(), &ext, text.as_deref().unwrap_or(""))
        .map(|p| p.to_string_lossy().into_owned())
}

pub fn scratch_list() -> Vec<super::scratch::Scratch> {
    super::scratch::list_in(&super::scratch::dir())
}

pub fn scratch_delete(path: String) -> R<()> {
    super::scratch::delete_in(&super::scratch::dir(), &path)
}

pub fn scratch_rename(path: String, name: String) -> R<String> {
    super::scratch::rename_in(&super::scratch::dir(), &path, &name).map(|p| p.to_string_lossy().into_owned())
}

pub async fn code_lenses(
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    path: String,
    text: String,
    buffers: HashMap<String, String>,
) -> R<Vec<super::usages::Lens>> {
    let root = root(&state)?;
    let Some((_, analysis)) = crate::ipc::analysis_for(&state, &path, &text) else { return Ok(Vec::new()) };
    let wanted: Vec<String> =
        analysis.symbols.iter().filter(|s| super::usages::wants_lens(s)).map(|s| s.name.clone()).collect();
    let defs: HashMap<String, u32> =
        wanted.iter().map(|n| (n.clone(), crate::ipc::index_definitions(&state, n).len() as u32)).collect();
    let index = features.usages.clone();
    let mut buffers = self::buffers(buffers);
    buffers.insert(PathBuf::from(&path), text);
    blocking(move || {
        let overrides: HashMap<PathBuf, HashMap<String, u32>> = buffers
            .iter()
            .filter_map(|(p, t)| lang::for_path(p).map(|l| (p.clone(), super::usages::count_words(l, t))))
            .collect();
        let mut idx = index.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        idx.refresh(&root);
        let traits: Vec<String> = analysis
            .symbols
            .iter()
            .filter(|s| matches!(s.kind, crate::lang::SymKind::Interface | crate::lang::SymKind::Trait))
            .map(|s| s.name.clone())
            .collect();
        let mut impls: HashMap<String, u32> = HashMap::new();
        for t in traits {
            let n = scan_project(&root, HashMap::new(), t.clone(), super::hierarchy::subtypes_in).len() as u32;
            impls.insert(t, n);
        }
        Ok(super::usages::lenses(
            &analysis.symbols,
            |n| idx.total(n, &overrides),
            |n| defs.get(n).copied().unwrap_or(1),
            |n| impls.get(n).copied().unwrap_or(0),
        ))
    })
    .await
}

pub fn project_sources(root: &Path, buffers: &HashMap<PathBuf, String>) -> Vec<(PathBuf, &'static Language, String)> {
    super::search::text_files(root, &[], &[])
        .into_iter()
        .filter(|p| {
            let n = p.to_string_lossy();
            !n.contains(".min.") && !n.contains("/vendor/") && !n.contains("\\vendor\\") && !n.contains("node_modules")
        })
        .filter_map(|p| {
            let l = lang::for_path(&p)?;
            if matches!(
                l.id.as_str(),
                "json"
                    | "jsonc"
                    | "jsonl"
                    | "yaml"
                    | "toml"
                    | "xml"
                    | "markdown"
                    | "csv"
                    | "ini"
                    | "properties"
                    | "plaintext"
                    | "svg"
                    | "http"
            ) {
                return None;
            }
            let text = match buffers.get(&p) {
                Some(t) => t.clone(),
                None => {
                    let m = std::fs::metadata(&p).ok()?;
                    if m.len() > 1024 * 1024 {
                        return None;
                    }
                    std::fs::read_to_string(&p).ok()?
                }
            };
            Some((p, l, text))
        })
        .collect()
}

pub async fn code_duplicates(
    state: State<'_, AppState>,
    path: Option<String>,
    buffers: HashMap<String, String>,
    min_tokens: Option<usize>,
) -> R<Vec<super::duplicates::Group>> {
    let root = root(&state)?;
    blocking(move || {
        let files = project_sources(&root, &self::buffers(buffers));
        let opts = super::duplicates::Options { min_tokens: min_tokens.unwrap_or(60), ..Default::default() };
        let mut groups = super::duplicates::find(&files, &opts);
        if let Some(p) = path {
            groups.retain(|g| g.locations.iter().any(|l| l.path == p));
        }
        groups.truncate(500);
        Ok(groups)
    })
    .await
}

#[derive(Serialize)]
pub struct FileChange {
    path: String,
    edits: Vec<EditOut>,
    text: String,
}

#[derive(Serialize)]
pub struct MultiRefactor {
    current: RefactorOut,
    others: Vec<FileChange>,
}

#[allow(clippy::too_many_arguments)]
fn other_call_sites(
    root: Option<PathBuf>,
    current: &Path,
    l: &'static Language,
    buffers: HashMap<PathBuf, String>,
    name: &str,
    old: &[super::signature::Param],
    spec: &[super::signature::NewParam],
    rename: Option<&str>,
) -> Vec<FileChange> {
    let Some(root) = root else { return Vec::new() };
    let fam = super::syntax::family(&l.id);
    project_sources(&root, &buffers)
        .into_iter()
        .filter(|(p, pl, t)| p != current && super::syntax::family(&pl.id) == fam && t.contains(name))
        .filter_map(|(p, pl, t)| {
            let edits = super::signature::update_calls(pl, &t, name, old, spec, None, rename);
            if edits.is_empty() {
                return None;
            }
            let new_text = refactor::apply(&t, &edits);
            Some(FileChange {
                path: p.to_string_lossy().into_owned(),
                edits: edits
                    .into_iter()
                    .map(|e| EditOut { start: byte_to_utf16(&t, e.start), end: byte_to_utf16(&t, e.end), text: e.text })
                    .collect(),
                text: new_text,
            })
        })
        .collect()
}

#[derive(Serialize)]
pub struct SignatureInfo {
    name: String,
    params: Vec<super::signature::Param>,
    family: String,
}

pub fn refactor_signature_info(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
) -> R<SignatureInfo> {
    let l = self::language(&path, language)?;
    let d = refactor::Doc::new(l, &text);
    let sig = d.sig();
    let t = super::signature::function_at(&d, &sig, utf16_to_byte(&text, offset))
        .ok_or("put the cursor on a function or method")?;
    Ok(SignatureInfo {
        name: t.symbol.name.clone(),
        params: super::signature::params(&d, &sig, &t),
        family: format!("{:?}", d.fam),
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn refactor_change_signature(
    state: State<'_, AppState>,
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    params: Vec<super::signature::NewParam>,
    new_name: Option<String>,
    buffers: HashMap<String, String>,
) -> R<MultiRefactor> {
    let l = self::language(&path, language)?;
    let root = project_root(&state);
    blocking(move || {
        let s =
            super::signature::change_signature(l, &text, utf16_to_byte(&text, offset), &params, new_name.as_deref())?;
        let calls =
            super::signature::update_calls(l, &text, &s.name, &s.old, &params, Some(s.name_pos), new_name.as_deref());
        let edits = super::signature::merge(s.decl_edits, calls);
        let others = other_call_sites(
            root,
            Path::new(&path),
            l,
            self::buffers(buffers),
            &s.name,
            &s.old,
            &params,
            new_name.as_deref(),
        );
        Ok(MultiRefactor { current: out(&text, Refactoring { edits, cursor: None, warnings: Vec::new() }), others })
    })
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn refactor_introduce_parameter(
    state: State<'_, AppState>,
    path: String,
    language: Option<String>,
    text: String,
    start: usize,
    end: usize,
    name: String,
    buffers: HashMap<String, String>,
) -> R<MultiRefactor> {
    let l = self::language(&path, language)?;
    let root = project_root(&state);
    blocking(move || {
        let (s, spec, r) = super::signature::introduce_parameter(
            l,
            &text,
            utf16_to_byte(&text, start),
            utf16_to_byte(&text, end),
            &name,
        )?;
        let calls = super::signature::update_calls(l, &text, &s.name, &s.old, &spec, Some(s.name_pos), None);
        let edits = super::signature::merge(r.edits, calls);
        let others = other_call_sites(root, Path::new(&path), l, self::buffers(buffers), &s.name, &s.old, &spec, None);
        Ok(MultiRefactor { current: out(&text, Refactoring { edits, cursor: None, warnings: r.warnings }), others })
    })
    .await
}

pub fn refactor_introduce_constant(
    path: String,
    language: Option<String>,
    text: String,
    start: usize,
    end: usize,
    name: String,
    all: bool,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    let r = super::signature::introduce_constant(
        l,
        &text,
        utf16_to_byte(&text, start),
        utf16_to_byte(&text, end),
        &name,
        all,
    )?;
    Ok(out(&text, r))
}

pub fn util_hex(path: String, offset: u64, len: usize) -> R<super::utils::HexPage> {
    super::utils::hex_page(&path, offset, len)
}

pub fn util_file_info(path: String) -> R<super::utils::FileInfo> {
    super::utils::file_info(&path)
}

pub fn util_read_as(path: String, encoding: String) -> R<String> {
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    super::utils::decode(&bytes, &encoding)
}

pub fn util_convert_file(path: String, from: String, to: String, line_ending: Option<String>) -> R<()> {
    super::utils::convert_file(&path, &from, &to, line_ending.as_deref())
}

pub fn local_history_deleted(state: State<'_, AppState>) -> R<Vec<Revision>> {
    Ok(Store::new(&root(&state)?).deleted())
}

pub fn local_history_restore(state: State<'_, AppState>, path: String, hash: String) -> R<String> {
    Store::new(&root(&state)?).restore(&path, &hash).map(|p| p.to_string_lossy().into_owned())
}

pub fn diff_patch(a: String, b: String, a_name: String, b_name: String) -> String {
    super::diff::unified(&a, &b, &a_name, &b_name, 3)
}

pub async fn diff_folders(a: String, b: String) -> R<Vec<super::diff::FolderEntry>> {
    blocking(move || super::diff::compare_folders(Path::new(&a), Path::new(&b))).await
}

pub fn diff_apply_patch(app: AppHandle, state: State<'_, AppState>, patch_path: String, reverse: bool) -> R<u32> {
    let root = root(&state)?;
    let p = Path::new(&patch_path);
    if !p.is_file() {
        return Err(format!("{patch_path} is not a file"));
    }
    let q = super::toolsets::quote;
    let r = if reverse { " -R" } else { "" };
    let cmd = format!("git apply --check{r} {0} && git apply{r} --verbose {0}", q(&patch_path));
    Ok(crate::ipc::start_job_with(
        &app,
        &state,
        cmd,
        "Apply patch",
        &root,
        Some(crate::process::Sandbox::Standard),
        None,
    ))
}

pub fn recovery_save(path: String, text: String) -> R<()> {
    super::diff::recovery_save(&path, &text)
}

pub fn recovery_clear(path: String) {
    super::diff::recovery_clear(&path)
}

pub fn recovery_list() -> Vec<super::diff::Recovered> {
    super::diff::recovery_list()
}

pub async fn vcs_diff_working(state: State<'_, AppState>) -> R<String> {
    let root = root(&state)?;
    blocking(move || super::vcs::git(&root, &["diff", "HEAD", "--binary"])).await
}

pub fn settings_get(state: State<'_, AppState>, key: String) -> serde_json::Value {
    let v = serde_json::to_value(crate::ipc::current_settings(&state)).unwrap_or_default();
    key.split('.').fold(v, |acc, k| acc.get(k).cloned().unwrap_or(serde_json::Value::Null))
}

pub fn settings_defaults() -> serde_json::Value {
    serde_json::to_value(crate::settings::Settings::default()).unwrap_or_default()
}

pub fn settings_set(state: State<'_, AppState>, key: String, value: serde_json::Value) -> R<()> {
    if key.is_empty()
        || !key.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        || key.split('.').count() > 4
    {
        return Err(format!("invalid settings key `{key}`"));
    }
    let path = crate::settings::config_dir().join("settings.json");
    crate::settings::ensure_file(&path, crate::settings::SETTINGS_TEMPLATE).map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut parts = key.split('.');
    let top = parts.next().unwrap_or_default().to_string();
    let rest: Vec<&str> = parts.collect();
    let value = if rest.is_empty() {
        value
    } else {
        let user: serde_json::Value = serde_json::from_str(&crate::settings::strip_jsonc(&text)).unwrap_or_default();
        let mut obj = user.get(&top).cloned().filter(|v| v.is_object()).unwrap_or_else(|| serde_json::json!({}));
        let mut cur = &mut obj;
        for (i, p) in rest.iter().enumerate() {
            if i + 1 == rest.len() {
                cur[*p] = value.clone();
            } else {
                if !cur[*p].is_object() {
                    cur[*p] = serde_json::json!({});
                }
                cur = &mut cur[*p];
            }
        }
        obj
    };
    std::fs::write(&path, super::keymaps::set_key(&text, &top, &value)).map_err(|e| e.to_string())?;
    crate::ipc::invalidate_config(&state);
    Ok(())
}

#[derive(Serialize)]
pub struct ProjectIssue {
    path: String,
    line: u32,
    col: u32,
    code: &'static str,
    category: &'static str,
    severity: &'static str,
    message: String,
}

pub async fn code_quality_scan(
    state: State<'_, AppState>,
    category: Option<String>,
    buffers: HashMap<String, String>,
) -> R<(Vec<ProjectIssue>, Vec<String>)> {
    let root = root(&state)?;
    let disabled = crate::ipc::current_settings(&state).disabled_inspections;
    blocking(move || {
        let files = project_sources(&root, &self::buffers(buffers));
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
        let chunk = files.len().div_ceil(threads).max(1);
        let cat = category.clone();
        let mut out: Vec<ProjectIssue> = std::thread::scope(|sc| {
            let hs: Vec<_> = files
                .chunks(chunk)
                .map(|part| {
                    let disabled = &disabled;
                    let cat = &cat;
                    sc.spawn(move || {
                        let mut v = Vec::new();
                        for (p, l, t) in part {
                            let a = crate::lang::analyze::analyze(l, t);
                            let path = p.to_string_lossy().into_owned();
                            for i in super::quality::check(l, t, &path, &a, disabled) {
                                if cat.as_deref().is_none_or(|c| c == i.category) {
                                    v.push(ProjectIssue {
                                        path: path.clone(),
                                        line: i.line,
                                        col: i.col,
                                        code: i.code,
                                        category: i.category,
                                        severity: i.severity,
                                        message: i.message,
                                    });
                                }
                            }
                        }
                        v
                    })
                })
                .collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        out.sort_by(|a, b| {
            let rank = |s: &str| match s {
                "error" => 0,
                "warning" => 1,
                _ => 2,
            };
            rank(a.severity).cmp(&rank(b.severity)).then(a.path.cmp(&b.path)).then(a.line.cmp(&b.line))
        });
        out.truncate(5000);
        let env = if category.as_deref().is_none_or(|c| c == "security") {
            super::quality::env_problems(&root)
        } else {
            Vec::new()
        };
        Ok((out, env))
    })
    .await
}

pub fn security_audit(app: AppHandle, state: State<'_, AppState>) -> R<u32> {
    let root = root(&state)?;
    let has = |b: &str| crate::which::which(b).is_ok();
    let mut cmds: Vec<&str> = Vec::new();
    if root.join("Cargo.lock").exists() {
        if has("cargo-audit") {
            cmds.push("cargo audit");
        } else {
            cmds.push("echo 'cargo-audit is not installed: cargo install cargo-audit'");
        }
    }
    if root.join("package-lock.json").exists() || root.join("package.json").exists() && has("npm") {
        cmds.push("npm audit");
    }
    if root.join("pnpm-lock.yaml").exists() && has("pnpm") {
        cmds.push("pnpm audit");
    }
    if root.join("yarn.lock").exists() && has("yarn") {
        cmds.push("yarn audit");
    }
    if ["requirements.txt", "pyproject.toml", "Pipfile.lock", "poetry.lock"].iter().any(|f| root.join(f).exists()) {
        cmds.push(if has("pip-audit") {
            "pip-audit"
        } else {
            "echo 'pip-audit is not installed: pip install pip-audit'"
        });
    }
    if root.join("go.mod").exists() {
        cmds.push(if has("govulncheck") {
            "govulncheck ./..."
        } else {
            "echo 'govulncheck is not installed: go install golang.org/x/vuln/cmd/govulncheck@latest'"
        });
    }
    if root.join("composer.lock").exists() && has("composer") {
        cmds.push("composer audit");
    }
    if cmds.is_empty() {
        return Err("no supported dependency manifest found".into());
    }
    Ok(crate::ipc::start_job_with(
        &app,
        &state,
        cmds.join(" ; "),
        "Dependency audit",
        &root,
        Some(crate::process::Sandbox::Standard),
        None,
    ))
}

pub async fn arch_graph(
    state: State<'_, AppState>,
    level: String,
    buffers: HashMap<String, String>,
) -> R<super::arch::Graph> {
    let root = root(&state)?;
    let rules: Vec<super::arch::Rule> = crate::ipc::current_settings(&state)
        .architecture_rules
        .into_iter()
        .map(|r| super::arch::Rule { from: r.from, deny: r.deny })
        .collect();
    blocking(move || {
        let files = project_sources(&root, &self::buffers(buffers));
        Ok(super::arch::graph(&root, &files, &level, &rules))
    })
    .await
}

pub async fn arch_classes(
    state: State<'_, AppState>,
    folder: Option<String>,
    buffers: HashMap<String, String>,
) -> R<Vec<super::arch::ClassBox>> {
    let root = root(&state)?;
    blocking(move || {
        let mut files = project_sources(&root, &self::buffers(buffers));
        if let Some(f) = folder {
            let f = PathBuf::from(f);
            files.retain(|(p, _, _)| p.starts_with(&f));
        }
        Ok(super::arch::classes(&files, 400))
    })
    .await
}

pub fn code_rearrange(path: String, language: Option<String>, text: String, line: Option<u32>) -> R<String> {
    let l = self::language(&path, language)?;
    super::rearrange::rearrange(l, &text, line.unwrap_or(1))
}

#[derive(Serialize)]
pub struct SnippetOut {
    name: String,
    prefix: String,
    body: String,
    description: String,
}

pub fn snippets_for(language: Option<String>, vscode: bool) -> Vec<SnippetOut> {
    let mut out: Vec<SnippetOut> = Vec::new();
    let mut push = |s: &crate::lang::langs::Snippet| {
        out.push(SnippetOut {
            name: s.name.clone(),
            prefix: s.prefixes.first().cloned().unwrap_or_else(|| s.name.clone()),
            body: s.body.clone(),
            description: s.description.clone(),
        })
    };
    if let Some(l) = language.as_deref().and_then(lang::by_id) {
        l.snippets.iter().for_each(&mut push);
    }
    if let Some(u) = crate::lang::user::data() {
        u.snippets.get("global").into_iter().flatten().for_each(&mut push);
    }
    if vscode {
        for ext in cascade_ide_extension::vscode::discover_user() {
            for file in ext
                .snippets
                .iter()
                .filter(|s| s.language.is_empty() || Some(s.language.as_str()) == language.as_deref())
            {
                for (name, prefixes, body) in cascade_ide_extension::vscode::snippets(&file.path) {
                    out.push(SnippetOut {
                        prefix: prefixes.first().cloned().unwrap_or_else(|| name.clone()),
                        name,
                        body,
                        description: ext.name.clone(),
                    });
                }
            }
        }
    }
    out
}

fn file_templates_path() -> PathBuf {
    crate::settings::config_dir().join("file-templates")
}

#[derive(Serialize)]
pub struct FileTemplate {
    name: String,
    ext: String,
    text: String,
}

pub fn file_templates() -> Vec<FileTemplate> {
    std::fs::read_dir(file_templates_path())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file() && e.file_name() != "README.txt")
        .filter_map(|e| {
            let p = e.path();
            Some(FileTemplate {
                name: p.file_stem()?.to_string_lossy().into_owned(),
                ext: p.extension().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default(),
                text: std::fs::read_to_string(&p).ok()?,
            })
        })
        .collect()
}

pub fn file_templates_dir() -> R<String> {
    let dir = file_templates_path();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let readme = dir.join("README.txt");
    if !readme.exists() {
        std::fs::write(&readme, "Put one file per template in this folder, for example \"Service.java\".\nThe file name becomes the template name and its extension the new file's extension.\nVariables: ${NAME} (file name without extension), ${PACKAGE}, ${DATE}, ${USER}.\n").map_err(|e| e.to_string())?;
    }
    Ok(readme.to_string_lossy().into_owned())
}

#[derive(Serialize)]
pub struct HintOut {
    pos: usize,
    label: String,
    kind: &'static str,
}

pub fn inlay_hints(state: State<'_, AppState>, path: String, text: String, from: usize, to: usize) -> Vec<HintOut> {
    let Some(l) = lang::for_path(Path::new(&path)) else { return Vec::new() };
    if text.len() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    if let Some((srv, _)) = crate::ipc::lsp_for(&state, &path, &text).filter(|(s, _)| s.has("inlayHintProvider"))
        && let Ok(v) = srv.request("textDocument/inlayHint", serde_json::json!({ "textDocument": { "uri": crate::lsp::uri(Path::new(&path)) }, "range": { "start": crate::lsp::position(&text, from), "end": crate::lsp::position(&text, to) } }), std::time::Duration::from_millis(2500))
        && let Some(list) = v.as_array()
    {
        return list.iter().map(|h| {
            let label = match &h["label"] {
                serde_json::Value::Array(parts) => parts.iter().filter_map(|p| p["value"].as_str()).collect::<String>(),
                other => other.as_str().unwrap_or("").to_string(),
            };
            let label = format!("{}{}{}", if h["paddingLeft"].as_bool() == Some(true) { " " } else { "" }, label.trim(), if h["paddingRight"].as_bool() == Some(true) { " " } else { "" });
            HintOut { pos: crate::lsp::offset(&text, &h["position"]), label, kind: if h["kind"].as_u64() == Some(2) { "parameter" } else { "type" } }
        }).collect();
    }
    let lookup =
        |name: &str| crate::ipc::index_definitions(&state, name).into_iter().map(|(_, s)| s).collect::<Vec<_>>();
    super::inlay::hints(l, &text, &lookup, utf16_to_byte(&text, from), utf16_to_byte(&text, to))
        .into_iter()
        .map(|h| HintOut { pos: byte_to_utf16(&text, h.pos), label: h.label, kind: h.kind })
        .collect()
}

pub fn run_configs(state: State<'_, AppState>) -> R<Vec<super::runconfig::Config>> {
    super::runconfig::load(&root(&state)?)
}

pub fn run_configs_save(state: State<'_, AppState>, configs: Vec<super::runconfig::Config>) -> R<()> {
    super::runconfig::save(&root(&state)?, &configs)
}

pub fn run_configs_file(state: State<'_, AppState>) -> R<String> {
    let root = root(&state)?;
    let p = super::runconfig::file(&root);
    if !p.exists() {
        std::fs::create_dir_all(p.parent().unwrap_or(&root)).map_err(|e| e.to_string())?;
        std::fs::write(&p, super::runconfig::TEMPLATE).map_err(|e| e.to_string())?;
    }
    Ok(p.to_string_lossy().into_owned())
}

#[derive(Serialize)]
pub struct RunStarted {
    jobs: Vec<u32>,
    open_url: Option<String>,
    command: String,
}

pub fn run_config_start(app: AppHandle, state: State<'_, AppState>, name: String) -> R<RunStarted> {
    let root = root(&state)?;
    let all = super::runconfig::load(&root)?;
    let settings = crate::ipc::current_settings(&state);
    let bs = crate::toolchain::detect(&root);
    let builtin = |n: &str| -> Option<String> {
        use crate::toolchain::Action;
        let act = match n {
            "build" => Some(Action::Build),
            "rebuild" => Some(Action::Rebuild),
            "test" => Some(Action::Test),
            "clean" => Some(Action::Clean),
            "release" => Some(Action::Release),
            _ => None,
        };
        if let Some(a) = act {
            return bs.as_ref().and_then(|b| b.command(a, ""));
        }
        if let Some(t) = n.strip_prefix("test:") {
            let target = super::testrun::Target {
                file: (!t.is_empty()).then(|| root.join(t).to_string_lossy().into_owned()),
                ..Default::default()
            };
            return super::testrun::plan(&root, &target).ok().map(|p| p.command);
        }
        settings.tasks.iter().find(|t| t.name == n || format!("task:{}", t.name) == n).map(|t| t.command.clone())
    };
    let plan = super::runconfig::plan(&root, &all, &name, &builtin, 0)?;
    let mut jobs = Vec::new();
    let mut url = plan.open_url.clone();
    if plan.parallel.is_empty() {
        jobs.push(crate::ipc::start_job_env(
            &app,
            &state,
            plan.command.clone(),
            &format!("Run · {name}"),
            &plan.cwd,
            None,
            None,
            &plan.env,
        ));
    } else {
        for n in &plan.parallel {
            let p = super::runconfig::plan(&root, &all, n, &builtin, 1)?;
            url = url.or(p.open_url.clone());
            if p.command != "true" {
                jobs.push(crate::ipc::start_job_env(
                    &app,
                    &state,
                    p.command,
                    &format!("Run · {n}"),
                    &p.cwd,
                    None,
                    None,
                    &p.env,
                ));
            }
        }
    }
    Ok(RunStarted { jobs, open_url: url, command: plan.command })
}

fn dap_adapter_name(cfg: &super::dap::LaunchConfig, root: &Path) -> String {
    if !cfg.adapter.is_empty() {
        return cfg.adapter.clone();
    }
    let ext = Path::new(&cfg.program).extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext {
        "py" => "python",
        "go" => "go",
        "cs" | "dll" => "csharp",
        "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "jsx" | "tsx" => "node",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        _ if ["pom.xml", "build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"]
            .iter()
            .any(|f| root.join(f).exists())
            && cfg.program.is_empty() =>
        {
            if root.join("src/main/kotlin").is_dir() {
                "kotlin"
            } else {
                "java"
            }
        }
        _ if !cfg.module.is_empty() => "python",
        _ if root.join("go.mod").exists() && cfg.program.is_empty() => "go",
        _ => "lldb",
    }
    .into()
}

fn dap_program(cfg: &mut super::dap::LaunchConfig, root: &Path, adapter: &str) -> R<()> {
    if cfg.request == "attach" || !cfg.program.is_empty() && Path::new(&cfg.program).is_absolute() {
        return Ok(());
    }
    if !cfg.program.is_empty() {
        cfg.program = root.join(&cfg.program).to_string_lossy().into_owned();
        let ext = Path::new(&cfg.program).extension().and_then(|e| e.to_str()).unwrap_or("");
        if matches!(adapter, "lldb" | "gdb" | "rust" | "c" | "cpp") && matches!(ext, "c" | "cc" | "cpp" | "cxx" | "rs")
        {
            let src = cfg.program.clone();
            let out = src.trim_end_matches(&format!(".{ext}")).to_string();
            let status = if ext == "rs" {
                std::process::Command::new("rustc").args(["-g", &src, "-o", &out]).current_dir(root).output()
            } else {
                std::process::Command::new(if ext == "c" { "cc" } else { "c++" })
                    .args(["-g", "-O0", &src, "-o", &out])
                    .current_dir(root)
                    .output()
            }
            .map_err(|e| e.to_string())?;
            if !status.status.success() {
                return Err(format!("build failed:\n{}", String::from_utf8_lossy(&status.stderr)));
            }
            cfg.program = out;
        }
        return Ok(());
    }
    if root.join("Cargo.toml").exists() {
        let out = std::process::Command::new("cargo")
            .args(["build", "--message-format=json"])
            .current_dir(root)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "cargo build failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .rev()
                    .take(30)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        let exe = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|v| {
                v["reason"] == "compiler-artifact"
                    && v["target"]["kind"].as_array().is_some_and(|k| k.iter().any(|x| x == "bin"))
            })
            .filter_map(|v| v["executable"].as_str().map(String::from))
            .next_back();
        cfg.program = exe.ok_or("no binary target to debug")?;
        return Ok(());
    }
    if root.join("go.mod").exists() {
        cfg.program = root.to_string_lossy().into_owned();
        return Ok(());
    }
    Err("choose a program to debug".into())
}

#[derive(Serialize)]
pub struct DapStarted {
    session: u32,
    adapter: String,
    capabilities: serde_json::Value,
    program: String,
}

#[allow(clippy::too_many_arguments)]
pub async fn dap_start(
    app: AppHandle,
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    config: super::dap::LaunchConfig,
    breakpoints: Vec<super::dap::SourceBreakpoints>,
    function_breakpoints: Vec<serde_json::Value>,
    exception_filters: Vec<String>,
) -> R<DapStarted> {
    let root = root(&state)?;
    let id = features.dap_seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let seq = features.dap_seq.clone();
    let sessions = features.dap.clone();
    blocking(move || {
        let mut cfg = config;
        let name = dap_adapter_name(&cfg, &root);
        if matches!(name.as_str(), "java" | "kotlin") && !cfg.program.is_empty() && !Path::new(&cfg.program).is_absolute() {
            cfg.program = root.join(&cfg.program).to_string_lossy().into_owned();
        }
        let java = if name == "java" && cfg.adapter_command.is_empty() { Some(super::jvm::java_debug(&root, &cfg)?) } else { None };
        let adapter = if java.is_some() {
            None
        } else if cfg.adapter_command.is_empty() {
            Some(super::dap::adapter_for(&name)?)
        } else {
            Some(super::dap::Adapter { program: cfg.adapter_command[0].clone(), args: cfg.adapter_command[1..].to_vec(), tcp: false, kind: "custom" })
        };
        let kind = adapter.as_ref().map_or("java", |a| a.kind);
        if java.is_none() && kind != "kotlin" {
            dap_program(&mut cfg, &root, &name)?;
        }
        let (init_tx, init_rx) = std::sync::mpsc::channel::<()>();
        let init_tx = Mutex::new(Some(init_tx));
        let app2 = app.clone();
        let child = DapChild { app: app.clone(), sessions: sessions.clone(), seq: seq.clone(), parent: id, breakpoints: breakpoints.clone(), function_breakpoints: function_breakpoints.clone(), exception_filters: exception_filters.clone() };
        let on_event: std::sync::Arc<dyn Fn(serde_json::Value) + Send + Sync> = std::sync::Arc::new(move |msg: serde_json::Value| {
            if msg["event"] == "initialized"
                && let Some(tx) = init_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                    let _ = tx.send(());
                }
            if msg["event"] == "startDebugging" {
                let (c, body) = (child.clone(), msg["body"].clone());
                std::thread::spawn(move || dap_child(c, body));
                return;
            }
            app2.emit("dap-event", serde_json::json!({ "session": id, "event": msg["event"], "body": msg["body"] }));
        });
        let app3 = app.clone();
        let sessions2 = sessions.clone();
        let on_exit = move || {
            sessions2.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
            app3.emit("dap-event", serde_json::json!({ "session": id, "event": "adapterExited", "body": {} }));
        };
        let session = match (&java, adapter) {
            (Some(j), _) => super::dap::connect(j.port, on_event, on_exit)?,
            (None, Some(a)) => super::dap::spawn(a, &root, on_event, on_exit)?,
            (None, None) => return Err("no debug adapter".into()),
        };
        let t = std::time::Duration::from_secs(20);
        let caps = session.request("initialize", serde_json::json!({ "clientID": "cascade-ide", "clientName": "Cascade IDE", "adapterID": kind, "pathFormat": "path", "linesStartAt1": true, "columnsStartAt1": true, "supportsVariableType": true, "supportsVariablePaging": false, "supportsRunInTerminalRequest": true, "supportsStartDebuggingRequest": true, "supportsProgressReporting": false, "supportsInvalidatedEvent": true, "supportsMemoryReferences": true, "locale": "en" }), t)?;
        *session.capabilities.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = caps.clone();
        sessions.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, session.clone());
        let args = match &java {
            Some(j) => j.args.clone(),
            None => super::dap::launch_args(&cfg, kind, &root),
        };
        if let Some(j) = &java
            && !j.main_class.is_empty()
        {
            cfg.program = j.main_class.clone();
        }
        let request = if cfg.request == "attach" { "attach" } else { "launch" };
        let s2 = session.clone();
        let launch = std::thread::spawn(move || s2.request(request, args, std::time::Duration::from_secs(120)));
        let _ = init_rx.recv_timeout(std::time::Duration::from_secs(30));
        dap_configure(&session, &caps, &breakpoints, &function_breakpoints, &exception_filters);
        match launch.join() {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                session.kill();
                sessions.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
                return Err(e);
            }
            Err(_) => return Err("the debug adapter crashed".into()),
        }
        Ok(DapStarted { session: id, adapter: kind.into(), capabilities: caps, program: cfg.program })
    })
    .await
}

type DapSessions = std::sync::Arc<Mutex<HashMap<u32, std::sync::Arc<super::dap::Session>>>>;

fn dap_configure(
    session: &super::dap::Session,
    caps: &serde_json::Value,
    breakpoints: &[super::dap::SourceBreakpoints],
    function_breakpoints: &[serde_json::Value],
    exception_filters: &[String],
) {
    let t = std::time::Duration::from_secs(20);
    for b in breakpoints {
        let _ = session.request("setBreakpoints", serde_json::json!({ "source": { "path": b.path, "name": b.path.file_name().map(|n| n.to_string_lossy().into_owned()) }, "breakpoints": b.breakpoints, "sourceModified": false }), t);
    }
    if !function_breakpoints.is_empty() && caps["supportsFunctionBreakpoints"].as_bool() == Some(true) {
        let _ =
            session.request("setFunctionBreakpoints", serde_json::json!({ "breakpoints": function_breakpoints }), t);
    }
    if caps["exceptionBreakpointFilters"].is_array() {
        let _ = session.request("setExceptionBreakpoints", serde_json::json!({ "filters": exception_filters }), t);
    }
    if caps["supportsConfigurationDoneRequest"].as_bool() != Some(false) {
        let _ = session.request("configurationDone", serde_json::json!({}), t);
    }
}

#[derive(Clone)]
struct DapChild {
    app: AppHandle,
    sessions: DapSessions,
    seq: std::sync::Arc<std::sync::atomic::AtomicU32>,
    parent: u32,
    breakpoints: Vec<super::dap::SourceBreakpoints>,
    function_breakpoints: Vec<serde_json::Value>,
    exception_filters: Vec<String>,
}

fn dap_child(c: DapChild, body: serde_json::Value) {
    let Some(port) = body["port"].as_u64().and_then(|p| u16::try_from(p).ok()) else { return };
    let id = c.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let (init_tx, init_rx) = std::sync::mpsc::channel::<()>();
    let init_tx = Mutex::new(Some(init_tx));
    let app2 = c.app.clone();
    let nested = DapChild { parent: id, ..c.clone() };
    let on_event: std::sync::Arc<dyn Fn(serde_json::Value) + Send + Sync> =
        std::sync::Arc::new(move |msg: serde_json::Value| {
            if msg["event"] == "initialized"
                && let Some(tx) = init_tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
            {
                let _ = tx.send(());
            }
            if msg["event"] == "startDebugging" {
                let (n, b) = (nested.clone(), msg["body"].clone());
                std::thread::spawn(move || dap_child(n, b));
                return;
            }
            app2.emit("dap-event", serde_json::json!({ "session": id, "event": msg["event"], "body": msg["body"] }));
        });
    let (app3, sessions2) = (c.app.clone(), c.sessions.clone());
    let Ok(session) = super::dap::connect(port, on_event, move || {
        sessions2.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        app3.emit("dap-event", serde_json::json!({ "session": id, "event": "adapterExited", "body": {} }));
    }) else {
        return;
    };
    let t = std::time::Duration::from_secs(20);
    let Ok(caps) = session.request("initialize", serde_json::json!({ "clientID": "cascade-ide", "clientName": "Cascade IDE", "adapterID": "pwa-node", "pathFormat": "path", "linesStartAt1": true, "columnsStartAt1": true, "supportsVariableType": true, "supportsRunInTerminalRequest": true, "supportsStartDebuggingRequest": true, "supportsMemoryReferences": true, "locale": "en" }), t) else {
        session.kill();
        return;
    };
    *session.capabilities.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = caps.clone();
    c.sessions.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, session.clone());
    let name = body["configuration"]["name"].as_str().unwrap_or("child").to_string();
    c.app.emit("dap-child", serde_json::json!({ "session": id, "parent": c.parent, "adapter": "js-debug", "capabilities": caps, "name": name }));
    let request = if body["request"] == "attach" { "attach" } else { "launch" };
    let s2 = session.clone();
    let config = body["configuration"].clone();
    let launch = std::thread::spawn(move || s2.request(request, config, std::time::Duration::from_secs(120)));
    let _ = init_rx.recv_timeout(std::time::Duration::from_secs(30));
    dap_configure(&session, &caps, &c.breakpoints, &c.function_breakpoints, &c.exception_filters);
    if !matches!(launch.join(), Ok(Ok(_))) {
        session.kill();
        c.sessions.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
    }
}

pub async fn dap_request(
    features: State<'_, FeatureState>,
    session: u32,
    command: String,
    arguments: serde_json::Value,
) -> R<serde_json::Value> {
    let s = features
        .dap
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&session)
        .cloned()
        .ok_or("the debug session has ended")?;
    blocking(move || s.request(&command, arguments, std::time::Duration::from_secs(30))).await
}

pub async fn dap_stop(features: State<'_, FeatureState>, session: u32, terminate: bool) -> R<()> {
    let s = features.dap.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&session);
    if let Some(s) = s {
        blocking(move || {
            let _ = s.request(
                "disconnect",
                serde_json::json!({ "terminateDebuggee": terminate, "restart": false }),
                std::time::Duration::from_secs(3),
            );
            s.kill();
            Ok(())
        })
        .await?;
    }
    Ok(())
}

pub fn dap_processes() -> Vec<super::dap::Process> {
    super::dap::processes()
}

pub async fn tests_debug_config(state: State<'_, AppState>, target: testrun::Target) -> R<serde_json::Value> {
    let root = root(&state)?;
    blocking(move || {
        let plan = testrun::plan(&root, &target)?;
        let name = target.name.clone().unwrap_or_default();
        let file = target.file.clone().unwrap_or_default();
        let cwd = plan.cwd.to_string_lossy().into_owned();
        Ok(match plan.framework {
            testrun::Framework::Pytest => {
                let rel = Path::new(&file).strip_prefix(&plan.cwd).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or(file.clone());
                let id = if name.is_empty() { rel } else { format!("{rel}::{name}") };
                serde_json::json!({ "adapter": "python", "module": "pytest", "args": [id, "-q", "-p", "no:cacheprovider"], "cwd": cwd })
            }
            testrun::Framework::Unittest => serde_json::json!({ "adapter": "python", "module": "unittest", "args": plan.command.split_whitespace().skip(3).collect::<Vec<_>>(), "cwd": cwd }),
            testrun::Framework::Go => {
                let dir = Path::new(&file).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or(cwd.clone());
                let mut args = vec!["-test.v".to_string()];
                if !name.is_empty() {
                    args.push("-test.run".into());
                    args.push(format!("^{name}$"));
                }
                serde_json::json!({ "adapter": "go", "program": dir, "args": args, "cwd": cwd, "extra": { "mode": "test" } })
            }
            testrun::Framework::Cargo => {
                let mut cmd = std::process::Command::new("cargo");
                cmd.args(["test", "--no-run", "--message-format=json"]).current_dir(&plan.cwd);
                if let Some(t) = plan.command.split(" --test ").nth(1).and_then(|r| r.split_whitespace().next()) {
                    cmd.args(["--test", t.trim_matches('\'')]);
                }
                let out = cmd.output().map_err(|e| e.to_string())?;
                if !out.status.success() {
                    return Err(format!("cargo test --no-run failed:\n{}", String::from_utf8_lossy(&out.stderr).lines().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")));
                }
                let exe = String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter(|v| v["reason"] == "compiler-artifact" && v["profile"]["test"] == true).filter_map(|v| v["executable"].as_str().map(String::from)).next_back().ok_or("no test binary was built")?;
                let filter = plan.command.split(" -- ").nth(1).map(|r| r.replace(" --exact", "").trim().trim_matches('\'').to_string()).unwrap_or_default();
                let mut args: Vec<String> = Vec::new();
                if !filter.is_empty() {
                    args.push(filter);
                    if plan.command.contains("--exact") {
                        args.push("--exact".into());
                    }
                }
                args.push("--nocapture".into());
                serde_json::json!({ "adapter": "lldb", "program": exe, "args": args, "cwd": cwd })
            }
            testrun::Framework::Dotnet => serde_json::json!({ "adapter": "csharp", "program": "dotnet", "args": ["test", "--filter", format!("FullyQualifiedName~{name}")], "cwd": cwd }),
            _ => return Err("debugging tests is available for pytest, unittest, Go, Rust and .NET".into()),
        })
    })
    .await
}

#[derive(Serialize)]
pub struct ProfilerTool {
    id: &'static str,
    label: &'static str,
    available: bool,
}

pub fn profile_tools() -> Vec<ProfilerTool> {
    super::profile::tools().into_iter().map(|(id, label, available)| ProfilerTool { id, label, available }).collect()
}

pub fn profile_start(
    app: AppHandle,
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    request: super::profile::Request,
) -> R<u32> {
    let root = root(&state)?;
    let plan = super::profile::plan(&request, &root)?;
    let id = crate::ipc::start_job_with(
        &app,
        &state,
        plan.command.clone(),
        &format!("Profile · {}", plan.tool),
        &root,
        None,
        None,
    );
    features.profiles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, plan);
    Ok(id)
}

pub async fn profile_result(
    state: State<'_, AppState>,
    features: State<'_, FeatureState>,
    id: u32,
) -> R<(super::profile::Profile, String)> {
    let root = root(&state)?;
    let plan = features
        .profiles
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&id)
        .ok_or("unknown profiling run")?;
    blocking(move || {
        let p = super::profile::result(&plan)?;
        let saved = super::profile::save_snapshot(&root, &p)?;
        Ok((p, saved.to_string_lossy().into_owned()))
    })
    .await
}

pub fn profile_snapshots(state: State<'_, AppState>) -> R<Vec<String>> {
    let dir = super::profile::snapshots_dir(&root(&state)?);
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    v.sort();
    v.reverse();
    Ok(v)
}

fn load_profile(root: &Path, path: &str) -> R<super::profile::Profile> {
    let p = Path::new(path).canonicalize().map_err(|e| e.to_string())?;
    if !p.starts_with(super::profile::snapshots_dir(root).canonicalize().map_err(|e| e.to_string())?) {
        return Err("not a profiling snapshot".into());
    }
    serde_json::from_str(&std::fs::read_to_string(p).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

pub fn profile_load(state: State<'_, AppState>, path: String) -> R<super::profile::Profile> {
    load_profile(&root(&state)?, &path)
}

pub fn profile_compare(state: State<'_, AppState>, a: String, b: String) -> R<Vec<super::profile::Delta>> {
    let root = root(&state)?;
    Ok(super::profile::compare(&load_profile(&root, &a)?, &load_profile(&root, &b)?))
}

#[derive(Serialize)]
pub struct MoveResult {
    moved: Vec<(String, String)>,
    changed: Vec<String>,
}

pub async fn refactor_move(
    state: State<'_, AppState>,
    from: String,
    to: String,
    buffers: HashMap<String, String>,
) -> R<MoveResult> {
    let root = root(&state)?;
    let croot = root.canonicalize().map_err(|e| e.to_string())?;
    let from_p = PathBuf::from(&from).canonicalize().map_err(|e| format!("{from}: {e}"))?;
    let to_p = PathBuf::from(&to);
    let to_parent = to_p.parent().ok_or("invalid target")?;
    std::fs::create_dir_all(to_parent).map_err(|e| e.to_string())?;
    let to_p = to_parent.canonicalize().map_err(|e| e.to_string())?.join(to_p.file_name().ok_or("invalid target")?);
    if !from_p.starts_with(&croot) || !to_p.starts_with(&croot) || from_p == croot {
        return Err("both paths must be inside the project".into());
    }
    if to_p.exists() {
        return Err(format!("{} already exists", to_p.display()));
    }
    if to_p.starts_with(&from_p) {
        return Err("cannot move a folder into itself".into());
    }
    let state_root = croot.clone();
    let plan = blocking(move || {
        let files = project_sources(
            &state_root,
            &self::buffers(
                buffers
                    .into_iter()
                    .map(|(k, v)| {
                        (PathBuf::from(&k).canonicalize().map(|p| p.to_string_lossy().into_owned()).unwrap_or(k), v)
                    })
                    .collect(),
            ),
        );
        let m = super::moves::Mover::new(&state_root, &from_p, &to_p, &files);
        let plan = m.plan(&files);
        std::fs::rename(&from_p, &to_p).map_err(|e| format!("move failed: {e}"))?;
        let mut moved = Vec::new();
        let mut changed = Vec::new();
        for (p, text) in &plan {
            let old = std::fs::read_to_string(p).ok();
            if old.as_deref() != Some(text.as_str()) {
                std::fs::write(p, text).map_err(|e| format!("{}: {e}", p.display()))?;
                changed.push(p.to_string_lossy().into_owned());
            }
        }
        if to_p.is_dir() {
            for e in crate::walkdir::WalkDir::new(&to_p).into_iter().flatten().filter(|e| e.file_type().is_file()) {
                let n = e.path().to_path_buf();
                let o = from_p.join(n.strip_prefix(&to_p).unwrap_or(&n));
                moved.push((o.to_string_lossy().into_owned(), n.to_string_lossy().into_owned()));
            }
        } else {
            moved.push((from_p.to_string_lossy().into_owned(), to_p.to_string_lossy().into_owned()));
        }
        Ok(MoveResult { moved, changed })
    })
    .await?;
    Ok(plan)
}

pub fn editorconfig_props(path: String) -> HashMap<String, String> {
    super::editorconfig::props(Path::new(&path))
}

#[derive(Serialize)]
pub struct SemOut {
    start: usize,
    end: usize,
    kind: &'static str,
}

pub fn semantic_tokens(state: State<'_, AppState>, path: String, text: String, from: usize, to: usize) -> Vec<SemOut> {
    let Some((_, a)) = crate::ipc::analysis_for(&state, &path, &text) else { return Vec::new() };
    super::semantic::tokens(&text, &a, utf16_to_byte(&text, from), utf16_to_byte(&text, to))
        .into_iter()
        .map(|t| SemOut { start: byte_to_utf16(&text, t.start), end: byte_to_utf16(&text, t.end), kind: t.kind })
        .collect()
}

pub async fn project_modules(state: State<'_, AppState>) -> R<Vec<super::project::Module>> {
    let root = root(&state)?;
    blocking(move || Ok(super::project::modules(&root))).await
}

pub async fn project_sdks() -> R<Vec<super::project::Sdk>> {
    blocking(|| Ok(super::project::sdks())).await
}

pub async fn python_interpreters(state: State<'_, AppState>) -> R<Vec<super::project::Interpreter>> {
    let root = root(&state)?;
    blocking(move || Ok(super::project::python_interpreters(&root))).await
}

pub fn package_managers(state: State<'_, AppState>) -> R<Vec<&'static str>> {
    Ok(super::project::managers(&root(&state)?))
}

pub fn package_run(
    app: AppHandle,
    state: State<'_, AppState>,
    manager: String,
    action: String,
    name: String,
    dev: bool,
) -> R<u32> {
    let root = root(&state)?;
    let s = crate::ipc::current_settings(&state);
    let py = if s.python_interpreter.is_empty() {
        super::testrun::venv_python(&root).unwrap_or_else(|| "python3".into())
    } else {
        s.python_interpreter.clone()
    };
    let cmd = super::project::package_command(&manager, &action, &name, dev, &py)?;
    Ok(crate::ipc::start_job_with(&app, &state, cmd, &format!("{manager} {action}"), &root, None, None))
}

#[derive(Serialize)]
pub struct FrameworkRun {
    name: String,
    command: String,
    url: Option<String>,
}

pub fn framework_runs(state: State<'_, AppState>) -> R<Vec<FrameworkRun>> {
    let root = root(&state)?;
    let s = crate::ipc::current_settings(&state);
    let py = if s.python_interpreter.is_empty() {
        super::testrun::venv_python(&root).unwrap_or_else(|| "python3".into())
    } else {
        s.python_interpreter.clone()
    };
    let q = super::toolsets::quote(&py);
    let mut out = Vec::new();
    if root.join("manage.py").exists() {
        out.push(FrameworkRun {
            name: "Django: runserver".into(),
            command: format!("{q} manage.py runserver"),
            url: Some("http://127.0.0.1:8000".into()),
        });
        out.push(FrameworkRun { name: "Django: migrate".into(), command: format!("{q} manage.py migrate"), url: None });
        out.push(FrameworkRun { name: "Django: shell".into(), command: format!("{q} manage.py shell"), url: None });
    }
    let py_files: Vec<PathBuf> = crate::walkdir::WalkDir::new(&root)
        .max_depth(3)
        .into_iter()
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some(".venv" | "venv" | "node_modules" | ".git")))
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "py"))
        .map(|e| e.into_path())
        .take(400)
        .collect();
    let fastapi = regex::Regex::new(r"(?m)^(\w+)\s*=\s*FastAPI\(").unwrap();
    let flask = regex::Regex::new(r"(?m)^(\w+)\s*=\s*Flask\(").unwrap();
    for f in &py_files {
        let t = std::fs::read_to_string(f).unwrap_or_default();
        let module = f
            .strip_prefix(&root)
            .map(|p| p.with_extension("").to_string_lossy().replace(['/', '\\'], "."))
            .unwrap_or_default();
        if let Some(c) = fastapi.captures(&t) {
            out.push(FrameworkRun {
                name: format!("FastAPI: {module}"),
                command: format!("{q} -m uvicorn {module}:{} --reload", &c[1]),
                url: Some("http://127.0.0.1:8000/docs".into()),
            });
        }
        if let Some(c) = flask.captures(&t) {
            out.push(FrameworkRun {
                name: format!("Flask: {module}"),
                command: format!("{q} -m flask --app {module}:{} run --debug", &c[1]),
                url: Some("http://127.0.0.1:5000".into()),
            });
        }
        if t.contains("import streamlit") {
            out.push(FrameworkRun {
                name: format!("Streamlit: {module}"),
                command: format!("{q} -m streamlit run {}", super::toolsets::quote(&f.to_string_lossy())),
                url: Some("http://localhost:8501".into()),
            });
        }
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(
        &std::fs::read_to_string(root.join("package.json")).unwrap_or_default(),
    ) {
        let pm = super::project::managers(&root)
            .into_iter()
            .find(|m| matches!(*m, "npm" | "pnpm" | "yarn" | "bun"))
            .unwrap_or("npm");
        for (k, _) in v["scripts"].as_object().into_iter().flatten() {
            let url = match k.as_str() {
                "dev" | "start" | "serve" | "preview" => Some(
                    if v["devDependencies"]["vite"].is_string() || v["dependencies"]["vite"].is_string() {
                        "http://localhost:5173"
                    } else {
                        "http://localhost:3000"
                    }
                    .to_string(),
                ),
                _ => None,
            };
            out.push(FrameworkRun {
                name: format!("{pm}: {k}"),
                command: format!("{pm} run {}", super::toolsets::quote(k)),
                url,
            });
        }
    }
    if root.join("docker-compose.yml").exists()
        || root.join("compose.yaml").exists()
        || root.join("docker-compose.yaml").exists()
    {
        out.push(FrameworkRun { name: "Docker Compose: up".into(), command: "docker compose up".into(), url: None });
    }
    if root.join("Dockerfile").exists() {
        let tag = root
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "-"))
            .unwrap_or_else(|| "app".into());
        out.push(FrameworkRun {
            name: "Docker: build and run".into(),
            command: format!("docker build -t {tag} . && docker run --rm -it {tag}"),
            url: None,
        });
    }
    Ok(out)
}

#[derive(Serialize)]
pub struct StructuralHit {
    path: String,
    line: usize,
    col: usize,
    start: usize,
    end: usize,
    text: String,
    replacement: Option<String>,
    vars: Vec<(String, String)>,
}

#[allow(clippy::too_many_arguments)]
fn structural_scan(
    root: Option<PathBuf>,
    path: Option<String>,
    language: String,
    pattern: &str,
    constraints: &HashMap<String, super::structural::Constraint>,
    template: Option<&str>,
    buffers: HashMap<String, String>,
) -> R<Vec<(PathBuf, String, Vec<super::structural::Found>)>> {
    let l = lang::by_id(&language).ok_or_else(|| format!("unknown language `{language}`"))?;
    let fam = super::syntax::family(&l.id);
    let buffers = self::buffers(buffers);
    let files: Vec<(PathBuf, &'static Language, String)> = match path {
        Some(p) => {
            let pb = PathBuf::from(&p);
            let t = buffers
                .get(&pb)
                .cloned()
                .map(Ok)
                .unwrap_or_else(|| std::fs::read_to_string(&pb).map_err(|e| e.to_string()))?;
            vec![(pb, l, t)]
        }
        None => project_sources(&root.ok_or("open a folder first")?, &buffers)
            .into_iter()
            .filter(|(_, pl, _)| {
                pl.id == l.id || super::syntax::family(&pl.id) == fam && fam != super::syntax::Family::Other
            })
            .collect(),
    };
    let _ = template;
    let mut out = Vec::new();
    for (p, pl, t) in files {
        let hits = super::structural::search(pl, &t, pattern, constraints)?;
        if !hits.is_empty() {
            out.push((p, t, hits));
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub async fn structural_search(
    state: State<'_, AppState>,
    pattern: String,
    language: String,
    constraints: HashMap<String, super::structural::Constraint>,
    path: Option<String>,
    template: Option<String>,
    buffers: HashMap<String, String>,
) -> R<Vec<StructuralHit>> {
    let root = project_root(&state);
    blocking(move || {
        let found = structural_scan(root, path, language, &pattern, &constraints, template.as_deref(), buffers)?;
        let mut out = Vec::new();
        for (p, t, hits) in found {
            for h in hits.into_iter().take(2000) {
                let line = t[..h.start].matches('\n').count() + 1;
                let col = h.start - t[..h.start].rfind('\n').map_or(0, |i| i + 1) + 1;
                out.push(StructuralHit {
                    path: p.to_string_lossy().into_owned(),
                    line,
                    col,
                    start: byte_to_utf16(&t, h.start),
                    end: byte_to_utf16(&t, h.end),
                    text: t[h.start..h.end].chars().take(300).collect(),
                    replacement: template.as_deref().map(|tpl| super::structural::render(tpl, &h.vars)),
                    vars: h.vars,
                });
            }
        }
        Ok(out)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn structural_replace(
    state: State<'_, AppState>,
    pattern: String,
    language: String,
    constraints: HashMap<String, super::structural::Constraint>,
    path: Option<String>,
    template: String,
    buffers: HashMap<String, String>,
) -> R<Vec<FileChange>> {
    let root = project_root(&state);
    blocking(move || {
        let found = structural_scan(root, path, language, &pattern, &constraints, Some(&template), buffers)?;
        Ok(found
            .into_iter()
            .map(|(p, t, hits)| {
                let edits: Vec<refactor::Edit> = hits
                    .iter()
                    .map(|h| refactor::Edit {
                        start: h.start,
                        end: h.end,
                        text: super::structural::render(&template, &h.vars),
                    })
                    .collect();
                let nt = refactor::apply(&t, &edits);
                FileChange {
                    path: p.to_string_lossy().into_owned(),
                    edits: edits
                        .into_iter()
                        .map(|e| EditOut {
                            start: byte_to_utf16(&t, e.start),
                            end: byte_to_utf16(&t, e.end),
                            text: e.text,
                        })
                        .collect(),
                    text: nt,
                }
            })
            .collect())
    })
    .await
}

pub fn refactor_inline_method(path: String, language: Option<String>, text: String, offset: usize) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    Ok(out(&text, super::refactor_members::inline_method(l, &text, utf16_to_byte(&text, offset))?))
}

pub fn refactor_visibility(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    to: String,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    Ok(out(&text, super::refactor_members::change_visibility(l, &text, utf16_to_byte(&text, offset), &to)?))
}

pub fn refactor_return_type(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    ty: String,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    Ok(out(&text, super::refactor_members::change_return_type(l, &text, utf16_to_byte(&text, offset), &ty)?))
}

pub fn refactor_class_members(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
) -> R<(String, Vec<String>)> {
    let l = self::language(&path, language)?;
    let c = super::refactor_members::class_at(l, &text, utf16_to_byte(&text, offset))?;
    Ok((c.name, c.methods.into_iter().map(|m| m.0).collect()))
}

#[derive(Serialize)]
pub struct ExtractTypeOut {
    current: RefactorOut,
    new_file: Option<(String, String)>,
}

#[allow(clippy::too_many_arguments)]
pub fn refactor_extract_type(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    name: String,
    methods: Vec<String>,
    superclass: bool,
) -> R<ExtractTypeOut> {
    let l = self::language(&path, language)?;
    let (r, file) = super::refactor_members::extract_interface(
        l,
        &text,
        utf16_to_byte(&text, offset),
        &name,
        &methods,
        superclass,
    )?;
    let new_file = (!file.is_empty()).then(|| {
        let p = Path::new(&path);
        let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let target = p.with_file_name(format!("{name}.{ext}"));
        let pkg = regex::Regex::new(r"(?m)^\s*(package\s+[\w.]+;?|namespace\s+[\w.]+;?)")
            .ok()
            .and_then(|re| re.find(&text).map(|m| m.as_str().trim().to_string()));
        let body = match pkg {
            Some(p) => format!("{p}\n\n{file}"),
            None => file,
        };
        (target.to_string_lossy().into_owned(), body)
    });
    if let Some((p, _)) = &new_file
        && Path::new(p).exists()
    {
        return Err(format!("{p} already exists"));
    }
    Ok(ExtractTypeOut { current: out(&text, r), new_file })
}

#[derive(Serialize)]
pub struct MoveMembersOut {
    source: RefactorOut,
    target: Option<FileChange>,
}

#[allow(clippy::too_many_arguments)]
pub fn refactor_move_members(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    methods: Vec<String>,
    target_path: String,
    target_text: Option<String>,
    target_line: u32,
) -> R<MoveMembersOut> {
    let l = self::language(&path, language)?;
    let same = Path::new(&target_path) == Path::new(&path);
    let ttext = match (same, target_text) {
        (true, _) => text.clone(),
        (false, Some(t)) => t,
        (false, None) => std::fs::read_to_string(&target_path).map_err(|e| e.to_string())?,
    };
    let d = refactor::Doc::new(l, &ttext);
    let toff = d.line_start(target_line.max(1) as usize) + 1;
    let (a, b) = super::refactor_members::move_members(l, &text, utf16_to_byte(&text, offset), &methods, &ttext, toff)?;
    if same {
        let mut all = a;
        all.extend(b);
        return Ok(MoveMembersOut {
            source: out(&text, Refactoring { edits: all, cursor: None, warnings: Vec::new() }),
            target: None,
        });
    }
    let new_t = refactor::apply(&ttext, &b);
    let target = FileChange {
        path: target_path,
        edits: b
            .into_iter()
            .map(|e| EditOut { start: byte_to_utf16(&ttext, e.start), end: byte_to_utf16(&ttext, e.end), text: e.text })
            .collect(),
        text: new_t,
    };
    Ok(MoveMembersOut {
        source: out(&text, Refactoring { edits: a, cursor: None, warnings: Vec::new() }),
        target: Some(target),
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn refactor_parameter_object(
    state: State<'_, AppState>,
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    class_name: String,
    params: Vec<String>,
    buffers: HashMap<String, String>,
) -> R<MultiRefactor> {
    let l = self::language(&path, language)?;
    let root = project_root(&state);
    blocking(move || {
        let (ctor, spec, r, s) = super::refactor_members::introduce_parameter_object(
            l,
            &text,
            utf16_to_byte(&text, offset),
            &class_name,
            &params,
        )?;
        let calls =
            super::refactor_members::object_calls(l, &text, &s.name, &s.old, &spec, &ctor, &params, Some(s.name_pos));
        let edits = super::signature::merge(r.edits, calls);
        let mut others = Vec::new();
        if let Some(root) = root {
            let fam = super::syntax::family(&l.id);
            for (p, pl, t) in project_sources(&root, &self::buffers(buffers)) {
                if p == Path::new(&path) || super::syntax::family(&pl.id) != fam || !t.contains(&s.name) {
                    continue;
                }
                let e = super::refactor_members::object_calls(pl, &t, &s.name, &s.old, &spec, &ctor, &params, None);
                if !e.is_empty() {
                    let nt = refactor::apply(&t, &e);
                    others.push(FileChange {
                        path: p.to_string_lossy().into_owned(),
                        edits: e
                            .into_iter()
                            .map(|x| EditOut {
                                start: byte_to_utf16(&t, x.start),
                                end: byte_to_utf16(&t, x.end),
                                text: x.text,
                            })
                            .collect(),
                        text: nt,
                    });
                }
            }
        }
        Ok(MultiRefactor {
            current: out(
                &text,
                Refactoring {
                    edits,
                    cursor: None,
                    warnings: vec![format!("callers now build {class_name}; check imports in other files")],
                },
            ),
            others,
        })
    })
    .await
}

pub fn refactor_convert_lambda(path: String, language: Option<String>, text: String, offset: usize) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    Ok(out(&text, super::refactor_members::convert_lambda(l, &text, utf16_to_byte(&text, offset))?))
}

pub fn refactor_extract_field(
    path: String,
    language: Option<String>,
    text: String,
    start: usize,
    end: usize,
    name: String,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    Ok(out(
        &text,
        super::refactor_members::extract_field(
            l,
            &text,
            utf16_to_byte(&text, start),
            utf16_to_byte(&text, end),
            &name,
        )?,
    ))
}

fn inside(root: &Path, p: &Path) -> R<PathBuf> {
    let c = p.canonicalize().map_err(|e| format!("{}: {e}", p.display()))?;
    if c.starts_with(root.canonicalize().map_err(|e| e.to_string())?) {
        Ok(c)
    } else {
        Err(format!("{} is outside the project", p.display()))
    }
}

fn crate_dir(root: &Path, path: Option<&str>) -> PathBuf {
    let mut d = path.map(|p| Path::new(p).parent().unwrap_or(root).to_path_buf()).unwrap_or_else(|| root.to_path_buf());
    loop {
        if d.join("Cargo.toml").exists() || !d.starts_with(root) || d == root {
            return if d.starts_with(root) { d } else { root.to_path_buf() };
        }
        match d.parent() {
            Some(p) => d = p.to_path_buf(),
            None => return root.to_path_buf(),
        }
    }
}

#[derive(Serialize)]
pub struct RustFeatures {
    dir: String,
    features: Vec<String>,
    item: Option<String>,
}

pub fn rust_features(state: State<'_, AppState>, path: Option<String>) -> R<RustFeatures> {
    let root = root(&state)?;
    let dir = crate_dir(&root, path.as_deref());
    let item = path.as_deref().and_then(|p| super::moves::rust_mod_path(&dir, Path::new(p))).filter(|s| !s.is_empty());
    Ok(RustFeatures { dir: dir.to_string_lossy().into_owned(), features: super::extras::cargo_features(&dir), item })
}

#[allow(clippy::too_many_arguments)]
pub fn rust_run(
    app: AppHandle,
    state: State<'_, AppState>,
    action: String,
    features: Vec<String>,
    all: bool,
    no_default: bool,
    item: Option<String>,
    path: Option<String>,
) -> R<u32> {
    let root = root(&state)?;
    let dir = crate_dir(&root, path.as_deref());
    let cmd = super::extras::rust_command(&action, &features, all, no_default, item.as_deref())?;
    Ok(crate::ipc::start_job_with(&app, &state, cmd, &format!("cargo {action}"), &dir, None, None))
}

pub fn sanitizer_run(app: AppHandle, state: State<'_, AppState>, kind: String, action: String) -> R<u32> {
    let root = root(&state)?;
    let (cmd, env) = super::extras::sanitizer_command(&root, &kind, &action)?;
    Ok(crate::ipc::start_job_env(&app, &state, cmd, &format!("{kind} sanitizer"), &root, None, None, &env))
}

pub async fn deps_unused(state: State<'_, AppState>) -> R<Vec<super::extras::UnusedDep>> {
    let root = root(&state)?;
    blocking(move || Ok(super::extras::unused_dependencies(&root))).await
}

pub fn deps_remove(app: AppHandle, state: State<'_, AppState>, manifest: String, name: String) -> R<u32> {
    let root = root(&state)?;
    let m = inside(&root, Path::new(&manifest))?;
    let cmd = super::extras::remove_dependency_command(&m, &name)?;
    Ok(crate::ipc::start_job_with(
        &app,
        &state,
        cmd,
        &format!("remove {name}"),
        m.parent().unwrap_or(&root),
        None,
        None,
    ))
}

pub async fn ssh_keys() -> R<Vec<super::extras::SshKey>> {
    blocking(|| Ok(super::extras::ssh_keys())).await
}

pub fn ssh_public_key(name: String) -> R<String> {
    super::extras::ssh_public_key(&name)
}

pub fn ssh_keygen_command(name: String, kind: String, comment: String) -> R<String> {
    super::extras::ssh_keygen_command(&name, &kind, &comment)
}

#[derive(Serialize)]
pub struct Notebook {
    cells: Vec<super::extras::Cell>,
    language: String,
}

pub fn notebook_open(path: String) -> R<Notebook> {
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    let (cells, language) = super::extras::notebook_read(&text)?;
    Ok(Notebook { cells, language })
}

pub fn notebook_save(state: State<'_, AppState>, path: String, cells: Vec<super::extras::Cell>) -> R<()> {
    let root = root(&state)?;
    let p = PathBuf::from(&path);
    let parent = inside(&root, p.parent().ok_or("invalid path")?)?;
    let original = std::fs::read_to_string(&p).unwrap_or_default();
    let text = super::extras::notebook_write(&original, &cells)?;
    std::fs::write(parent.join(p.file_name().ok_or("invalid path")?), text).map_err(|e| e.to_string())
}

pub async fn notebook_run(
    state: State<'_, AppState>,
    path: String,
    sources: Vec<String>,
) -> R<Vec<super::extras::CellResult>> {
    let root = root(&state)?;
    let s = crate::ipc::current_settings(&state);
    let py = if s.python_interpreter.is_empty() {
        super::testrun::venv_python(&root).unwrap_or_else(|| "python3".into())
    } else {
        s.python_interpreter.clone()
    };
    let cwd = Path::new(&path).parent().filter(|p| p.starts_with(&root)).map(Path::to_path_buf).unwrap_or(root);
    blocking(move || super::extras::notebook_run(&py, &cwd, &sources)).await
}

pub fn diff_merge3(base: String, ours: String, theirs: String) -> super::diff::Merged {
    super::diff::merge3(&base, &ours, &theirs, "ours", "theirs")
}

#[derive(Serialize)]
pub struct MethodRow {
    class: String,
    relation: String,
    depth: u32,
    defines: bool,
    path: Option<PathBuf>,
    line: u32,
    col: u32,
}

#[derive(Serialize)]
pub struct MethodsOut {
    method: String,
    class: String,
    rows: Vec<MethodRow>,
}

pub async fn hierarchy_methods(
    state: State<'_, AppState>,
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    buffers: HashMap<String, String>,
) -> R<MethodsOut> {
    let root = root(&state)?;
    let l = self::language(&path, language)?;
    let off = utf16_to_byte(&text, offset);
    let (method, _) = super::hierarchy::function_at(l, &text, off).ok_or("put the cursor inside a method")?;
    let (class, _, _) =
        super::hierarchy::type_at(l, &text, off).ok_or("the method is not inside a class, trait or impl")?;
    let files_of = |name: &str| -> Vec<(PathBuf, String)> {
        let mut v: Vec<(PathBuf, String)> = defs(&state, name, TYPE_KINDS)
            .into_iter()
            .filter_map(|d| std::fs::read_to_string(&d.path).ok().map(|t| (d.path, t)))
            .collect();
        if text.contains(name) {
            v.push((PathBuf::from(&path), text.clone()));
        }
        v.dedup_by(|a, b| a.0 == b.0);
        v
    };
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut level = vec![class.clone()];
    seen.insert(class.clone());
    for depth in 1..=6u32 {
        let mut next = Vec::new();
        for n in &level {
            for (p, t) in files_of(n) {
                if let Some(pl) = lang::for_path(&p) {
                    for sup in super::hierarchy::supertypes_in(pl, &t, n) {
                        if seen.insert(sup.clone()) {
                            next.push(sup);
                        }
                    }
                }
            }
        }
        for sup in &next {
            let mut row = MethodRow {
                class: sup.clone(),
                relation: "super".into(),
                depth,
                defines: false,
                path: None,
                line: 0,
                col: 0,
            };
            for (p, t) in files_of(sup) {
                if let Some(pl) = lang::for_path(&p) {
                    if let Some((line, col)) = super::hierarchy::method_in_type(pl, &t, sup, &method) {
                        row = MethodRow { defines: true, path: Some(p), line, col, ..row };
                        break;
                    }
                    if row.path.is_none() {
                        row.path = Some(p);
                    }
                }
            }
            rows.push(row);
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    let mut b = self::buffers(buffers);
    b.insert(PathBuf::from(&path), text.clone());
    let (m2, c2) = (method.clone(), class.clone());
    let subs = blocking(move || {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::from([c2.clone()]);
        let mut level = vec![c2];
        for depth in 1..=3u32 {
            let mut next = Vec::new();
            for n in &level {
                for t in scan_project(&root, b.clone(), n.clone(), super::hierarchy::subtypes_in) {
                    if seen.insert(t.name.clone()) {
                        let src = b
                            .get(&t.path)
                            .cloned()
                            .or_else(|| std::fs::read_to_string(&t.path).ok())
                            .unwrap_or_default();
                        let found = lang::for_path(&t.path)
                            .and_then(|pl| super::hierarchy::method_in_type(pl, &src, &t.name, &m2));
                        out.push(MethodRow {
                            class: t.name.clone(),
                            relation: "sub".into(),
                            depth,
                            defines: found.is_some(),
                            line: found.map_or(t.line, |f| f.0),
                            col: found.map_or(t.col, |f| f.1),
                            path: Some(t.path),
                        });
                        next.push(t.name);
                    }
                }
            }
            if next.is_empty() || out.len() > 60 {
                break;
            }
            level = next;
        }
        Ok(out)
    })
    .await?;
    rows.extend(subs);
    Ok(MethodsOut { method, class, rows })
}

#[derive(Serialize)]
pub struct DelegateOut {
    current: RefactorOut,
    new_file: Option<(String, String)>,
}

#[allow(clippy::too_many_arguments)]
pub fn refactor_extract_delegate(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    delegate: String,
    field: String,
    methods: Vec<String>,
) -> R<DelegateOut> {
    let l = self::language(&path, language)?;
    if !delegate.chars().all(|c| c.is_alphanumeric() || c == '_')
        || !field.chars().all(|c| c.is_alphanumeric() || c == '_')
        || delegate.is_empty()
        || field.is_empty()
    {
        return Err("names must be identifiers".into());
    }
    let (r, cls) = super::refactor_delegation::extract_delegate(
        l,
        &text,
        utf16_to_byte(&text, offset),
        &delegate,
        &field,
        &methods,
    )?;
    let new_file = (!cls.is_empty()).then(|| {
        let ext = Path::new(&path).extension().and_then(|e| e.to_str()).unwrap_or("java");
        let p = Path::new(&path).with_file_name(format!("{delegate}.{ext}"));
        let pkg = text
            .lines()
            .find(|l| l.trim_start().starts_with("package ") || l.trim_start().starts_with("namespace "))
            .map(|l| format!("{}\n\n", l.trim()))
            .unwrap_or_default();
        (p.to_string_lossy().into_owned(), format!("{pkg}{cls}"))
    });
    Ok(DelegateOut { current: out(&text, r), new_file })
}

pub fn refactor_superclass(path: String, language: Option<String>, text: String, offset: usize) -> R<String> {
    let l = self::language(&path, language)?;
    Ok(super::refactor_delegation::superclass_of(l, &text, utf16_to_byte(&text, offset))?.0)
}

#[allow(clippy::too_many_arguments)]
pub fn refactor_replace_inheritance(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    super_path: String,
    super_text: Option<String>,
    field: String,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    if field.is_empty() || !field.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err("the field name must be an identifier".into());
    }
    let st = match super_text {
        Some(t) => t,
        None => std::fs::read_to_string(&super_path).map_err(|e| format!("{super_path}: {e}"))?,
    };
    let sl = lang::for_path(Path::new(&super_path)).unwrap_or(l);
    Ok(out(
        &text,
        super::refactor_delegation::replace_inheritance(l, &text, utf16_to_byte(&text, offset), sl, &st, &field)?,
    ))
}

pub fn refactor_type_migration(
    path: String,
    language: Option<String>,
    text: String,
    offset: usize,
    new_type: String,
) -> R<RefactorOut> {
    let l = self::language(&path, language)?;
    if new_type.trim().is_empty() || new_type.contains(['\n', ';', '{', '}']) {
        return Err("enter a type".into());
    }
    Ok(out(&text, super::refactor_delegation::type_migration(l, &text, utf16_to_byte(&text, offset), new_type.trim())?))
}

pub async fn generated_files(state: State<'_, AppState>, path: String) -> R<Vec<PathBuf>> {
    let root = root(&state)?;
    blocking(move || Ok(super::extras::generated_for(&root, Path::new(&path)))).await
}

pub fn credential_list() -> Vec<super::credentials::Entry> {
    super::credentials::list()
}

pub async fn credential_set(name: String, kind: String, secret: String) -> R<()> {
    blocking(move || super::credentials::set(&name, &kind, &secret)).await
}

pub async fn credential_delete(name: String) -> R<()> {
    blocking(move || super::credentials::delete(&name)).await
}

#[derive(Serialize)]
pub struct ForgeInfo {
    remote: super::forge::Remote,
    branch: String,
    signed_in: bool,
}

pub async fn forge_info(state: State<'_, AppState>) -> R<ForgeInfo> {
    let root = root(&state)?;
    blocking(move || {
        let remote = super::forge::remote(&root)?;
        let branch = super::forge::current_branch(&root).unwrap_or_default();
        let signed_in = super::credentials::get(&format!("forge:{}", remote.host)).is_some();
        Ok(ForgeInfo { remote, branch, signed_in })
    })
    .await
}

pub async fn forge_sign_in(state: State<'_, AppState>, host: Option<String>, kind: String, token: String) -> R<()> {
    let host = match host.filter(|h| !h.is_empty()) {
        Some(h) => h,
        None => super::forge::remote(&root(&state)?)?.host,
    };
    if !host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
        || !matches!(kind.as_str(), "github" | "gitlab" | "gitea" | "bitbucket")
    {
        return Err("invalid host or hosting type".into());
    }
    blocking(move || {
        if token.is_empty() {
            super::credentials::delete(&format!("forge:{host}"))
        } else {
            super::credentials::set(&format!("forge:{host}"), &kind, token.trim())
        }
    })
    .await
}

pub async fn forge_call(state: State<'_, AppState>, action: String, args: serde_json::Value) -> R<serde_json::Value> {
    use serde_json::json;
    let root = root(&state)?;
    blocking(move || {
        let c = super::forge::Client::new(super::forge::remote(&root)?);
        let n = || args["number"].as_u64().ok_or_else(|| "missing number".to_string());
        let st = |k: &str| args[k].as_str().unwrap_or("").to_string();
        let git = |a: &[&str]| -> R<String> {
            let o = ::git::cli::run(&root, a.iter().map(|x| x.to_string()).collect(), &[]);
            if o.success() { Ok(o.text().trim().to_string()) } else { Err(o.error()) }
        };
        let j = |v: Result<serde_json::Value, serde_json::Error>| v.map_err(|e| e.to_string());
        match action.as_str() {
            "pulls" => j(serde_json::to_value(c.pulls(&st("state"))?)),
            "pull" => {
                let (p, comments, files) = c.pull(n()?)?;
                Ok(json!({ "pull": p, "comments": comments, "files": files }))
            }
            "create_pull" => {
                let source = if st("source").is_empty() { super::forge::current_branch(&root)? } else { st("source") };
                super::vcs::check_branch(&source)?;
                let remote_name = if git(&["remote"])?.lines().any(|l| l == "origin") {
                    "origin".to_string()
                } else {
                    git(&["remote"])?.lines().next().unwrap_or("origin").to_string()
                };
                git(&["push", "-u", &remote_name, &source])?;
                let target = if st("target").is_empty() { c.default_branch()? } else { st("target") };
                j(serde_json::to_value(c.create_pull(
                    &st("title"),
                    &st("body"),
                    &source,
                    &target,
                    args["draft"].as_bool().unwrap_or(false),
                )?))
            }
            "merge" => c.merge_pull(n()?, &st("method")).map(|_| json!(true)),
            "approve" => c.approve(n()?).map(|_| json!(true)),
            "comment" => c.comment(n()?, args["pull"].as_bool().unwrap_or(false), &st("body")).map(|_| json!(true)),
            "issues" => j(serde_json::to_value(c.issues(&st("state"))?)),
            "issue" => {
                let (i, comments) = c.issue(n()?)?;
                Ok(json!({ "issue": i, "comments": comments }))
            }
            "create_issue" => j(serde_json::to_value(
                c.create_issue(
                    &st("title"),
                    &st("body"),
                    &args["labels"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|l| l.as_str().map(str::to_string))
                        .collect::<Vec<_>>(),
                )?,
            )),
            "issue_state" => c.set_issue_state(n()?, args["open"].as_bool().unwrap_or(false)).map(|_| json!(true)),
            "checks" => {
                let sha = if st("sha").is_empty() { git(&["rev-parse", "HEAD"])? } else { st("sha") };
                if !sha.chars().all(|ch| ch.is_ascii_hexdigit()) {
                    return Err("invalid commit".into());
                }
                j(serde_json::to_value(c.checks(&sha)?))
            }
            "runs" => {
                let b = if st("branch").is_empty() { super::forge::current_branch(&root)? } else { st("branch") };
                j(serde_json::to_value(c.runs(&b)?))
            }
            "rerun" => c.rerun(args["id"].as_u64().ok_or("missing id")?).map(|_| json!(true)),
            "snippet" => c
                .snippet(&st("filename"), &st("content"), &st("description"), args["public"].as_bool().unwrap_or(false))
                .map(|u| json!(u)),
            "link" => {
                let path = PathBuf::from(st("path"));
                let rel = path
                    .strip_prefix(&root)
                    .map_err(|_| "the file is outside the project")?
                    .to_string_lossy()
                    .replace('\\', "/");
                let rev = git(&["rev-parse", "HEAD"])?;
                Ok(json!(super::forge::web_link(
                    &c.r,
                    &rev,
                    &rel,
                    args["line"].as_u64().map(|l| l as u32),
                    args["end"].as_u64().map(|l| l as u32)
                )))
            }
            "checkout" => {
                let num = n()?;
                let fetch = c.fetch_ref(num)?;
                super::vcs::check_branch(&fetch)?;
                let local = format!("pr-{num}");
                let remote_name = if git(&["remote"])?.lines().any(|l| l == "origin") {
                    "origin".to_string()
                } else {
                    "upstream".to_string()
                };
                git(&["fetch", &remote_name, &format!("{fetch}:{local}")]).or_else(|e| {
                    if e.contains("refusing to fetch into") || e.contains("checked out") {
                        Ok(String::new())
                    } else {
                        Err(e)
                    }
                })?;
                git(&["checkout", &local])?;
                Ok(json!(local))
            }
            _ => Err(format!("unknown action {action}")),
        }
    })
    .await
}

pub fn git_clone(app: AppHandle, state: State<'_, AppState>, url: String, parent: String) -> R<(u32, String)> {
    if !super::forge::valid_clone_url(&url) {
        return Err("use an https://, ssh:// or git@host: URL".into());
    }
    let p = PathBuf::from(&parent);
    if !p.is_dir() {
        return Err(format!("{parent} is not a folder"));
    }
    let name =
        url.trim_end_matches('/').trim_end_matches(".git").rsplit(['/', ':']).next().unwrap_or("repo").to_string();
    if name.is_empty() || name.starts_with('.') {
        return Err("could not derive a folder name".into());
    }
    let dest = p.join(&name);
    if dest.exists() {
        return Err(format!("{} already exists", dest.display()));
    }
    let q = super::toolsets::quote;
    let cmd = format!("git clone -- {} {}", q(&url), q(&dest.to_string_lossy()));
    Ok((
        crate::ipc::start_job_with(&app, &state, cmd, &format!("clone {name}"), &p, None, None),
        dest.to_string_lossy().into_owned(),
    ))
}

#[derive(Serialize)]
pub struct DevStatus {
    url: String,
    mode: String,
    esbuild: bool,
}

pub async fn dev_start(state: State<'_, AppState>, mode: Option<String>) -> R<DevStatus> {
    let root = root(&state)?;
    let mode = mode
        .filter(|m| !m.is_empty() && m.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or_else(|| "development".into());
    blocking(move || {
        let (url, esbuild) = crate::devserver::start(&root, &mode)?;
        Ok(DevStatus { url, mode, esbuild })
    })
    .await
}

pub fn dev_stop() {
    crate::devserver::stop();
}

pub fn dev_status() -> Option<(String, String)> {
    crate::devserver::status()
}

pub async fn bundle_report(state: State<'_, AppState>, dir: Option<String>) -> R<Vec<crate::devserver::BundleFile>> {
    let root = root(&state)?;
    blocking(move || {
        let d = match dir.filter(|d| !d.is_empty()) {
            Some(d) => inside(&root, Path::new(&d))?,
            None => ["dist", "build", "out"]
                .iter()
                .map(|x| root.join(x))
                .find(|p| p.is_dir())
                .ok_or("no dist, build or out folder; build the project first")?,
        };
        Ok(crate::devserver::bundle_report(&d))
    })
    .await
}

pub async fn scaffold_project(parent: String, name: String, template: String) -> R<(String, Vec<String>)> {
    blocking(move || {
        let p = PathBuf::from(&parent);
        if !p.is_dir() {
            return Err(format!("{parent} is not a folder"));
        }
        let files = crate::devserver::scaffold(&p, &name, &template)?;
        Ok((p.join(&name).to_string_lossy().into_owned(), files))
    })
    .await
}

pub async fn cpp_templates(state: State<'_, AppState>) -> R<Vec<super::cpp::Template>> {
    let root = root(&state)?;
    blocking(move || Ok(super::cpp::templates(&root))).await
}

pub async fn cpp_instantiations(state: State<'_, AppState>, name: String) -> R<Vec<super::cpp::Instantiation>> {
    let root = root(&state)?;
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err("put the cursor on a template name".into());
    }
    blocking(move || Ok(super::cpp::instantiations(&root, &name))).await
}

pub async fn cpp_includes(state: State<'_, AppState>, path: String) -> R<super::cpp::IncludeReport> {
    let root = root(&state)?;
    blocking(move || Ok(super::cpp::include_report(&root, Path::new(&path)))).await
}

pub fn jvm_project(state: State<AppState>) -> R<serde_json::Value> {
    Ok(super::jvm::project(&root(&state)?))
}

pub fn jvm_command(
    state: State<AppState>,
    task: String,
    profiles: Vec<String>,
    module: String,
    offline: bool,
) -> R<String> {
    super::jvm::command(&root(&state)?, &task, &profiles, &module, offline)
}

pub fn endpoints_list(state: State<AppState>) -> R<Vec<serde_json::Value>> {
    Ok(super::endpoints::scan(&root(&state)?))
}

/// This module's commands, by the names the frontend calls.
pub(crate) fn lwlaf_commands(builder: lwlaf::Builder) -> lwlaf::Builder {
    use lwlaf::host;
    let builder = builder.command("search_text", |args, app| {
        host::reply(host::block_on(search_text(
            app.state::<AppState>(),
            host::arg::<Query>(&args, "query")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("replace_text", |args, app| {
        host::reply(host::block_on(replace_text(
            app.state::<AppState>(),
            host::arg::<Query>(&args, "query")?,
            host::arg::<String>(&args, "replacement")?,
            host::arg::<Option<Vec<String>>>(&args, "only")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("todos", |args, app| {
        host::reply(host::block_on(todos(app.state::<AppState>(), host::arg::<Vec<String>>(&args, "words")?)))
    });
    let builder = builder.command("local_history_list", |args, app| {
        host::reply(local_history_list(app.state::<AppState>(), host::arg::<Option<String>>(&args, "path")?))
    });
    let builder = builder.command("local_history_content", |args, app| {
        host::reply(local_history_content(app.state::<AppState>(), host::arg::<String>(&args, "hash")?))
    });
    let builder = builder.command("local_history_label", |args, app| {
        host::reply(local_history_label(app.state::<AppState>(), host::arg::<String>(&args, "name")?))
    });
    let builder = builder.command("refactor_extract_variable", |args, _app| {
        host::reply(refactor_extract_variable(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "start")?,
            host::arg::<usize>(&args, "end")?,
            host::arg::<String>(&args, "name")?,
            host::arg::<bool>(&args, "all")?,
        ))
    });
    let builder = builder.command("refactor_inline_variable", |args, _app| {
        host::reply(refactor_inline_variable(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("refactor_extract_method", |args, _app| {
        host::reply(refactor_extract_method(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "start")?,
            host::arg::<usize>(&args, "end")?,
            host::arg::<String>(&args, "name")?,
        ))
    });
    let builder = builder.command("refactor_safe_delete", |args, app| {
        host::reply(host::block_on(refactor_safe_delete(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("codegen_fields", |args, _app| {
        host::reply(codegen_fields(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("codegen_generate", |args, _app| {
        host::reply(codegen_generate(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<super::codegen::Gen>(&args, "kind")?,
            host::arg::<Option<Vec<String>>>(&args, "fields")?,
        ))
    });
    let builder = builder.command("toolsets_detect", |args, app| {
        host::reply(host::block_on(toolsets_detect(
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<Option<bool>>(&args, "refresh")?,
        )))
    });
    let builder = builder.command("toolsets_suggest", |args, app| {
        host::reply(host::block_on(toolsets_suggest(
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<Event>(&args, "event")?,
            host::arg::<Option<String>>(&args, "file")?,
            host::arg::<Option<String>>(&args, "output")?,
        )))
    });
    let builder = builder.command("toolset_run", |args, app| {
        host::reply(toolset_run(
            app.clone(),
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<String>(&args, "id")?,
            host::arg::<Option<String>>(&args, "file")?,
            host::arg::<Option<bool>>(&args, "confirmed")?,
        ))
    });
    let builder = builder.command("set_keymap", |args, app| {
        host::reply(set_keymap(app.state::<AppState>(), host::arg::<String>(&args, "name")?))
    });
    let builder = builder.command("code_optimize_imports", |args, _app| {
        host::reply(code_optimize_imports(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
        ))
    });
    let builder = builder.command("code_inspect_project", |args, app| {
        host::reply(host::block_on(code_inspect_project(
            app.state::<AppState>(),
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("hierarchy_callers", |args, app| {
        host::reply(host::block_on(hierarchy_callers(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<Option<String>>(&args, "name")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("hierarchy_callees", |args, app| {
        host::reply(hierarchy_callees(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<Option<String>>(&args, "name")?,
        ))
    });
    let builder = builder.command("hierarchy_types", |args, app| {
        host::reply(host::block_on(hierarchy_types(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<Option<String>>(&args, "name")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("terminal_shells", |_args, _app| host::json(terminal_shells()));
    let builder = builder.command("terminal_history", |args, _app| {
        host::reply(host::block_on(terminal_history(host::arg::<Option<usize>>(&args, "limit")?)))
    });
    let builder = builder.command("terminal_complete", |args, app| {
        host::reply(host::block_on(terminal_complete(
            app.state::<AppState>(),
            host::arg::<String>(&args, "line")?,
            host::arg::<Option<String>>(&args, "cwd")?,
        )))
    });
    let builder =
        builder.command("http_requests", |args, _app| host::json(http_requests(host::arg::<String>(&args, "text")?)));
    let builder = builder.command("http_envs", |args, app| {
        host::reply(http_envs(app.state::<AppState>(), host::arg::<String>(&args, "path")?))
    });
    let builder = builder.command("http_run", |args, app| {
        host::reply(host::block_on(http_run(
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "line")?,
            host::arg::<Option<String>>(&args, "env")?,
        )))
    });
    let builder = builder.command("http_curl", |args, app| {
        host::reply(http_curl(
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "line")?,
            host::arg::<Option<String>>(&args, "env")?,
        ))
    });
    let builder = builder
        .command("http_from_curl", |args, _app| host::reply(http_from_curl(host::arg::<String>(&args, "command")?)));
    let builder = builder.command("http_reset", |_args, app| {
        http_reset(app.state::<FeatureState>());
        Ok(serde_json::Value::Null)
    });
    let builder = builder.command("tests_discover", |args, _app| {
        host::json(tests_discover(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
        ))
    });
    let builder = builder.command("tests_run", |args, app| {
        host::reply(tests_run(
            app.clone(),
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<testrun::Target>(&args, "target")?,
        ))
    });
    let builder = builder.command("tests_results", |args, app| {
        host::reply(host::block_on(tests_results(app.state::<FeatureState>(), host::arg::<u32>(&args, "id")?)))
    });
    let builder = builder.command("vcs_blame", |args, app| {
        host::reply(host::block_on(vcs_blame(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "text")?,
        )))
    });
    let builder = builder.command("vcs_log", |args, app| {
        host::reply(host::block_on(vcs_log(
            app.state::<AppState>(),
            host::arg::<Option<String>>(&args, "path")?,
            host::arg::<Option<String>>(&args, "rev")?,
            host::arg::<Option<usize>>(&args, "limit")?,
            host::arg::<Option<usize>>(&args, "skip")?,
            host::arg::<Option<String>>(&args, "query")?,
        )))
    });
    let builder = builder.command("vcs_show", |args, app| {
        host::reply(host::block_on(vcs_show(app.state::<AppState>(), host::arg::<String>(&args, "rev")?)))
    });
    let builder = builder.command("vcs_file_at", |args, app| {
        host::reply(host::block_on(vcs_file_at(
            app.state::<AppState>(),
            host::arg::<String>(&args, "rev")?,
            host::arg::<String>(&args, "path")?,
        )))
    });
    let builder = builder.command("vcs_diff", |args, app| {
        host::reply(host::block_on(vcs_diff(
            app.state::<AppState>(),
            host::arg::<String>(&args, "rev")?,
            host::arg::<Option<String>>(&args, "path")?,
        )))
    });
    let builder = builder
        .command("vcs_branches", |_args, app| host::reply(host::block_on(vcs_branches(app.state::<AppState>()))));
    let builder =
        builder.command("vcs_stashes", |_args, app| host::reply(host::block_on(vcs_stashes(app.state::<AppState>()))));
    let builder = builder.command("vcs_stash_files", |args, app| {
        host::reply(host::block_on(vcs_stash_files(app.state::<AppState>(), host::arg::<usize>(&args, "index")?)))
    });
    let builder = builder
        .command("vcs_conflicts", |_args, app| host::reply(host::block_on(vcs_conflicts(app.state::<AppState>()))));
    let builder = builder.command("vcs_conflict_versions", |args, app| {
        host::reply(host::block_on(vcs_conflict_versions(app.state::<AppState>(), host::arg::<String>(&args, "path")?)))
    });
    let builder =
        builder.command("vcs_state", |_args, app| host::reply(host::block_on(vcs_state(app.state::<AppState>()))));
    let builder = builder.command("vcs_run", |args, app| {
        host::reply(vcs_run(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "op")?,
            host::arg::<serde_json::Value>(&args, "args")?,
            host::arg::<Option<bool>>(&args, "confirmed")?,
        ))
    });
    let builder = builder.command("scratch_new", |args, _app| {
        host::reply(scratch_new(host::arg::<String>(&args, "ext")?, host::arg::<Option<String>>(&args, "text")?))
    });
    let builder = builder.command("scratch_list", |_args, _app| host::json(scratch_list()));
    let builder = builder
        .command("scratch_delete", |args, _app| host::reply(scratch_delete(host::arg::<String>(&args, "path")?)));
    let builder = builder.command("scratch_rename", |args, _app| {
        host::reply(scratch_rename(host::arg::<String>(&args, "path")?, host::arg::<String>(&args, "name")?))
    });
    let builder = builder.command("code_lenses", |args, app| {
        host::reply(host::block_on(code_lenses(
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("code_duplicates", |args, app| {
        host::reply(host::block_on(code_duplicates(
            app.state::<AppState>(),
            host::arg::<Option<String>>(&args, "path")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
            host::arg::<Option<usize>>(&args, "minTokens")?,
        )))
    });
    let builder = builder.command("refactor_signature_info", |args, _app| {
        host::reply(refactor_signature_info(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("refactor_change_signature", |args, app| {
        host::reply(host::block_on(refactor_change_signature(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<Vec<super::signature::NewParam>>(&args, "params")?,
            host::arg::<Option<String>>(&args, "newName")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("refactor_introduce_parameter", |args, app| {
        host::reply(host::block_on(refactor_introduce_parameter(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "start")?,
            host::arg::<usize>(&args, "end")?,
            host::arg::<String>(&args, "name")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("refactor_introduce_constant", |args, _app| {
        host::reply(refactor_introduce_constant(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "start")?,
            host::arg::<usize>(&args, "end")?,
            host::arg::<String>(&args, "name")?,
            host::arg::<bool>(&args, "all")?,
        ))
    });
    let builder = builder.command("util_hex", |args, _app| {
        host::reply(util_hex(
            host::arg::<String>(&args, "path")?,
            host::arg::<u64>(&args, "offset")?,
            host::arg::<usize>(&args, "len")?,
        ))
    });
    let builder = builder
        .command("util_file_info", |args, _app| host::reply(util_file_info(host::arg::<String>(&args, "path")?)));
    let builder = builder.command("util_read_as", |args, _app| {
        host::reply(util_read_as(host::arg::<String>(&args, "path")?, host::arg::<String>(&args, "encoding")?))
    });
    let builder = builder.command("util_convert_file", |args, _app| {
        host::reply(util_convert_file(
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "from")?,
            host::arg::<String>(&args, "to")?,
            host::arg::<Option<String>>(&args, "lineEnding")?,
        ))
    });
    let builder = builder
        .command("local_history_deleted", |_args, app| host::reply(local_history_deleted(app.state::<AppState>())));
    let builder = builder.command("local_history_restore", |args, app| {
        host::reply(local_history_restore(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "hash")?,
        ))
    });
    let builder = builder.command("diff_patch", |args, _app| {
        host::json(diff_patch(
            host::arg::<String>(&args, "a")?,
            host::arg::<String>(&args, "b")?,
            host::arg::<String>(&args, "aName")?,
            host::arg::<String>(&args, "bName")?,
        ))
    });
    let builder = builder.command("diff_folders", |args, _app| {
        host::reply(host::block_on(diff_folders(host::arg::<String>(&args, "a")?, host::arg::<String>(&args, "b")?)))
    });
    let builder = builder.command("diff_apply_patch", |args, app| {
        host::reply(diff_apply_patch(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "patchPath")?,
            host::arg::<bool>(&args, "reverse")?,
        ))
    });
    let builder = builder.command("recovery_save", |args, _app| {
        host::reply(recovery_save(host::arg::<String>(&args, "path")?, host::arg::<String>(&args, "text")?))
    });
    let builder = builder.command("recovery_clear", |args, _app| {
        recovery_clear(host::arg::<String>(&args, "path")?);
        Ok(serde_json::Value::Null)
    });
    let builder = builder.command("recovery_list", |_args, _app| host::json(recovery_list()));
    let builder = builder.command("vcs_diff_working", |_args, app| {
        host::reply(host::block_on(vcs_diff_working(app.state::<AppState>())))
    });
    let builder = builder.command("settings_get", |args, app| {
        host::json(settings_get(app.state::<AppState>(), host::arg::<String>(&args, "key")?))
    });
    let builder = builder.command("settings_defaults", |_args, _app| host::json(settings_defaults()));
    let builder = builder.command("settings_set", |args, app| {
        host::reply(settings_set(
            app.state::<AppState>(),
            host::arg::<String>(&args, "key")?,
            host::arg::<serde_json::Value>(&args, "value")?,
        ))
    });
    let builder = builder.command("code_quality_scan", |args, app| {
        host::reply(host::block_on(code_quality_scan(
            app.state::<AppState>(),
            host::arg::<Option<String>>(&args, "category")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder
        .command("security_audit", |_args, app| host::reply(security_audit(app.clone(), app.state::<AppState>())));
    let builder = builder.command("arch_graph", |args, app| {
        host::reply(host::block_on(arch_graph(
            app.state::<AppState>(),
            host::arg::<String>(&args, "level")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("arch_classes", |args, app| {
        host::reply(host::block_on(arch_classes(
            app.state::<AppState>(),
            host::arg::<Option<String>>(&args, "folder")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("code_rearrange", |args, _app| {
        host::reply(code_rearrange(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<Option<u32>>(&args, "line")?,
        ))
    });
    let builder = builder.command("snippets_for", |args, _app| {
        host::json(snippets_for(
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<Option<bool>>(&args, "vscode")?.unwrap_or(false),
        ))
    });
    let builder = builder.command("file_templates", |_args, _app| host::json(file_templates()));
    let builder = builder.command("file_templates_dir", |_args, _app| host::reply(file_templates_dir()));
    let builder = builder.command("inlay_hints", |args, app| {
        host::json(inlay_hints(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "from")?,
            host::arg::<usize>(&args, "to")?,
        ))
    });
    let builder = builder.command("run_configs", |_args, app| host::reply(run_configs(app.state::<AppState>())));
    let builder = builder.command("run_configs_save", |args, app| {
        host::reply(run_configs_save(
            app.state::<AppState>(),
            host::arg::<Vec<super::runconfig::Config>>(&args, "configs")?,
        ))
    });
    let builder =
        builder.command("run_configs_file", |_args, app| host::reply(run_configs_file(app.state::<AppState>())));
    let builder = builder.command("run_config_start", |args, app| {
        host::reply(run_config_start(app.clone(), app.state::<AppState>(), host::arg::<String>(&args, "name")?))
    });
    let builder = builder.command("dap_start", |args, app| {
        host::reply(host::block_on(dap_start(
            app.clone(),
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<super::dap::LaunchConfig>(&args, "config")?,
            host::arg::<Vec<super::dap::SourceBreakpoints>>(&args, "breakpoints")?,
            host::arg::<Vec<serde_json::Value>>(&args, "functionBreakpoints")?,
            host::arg::<Vec<String>>(&args, "exceptionFilters")?,
        )))
    });
    let builder = builder.command("dap_request", |args, app| {
        host::reply(host::block_on(dap_request(
            app.state::<FeatureState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<String>(&args, "command")?,
            host::arg::<serde_json::Value>(&args, "arguments")?,
        )))
    });
    let builder = builder.command("dap_stop", |args, app| {
        host::reply(host::block_on(dap_stop(
            app.state::<FeatureState>(),
            host::arg::<u32>(&args, "session")?,
            host::arg::<bool>(&args, "terminate")?,
        )))
    });
    let builder = builder.command("dap_processes", |_args, _app| host::json(dap_processes()));
    let builder = builder.command("tests_debug_config", |args, app| {
        host::reply(host::block_on(tests_debug_config(
            app.state::<AppState>(),
            host::arg::<testrun::Target>(&args, "target")?,
        )))
    });
    let builder = builder.command("profile_tools", |_args, _app| host::json(profile_tools()));
    let builder = builder.command("profile_start", |args, app| {
        host::reply(profile_start(
            app.clone(),
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<super::profile::Request>(&args, "request")?,
        ))
    });
    let builder = builder.command("profile_result", |args, app| {
        host::reply(host::block_on(profile_result(
            app.state::<AppState>(),
            app.state::<FeatureState>(),
            host::arg::<u32>(&args, "id")?,
        )))
    });
    let builder =
        builder.command("profile_snapshots", |_args, app| host::reply(profile_snapshots(app.state::<AppState>())));
    let builder = builder.command("profile_load", |args, app| {
        host::reply(profile_load(app.state::<AppState>(), host::arg::<String>(&args, "path")?))
    });
    let builder = builder.command("profile_compare", |args, app| {
        host::reply(profile_compare(
            app.state::<AppState>(),
            host::arg::<String>(&args, "a")?,
            host::arg::<String>(&args, "b")?,
        ))
    });
    let builder = builder.command("refactor_move", |args, app| {
        host::reply(host::block_on(refactor_move(
            app.state::<AppState>(),
            host::arg::<String>(&args, "from")?,
            host::arg::<String>(&args, "to")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("editorconfig_props", |args, _app| {
        host::json(editorconfig_props(host::arg::<String>(&args, "path")?))
    });
    let builder = builder.command("semantic_tokens", |args, app| {
        host::json(semantic_tokens(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "from")?,
            host::arg::<usize>(&args, "to")?,
        ))
    });
    let builder = builder
        .command("project_modules", |_args, app| host::reply(host::block_on(project_modules(app.state::<AppState>()))));
    let builder = builder.command("project_sdks", |_args, _app| host::reply(host::block_on(project_sdks())));
    let builder = builder.command("python_interpreters", |_args, app| {
        host::reply(host::block_on(python_interpreters(app.state::<AppState>())))
    });
    let builder =
        builder.command("package_managers", |_args, app| host::reply(package_managers(app.state::<AppState>())));
    let builder = builder.command("package_run", |args, app| {
        host::reply(package_run(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "manager")?,
            host::arg::<String>(&args, "action")?,
            host::arg::<String>(&args, "name")?,
            host::arg::<bool>(&args, "dev")?,
        ))
    });
    let builder = builder.command("framework_runs", |_args, app| host::reply(framework_runs(app.state::<AppState>())));
    let builder = builder.command("structural_search", |args, app| {
        host::reply(host::block_on(structural_search(
            app.state::<AppState>(),
            host::arg::<String>(&args, "pattern")?,
            host::arg::<String>(&args, "language")?,
            host::arg::<HashMap<String, super::structural::Constraint>>(&args, "constraints")?,
            host::arg::<Option<String>>(&args, "path")?,
            host::arg::<Option<String>>(&args, "template")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("structural_replace", |args, app| {
        host::reply(host::block_on(structural_replace(
            app.state::<AppState>(),
            host::arg::<String>(&args, "pattern")?,
            host::arg::<String>(&args, "language")?,
            host::arg::<HashMap<String, super::structural::Constraint>>(&args, "constraints")?,
            host::arg::<Option<String>>(&args, "path")?,
            host::arg::<String>(&args, "template")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("refactor_inline_method", |args, _app| {
        host::reply(refactor_inline_method(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("refactor_visibility", |args, _app| {
        host::reply(refactor_visibility(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<String>(&args, "to")?,
        ))
    });
    let builder = builder.command("refactor_return_type", |args, _app| {
        host::reply(refactor_return_type(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<String>(&args, "ty")?,
        ))
    });
    let builder = builder.command("refactor_class_members", |args, _app| {
        host::reply(refactor_class_members(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("refactor_extract_type", |args, _app| {
        host::reply(refactor_extract_type(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<String>(&args, "name")?,
            host::arg::<Vec<String>>(&args, "methods")?,
            host::arg::<bool>(&args, "superclass")?,
        ))
    });
    let builder = builder.command("refactor_move_members", |args, _app| {
        host::reply(refactor_move_members(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<Vec<String>>(&args, "methods")?,
            host::arg::<String>(&args, "targetPath")?,
            host::arg::<Option<String>>(&args, "targetText")?,
            host::arg::<u32>(&args, "targetLine")?,
        ))
    });
    let builder = builder.command("refactor_parameter_object", |args, app| {
        host::reply(host::block_on(refactor_parameter_object(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<String>(&args, "className")?,
            host::arg::<Vec<String>>(&args, "params")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("refactor_convert_lambda", |args, _app| {
        host::reply(refactor_convert_lambda(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("refactor_extract_field", |args, _app| {
        host::reply(refactor_extract_field(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "start")?,
            host::arg::<usize>(&args, "end")?,
            host::arg::<String>(&args, "name")?,
        ))
    });
    let builder = builder.command("rust_features", |args, app| {
        host::reply(rust_features(app.state::<AppState>(), host::arg::<Option<String>>(&args, "path")?))
    });
    let builder = builder.command("rust_run", |args, app| {
        host::reply(rust_run(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "action")?,
            host::arg::<Vec<String>>(&args, "features")?,
            host::arg::<bool>(&args, "all")?,
            host::arg::<bool>(&args, "noDefault")?,
            host::arg::<Option<String>>(&args, "item")?,
            host::arg::<Option<String>>(&args, "path")?,
        ))
    });
    let builder = builder.command("sanitizer_run", |args, app| {
        host::reply(sanitizer_run(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "kind")?,
            host::arg::<String>(&args, "action")?,
        ))
    });
    let builder =
        builder.command("deps_unused", |_args, app| host::reply(host::block_on(deps_unused(app.state::<AppState>()))));
    let builder = builder.command("deps_remove", |args, app| {
        host::reply(deps_remove(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "manifest")?,
            host::arg::<String>(&args, "name")?,
        ))
    });
    let builder = builder.command("ssh_keys", |_args, _app| host::reply(host::block_on(ssh_keys())));
    let builder = builder
        .command("ssh_public_key", |args, _app| host::reply(ssh_public_key(host::arg::<String>(&args, "name")?)));
    let builder = builder.command("ssh_keygen_command", |args, _app| {
        host::reply(ssh_keygen_command(
            host::arg::<String>(&args, "name")?,
            host::arg::<String>(&args, "kind")?,
            host::arg::<String>(&args, "comment")?,
        ))
    });
    let builder =
        builder.command("notebook_open", |args, _app| host::reply(notebook_open(host::arg::<String>(&args, "path")?)));
    let builder = builder.command("notebook_save", |args, app| {
        host::reply(notebook_save(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Vec<super::extras::Cell>>(&args, "cells")?,
        ))
    });
    let builder = builder.command("notebook_run", |args, app| {
        host::reply(host::block_on(notebook_run(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Vec<String>>(&args, "sources")?,
        )))
    });
    let builder = builder.command("diff_merge3", |args, _app| {
        host::json(diff_merge3(
            host::arg::<String>(&args, "base")?,
            host::arg::<String>(&args, "ours")?,
            host::arg::<String>(&args, "theirs")?,
        ))
    });
    let builder = builder.command("hierarchy_methods", |args, app| {
        host::reply(host::block_on(hierarchy_methods(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
        )))
    });
    let builder = builder.command("refactor_extract_delegate", |args, _app| {
        host::reply(refactor_extract_delegate(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<String>(&args, "delegate")?,
            host::arg::<String>(&args, "field")?,
            host::arg::<Vec<String>>(&args, "methods")?,
        ))
    });
    let builder = builder.command("refactor_superclass", |args, _app| {
        host::reply(refactor_superclass(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("refactor_replace_inheritance", |args, _app| {
        host::reply(refactor_replace_inheritance(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<String>(&args, "superPath")?,
            host::arg::<Option<String>>(&args, "superText")?,
            host::arg::<String>(&args, "field")?,
        ))
    });
    let builder = builder.command("refactor_type_migration", |args, _app| {
        host::reply(refactor_type_migration(
            host::arg::<String>(&args, "path")?,
            host::arg::<Option<String>>(&args, "language")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<String>(&args, "newType")?,
        ))
    });
    let builder = builder.command("generated_files", |args, app| {
        host::reply(host::block_on(generated_files(app.state::<AppState>(), host::arg::<String>(&args, "path")?)))
    });
    let builder = builder.command("credential_list", |_args, _app| host::json(credential_list()));
    let builder = builder.command("credential_set", |args, _app| {
        host::reply(host::block_on(credential_set(
            host::arg::<String>(&args, "name")?,
            host::arg::<String>(&args, "kind")?,
            host::arg::<String>(&args, "secret")?,
        )))
    });
    let builder = builder.command("credential_delete", |args, _app| {
        host::reply(host::block_on(credential_delete(host::arg::<String>(&args, "name")?)))
    });
    let builder =
        builder.command("forge_info", |_args, app| host::reply(host::block_on(forge_info(app.state::<AppState>()))));
    let builder = builder.command("forge_sign_in", |args, app| {
        host::reply(host::block_on(forge_sign_in(
            app.state::<AppState>(),
            host::arg::<Option<String>>(&args, "host")?,
            host::arg::<String>(&args, "kind")?,
            host::arg::<String>(&args, "token")?,
        )))
    });
    let builder = builder.command("forge_call", |args, app| {
        host::reply(host::block_on(forge_call(
            app.state::<AppState>(),
            host::arg::<String>(&args, "action")?,
            host::arg::<serde_json::Value>(&args, "args")?,
        )))
    });
    let builder = builder.command("git_clone", |args, app| {
        host::reply(git_clone(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "url")?,
            host::arg::<String>(&args, "parent")?,
        ))
    });
    let builder = builder.command("dev_start", |args, app| {
        host::reply(host::block_on(dev_start(app.state::<AppState>(), host::arg::<Option<String>>(&args, "mode")?)))
    });
    let builder = builder.command("dev_stop", |_args, _app| {
        dev_stop();
        Ok(serde_json::Value::Null)
    });
    let builder = builder.command("dev_status", |_args, _app| host::json(dev_status()));
    let builder = builder.command("bundle_report", |args, app| {
        host::reply(host::block_on(bundle_report(app.state::<AppState>(), host::arg::<Option<String>>(&args, "dir")?)))
    });
    let builder = builder.command("scaffold_project", |args, _app| {
        host::reply(host::block_on(scaffold_project(
            host::arg::<String>(&args, "parent")?,
            host::arg::<String>(&args, "name")?,
            host::arg::<String>(&args, "template")?,
        )))
    });
    let builder = builder
        .command("cpp_templates", |_args, app| host::reply(host::block_on(cpp_templates(app.state::<AppState>()))));
    let builder = builder.command("cpp_instantiations", |args, app| {
        host::reply(host::block_on(cpp_instantiations(app.state::<AppState>(), host::arg::<String>(&args, "name")?)))
    });
    let builder = builder.command("cpp_includes", |args, app| {
        host::reply(host::block_on(cpp_includes(app.state::<AppState>(), host::arg::<String>(&args, "path")?)))
    });
    let builder = builder.command("jvm_project", |_args, app| host::reply(jvm_project(app.state::<AppState>())));
    let builder = builder.command("jvm_command", |args, app| {
        host::reply(jvm_command(
            app.state::<AppState>(),
            host::arg::<String>(&args, "task")?,
            host::arg::<Vec<String>>(&args, "profiles")?,
            host::arg::<String>(&args, "module")?,
            host::arg::<bool>(&args, "offline")?,
        ))
    });

    builder.command("endpoints_list", |_args, app| host::reply(endpoints_list(app.state::<AppState>())))
}

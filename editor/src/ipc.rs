//! The commands the IDE's interface calls: workspace, files, editing, language features, builds, terminals,
//! language servers and settings, with the state they share.

use lwlaf::{App as AppHandle, State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::buildcache;
use crate::debug::{self, Debugger};
use crate::diagnostics::{self, Diagnostic};
use crate::extensions::{self, Extension};
use crate::lang::analyze::{Analysis, analyze};
use crate::lang::complete::{self, ItemKind};
use crate::lang::fuzzy::Scorer;
use crate::lang::index::{self, Index, Reference};
use crate::lang::{self, SymKind};
use crate::languages;
use crate::preview;
use crate::process::{self, Job, Output, Sandbox};
use crate::pty::Pty;
use crate::settings::{self, Config};
use crate::toolchain::{self, Action};

const MAX_OPEN_BYTES: u64 = 20 * 1024 * 1024;
const MAX_KEPT_OUTPUT: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub struct AppState {
    root: Mutex<Option<PathBuf>>,
    index: Arc<Mutex<Index>>,
    config: Mutex<Option<Config>>,
    jobs: Mutex<HashMap<u32, Job>>,
    next_id: AtomicU32,
    debug: Mutex<Option<(u32, Debugger)>>,
    ptys: Mutex<HashMap<u32, Pty>>,
    extensions: Arc<Mutex<Vec<Extension>>>,
    preview: Mutex<Option<preview::Server>>,
    analysis_cache: Mutex<HashMap<String, (u64, Arc<Analysis>)>>,
    started: Mutex<Option<Instant>>,
}

pub fn init(state: &AppState) {
    *state.started.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
}

type R<T> = Result<T, String>;

fn root(state: &AppState) -> R<PathBuf> {
    state
        .root
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .ok_or_else(|| "open a folder first".to_string())
}

fn config(state: &AppState) -> Config {
    let mut guard = state.config.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.is_none() {
        let c = Config::load(state.root.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_deref());
        crate::features::testrun::set_python(&c.settings.python_interpreter);
        *guard = Some(c);
    }
    guard.clone().unwrap()
}

fn next_id(state: &AppState) -> u32 {
    state.next_id.fetch_add(1, Ordering::Relaxed) + 1
}

pub(crate) fn utf16_to_byte(text: &str, off: usize) -> usize {
    let mut units = 0;
    for (b, c) in text.char_indices() {
        if units >= off {
            return b;
        }
        units += c.len_utf16();
    }
    text.len()
}

pub(crate) fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

pub(crate) fn lsp_for(state: &AppState, path: &str, text: &str) -> Option<(Arc<crate::lsp::Server>, String)> {
    let cfg = config(state).settings.lsp;
    if !cfg.enabled {
        return None;
    }
    crate::lsp::configure(cfg.project_local, cfg.servers, cfg.disabled);
    let root = project_root(state)?;
    let lang = lang::for_path(Path::new(path))?;
    let s = crate::lsp::server(&root, &lang.id)?;
    s.sync(Path::new(path), &lang.id, text);
    Some((s, lang.id.clone()))
}

fn lsp_doc(path: &str, text: &str, offset16: usize) -> Value {
    json!({ "textDocument": { "uri": crate::lsp::uri(Path::new(path)) }, "position": crate::lsp::position(text, offset16) })
}

pub(crate) fn analysis_for(
    state: &AppState,
    path: &str,
    text: &str,
) -> Option<(&'static lang::Language, Arc<Analysis>)> {
    let lang = lang::for_path(Path::new(path))?;
    let h = text_hash(text);
    let mut cache = state.analysis_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((k, a)) = cache.get(path)
        && *k == h
    {
        return Some((lang, a.clone()));
    }
    let a = Arc::new(analyze(lang, text));
    if cache.len() > 64 {
        cache.clear();
    }
    cache.insert(path.to_string(), (h, a.clone()));
    Some((lang, a))
}

#[derive(Serialize)]
pub struct Workspace {
    root: PathBuf,
    name: String,
    build_system: Option<String>,
    branch: Option<String>,
}

fn start_index(app: &AppHandle, state: &AppState, root: &Path) {
    let enabled = config(state).settings.index_project;
    if !enabled {
        return;
    }
    state.index.lock().unwrap_or_else(std::sync::PoisonError::into_inner).rebuild(root);
    let index = state.index.clone();
    let app = app.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(40));
            let mut idx = index.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            idx.pump();
            if !idx.indexing {
                let (files, ms) = idx.last_build.map(|(n, d)| (n, d.as_millis())).unwrap_or((0, 0));
                app.emit("index-ready", json!({ "files": files, "symbols": idx.symbol_count(), "ms": ms }));
                return;
            }
        }
    });
}

fn current_branch(root: &Path) -> Option<String> {
    let head = std::fs::read_to_string(root.join(".git/HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
        .or_else(|| Some(head.trim().chars().take(8).collect()))
}

pub fn startup_ms(state: State<AppState>) -> u128 {
    state.started.lock().unwrap_or_else(std::sync::PoisonError::into_inner).map_or(0, |t| t.elapsed().as_millis())
}

pub async fn pick_folder(app: AppHandle) -> Option<String> {
    let options = lwlaf::dialog::FileDialog { directory: true, ..Default::default() };
    let folder = lwlaf::dialog::open(&options).ok().flatten()?.into_iter().next()?;
    app.grant_path(&folder, true);
    Some(folder.to_string_lossy().into_owned())
}

pub fn open_workspace(app: AppHandle, state: State<AppState>, path: String) -> R<Workspace> {
    let p = PathBuf::from(&path).canonicalize().map_err(|e| format!("{path}: {e}"))?;
    if !p.is_dir() {
        return Err(format!("{} is not a folder", p.display()));
    }
    *state.root.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(p.clone());
    crate::features::commands::prune_history(p.clone());
    *state.config.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    state.analysis_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    for e in state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut() {
        e.stop();
    }
    *state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = extensions::discover(&p);
    let autostart: Vec<String> = state
        .extensions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|e| e.user_level && e.error.is_none() && e.manifest.activation.iter().any(|a| a == "startup"))
        .map(|e| e.manifest.name.clone())
        .collect();
    for name in autostart {
        start_extension(&app, &state, &p, &name);
    }
    if let Some(s) = state.preview.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
        drop(s);
    }
    start_index(&app, &state, &p);
    Ok(Workspace {
        name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        build_system: toolchain::detect(&p).map(|b| b.name.to_string()),
        branch: current_branch(&p),
        root: p,
    })
}

#[derive(Serialize)]
pub struct DirEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

pub fn list_dir(state: State<AppState>, path: String) -> R<Vec<DirEntry>> {
    let exclude = config(&state).settings.exclude;
    let mut v: Vec<DirEntry> = std::fs::read_dir(&path)
        .map_err(|e| format!("{path}: {e}"))?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir && (name == ".git" || exclude.iter().any(|x| x == &name)) {
                return None;
            }
            Some(DirEntry { name, path: e.path(), is_dir })
        })
        .collect();
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(v)
}

#[derive(Serialize)]
pub struct FileData {
    text: String,
    language: Option<String>,
    language_name: Option<String>,
}

pub fn read_file(path: String) -> R<FileData> {
    let meta = std::fs::metadata(&path).map_err(|e| format!("{path}: {e}"))?;
    if meta.len() > MAX_OPEN_BYTES {
        return Err(format!("{path} is larger than 20 MB"));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{path} is a binary file"))?;
    let lang = lang::for_path(Path::new(&path));
    Ok(FileData { text, language: lang.map(|l| l.id.clone()), language_name: lang.map(|l| l.name.clone()) })
}

pub fn write_file(state: State<AppState>, path: String, text: String) -> R<()> {
    let s = config(&state).settings;
    let text = if s.editor.trim_trailing_whitespace_on_save {
        text.split('\n').map(|l| l.trim_end_matches([' ', '\t'])).collect::<Vec<_>>().join("\n")
    } else {
        text
    };
    let old = std::fs::read_to_string(&path).ok();
    std::fs::write(&path, &text).map_err(|e| format!("{path}: {e}"))?;
    crate::features::commands::record_save(&state, Path::new(&path), old.as_deref(), &text);
    if let Some((_, a)) = analysis_for(&state, &path, &text) {
        state.index.lock().unwrap_or_else(std::sync::PoisonError::into_inner).update(
            Path::new(&path),
            a.symbols.clone(),
            a.members.clone(),
        );
    }
    if let Some(p) = state.preview.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
        p.reload();
    }
    crate::devserver::notify(Path::new(&path));
    if let (Some(root), Some(l)) = (project_root(&state), lang::for_path(Path::new(&path))) {
        crate::lsp::did_save(&root, &l.id, Path::new(&path));
    }
    let cfg_dir = settings::config_dir();
    let is_config = Path::new(&path).starts_with(&cfg_dir)
        || state
            .root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|r| Path::new(&path).starts_with(r.join(".cascade-ide")));
    if is_config {
        *state.config.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
    let exts = state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for e in exts.iter().filter(|e| e.running()) {
        e.notify("save", Path::new(&path), &text);
    }
    Ok(())
}

pub fn create_path(path: String, dir: bool) -> R<()> {
    let p = Path::new(&path);
    if p.exists() {
        return Err(format!("{path} already exists"));
    }
    if dir {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())
    } else {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(p, "").map_err(|e| e.to_string())
    }
}

pub fn rename_path(from: String, to: String) -> R<()> {
    if Path::new(&to).exists() {
        return Err(format!("{to} already exists"));
    }
    std::fs::rename(&from, &to).map_err(|e| e.to_string())
}

pub fn delete_path(state: State<AppState>, path: String) -> R<()> {
    let root = root(&state)?;
    let p = PathBuf::from(&path).canonicalize().map_err(|e| e.to_string())?;
    if !p.starts_with(&root) || p == root {
        return Err("only files inside the open folder can be deleted".into());
    }
    crate::features::commands::record_delete(&state, &p);
    if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) }.map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub struct LanguageInfo {
    id: String,
    name: String,
    extensions: Vec<String>,
    filenames: Vec<String>,
    config: Option<lang::langs::Config>,
    line_comments: Vec<String>,
    block_comment: Option<(String, String)>,
    keywords: Vec<&'static str>,
    types: Vec<&'static str>,
    strings: Vec<(String, String, bool)>,
    case_insensitive: bool,
}

pub fn get_languages() -> Vec<LanguageInfo> {
    let vs: HashMap<&str, &lang::langs::Config> =
        lang::langs::entries().iter().map(|e| (e.id.as_str(), &e.config)).collect();
    lang::languages()
        .iter()
        .map(|l| LanguageInfo {
            id: l.id.clone(),
            name: l.name.clone(),
            extensions: l.extensions.clone(),
            filenames: l.filenames.clone(),
            config: vs.get(l.id.as_str()).map(|c| (*c).clone()).or_else(|| {
                Some(lang::langs::Config {
                    line_comment: l.line_comments.first().cloned(),
                    block_comment: l.block_comment.clone(),
                    brackets: l.brackets.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
                    auto_closing: l.auto_closing.clone(),
                    ..Default::default()
                })
            }),
            line_comments: l.line_comments.clone(),
            block_comment: l.block_comment.clone(),
            keywords: l.k.keywords.to_vec(),
            types: l.k.types.to_vec(),
            strings: l.k.strings.iter().map(|s| (s.open.to_string(), s.close.to_string(), s.escape)).collect(),
            case_insensitive: l.k.case_insensitive,
        })
        .collect()
}

#[derive(Serialize)]
pub struct AnalyzeResult {
    problems: Vec<Value>,
    symbols: Vec<Value>,
}

fn sym_json(s: &crate::lang::analyze::Symbol, path: Option<&Path>) -> Value {
    json!({
        "name": s.name, "kind": s.kind, "line": s.line, "col": s.col, "depth": s.depth,
        "container": s.container, "signature": s.signature, "doc": s.doc, "path": path,
    })
}

pub fn analyze_file(state: State<AppState>, path: String, text: String) -> AnalyzeResult {
    let live = config(&state).settings.editor.live_problems;
    let lsp_diags = lsp_for(&state, &path, &text).and_then(|_| crate::lsp::diagnostics(Path::new(&path)));
    match analysis_for(&state, &path, &text) {
        Some((l, a)) => AnalyzeResult {
            problems: if live {
                let mut v: Vec<Value> = match &lsp_diags {
                    Some(d) => d.iter().map(|x| {
                        let s16 = crate::lsp::offset(&text, &x["range"]["start"]);
                        let e16 = crate::lsp::offset(&text, &x["range"]["end"]);
                        let code = x["code"].as_str().map(str::to_string).or_else(|| x["code"].as_i64().map(|c| c.to_string())).or_else(|| x["source"].as_str().map(str::to_string));
                        json!({"line": x["range"]["start"]["line"].as_u64().unwrap_or(0) + 1, "col": x["range"]["start"]["character"].as_u64().unwrap_or(0) + 1, "severity": crate::lsp::severity(x["severity"].as_u64().unwrap_or(1)), "message": format!("{}{}", x["message"].as_str().unwrap_or(""), x["source"].as_str().map(|s| format!(" ({s})")).unwrap_or_default()), "code": code, "length": e16.saturating_sub(s16).max(1), "lsp": true})
                    }).collect(),
                    None => a.problems.iter().map(|p| json!({"line": p.line, "col": p.col, "severity": p.severity, "message": p.message})).collect(),
                };
                if text.len() < 2 * 1024 * 1024 {
                    let disabled = config(&state).settings.disabled_inspections;
                    let lsp_checks_null =
                        lsp_diags.is_some() && matches!(l.id.as_str(), "python" | "typescript" | "typescriptreact");
                    v.extend(crate::features::inspections::inspect(l, &text, &path, &a).into_iter().filter(|f| lsp_diags.is_none() || !matches!(f.kind, "unused_import" | "unused_variable" | "unused_private" | "unreachable")).filter(|f| !(disabled.iter().any(|d| d == f.kind) || lsp_checks_null && matches!(f.kind, "null_deref" | "possible_null"))).map(|f| {
                        let severity = match f.kind {
                            "null_deref" | "constant_condition" => "warning",
                            "possible_null" => "info",
                            _ => "hint",
                        };
                        json!({"line": f.line, "col": f.col, "severity": severity, "message": f.message, "code": f.kind, "length": text[f.start..f.end].encode_utf16().count()})
                    }));
                    v.extend(crate::features::quality::check(l, &text, &path, &a, &disabled).into_iter().map(|i| {
                        let fix = i.fix.map(|f| json!({"title": f.title, "start": byte_to_utf16(&text, f.start), "end": byte_to_utf16(&text, f.end), "text": f.text}));
                        json!({"line": i.line, "col": i.col, "severity": i.severity, "message": i.message, "code": i.code, "category": i.category, "length": text[i.start..i.end.max(i.start)].encode_utf16().count(), "fix": fix})
                    }));
                }
                v
            } else {
                Vec::new()
            },
            symbols: a.symbols.iter().map(|s| sym_json(s, None)).collect(),
        },
        None => AnalyzeResult { problems: Vec::new(), symbols: Vec::new() },
    }
}

fn lsp_complete(state: &AppState, path: &str, text: &str, offset: usize, explicit: bool) -> Option<Value> {
    let (srv, _) = lsp_for(state, path, text)?;
    if !srv.has("completionProvider") {
        return None;
    }
    let before: String = {
        let b = utf16_to_byte(text, offset);
        text[..b]
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    };
    let word_start = offset - before.encode_utf16().count();
    let prev = text[..utf16_to_byte(text, word_start)].chars().last();
    let trigger = prev.filter(|c| ".:>/@<\"'(".contains(*c) && !explicit && before.is_empty());
    let mut params = lsp_doc(path, text, offset);
    params["context"] = match trigger {
        Some(c) => json!({ "triggerKind": 2, "triggerCharacter": c.to_string() }),
        None => json!({ "triggerKind": 1 }),
    };
    let r = srv.request("textDocument/completion", params, Duration::from_millis(2500)).ok()?;
    let list = r.as_array().cloned().or_else(|| r["items"].as_array().cloned())?;
    if list.is_empty() {
        return None;
    }
    let mut items: Vec<(String, Value)> = list.iter().take(400).map(|it| {
        let edit = &it["textEdit"];
        let insert = edit["newText"].as_str().or(it["insertText"].as_str()).or(it["label"].as_str()).unwrap_or("").to_string();
        let snippet = it["insertTextFormat"].as_u64() == Some(2);
        let mut v = json!({ "label": it["label"], "kind": crate::lsp::kind_name(it["kind"].as_u64().unwrap_or(1)), "detail": format!("{}{}", it["detail"].as_str().unwrap_or(""), it["labelDetails"]["description"].as_str().map(|d| format!(" {d}")).unwrap_or_default()), "insert": insert, "snippet": snippet });
        let range = if edit["range"].is_object() { &edit["range"] } else { &edit["insert"] };
        if range.is_object() {
            let rs = crate::lsp::offset(text, &range["start"]);
            if rs != word_start {
                v["replaceStart"] = json!(rs);
                v["snippet"] = json!(true);
                if !snippet {
                    v["insert"] = json!(insert.replace('$', "\\$"));
                }
            }
        }
        if let Some(ae) = it["additionalTextEdits"].as_array().and_then(|a| a.first())
            && ae["range"]["start"] == ae["range"]["end"]
        {
            v["additionalEdit"] = json!({ "at": crate::lsp::offset(text, &ae["range"]["start"]), "text": ae["newText"] });
        }
        let sort = it["sortText"].as_str().or(it["label"].as_str()).unwrap_or("").to_string();
        (sort, v)
    }).collect();
    let typed = before.to_lowercase();
    let mut scorer = Scorer::default();
    items.retain(|(_, v)| {
        typed.is_empty()
            || v["label"].as_str().unwrap_or("").to_lowercase().contains(&typed)
            || scorer.score(&before, v["label"].as_str().unwrap_or("")).is_some()
    });
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let items: Vec<Value> = items
        .into_iter()
        .enumerate()
        .map(|(n, (_, mut v))| {
            v["sort"] = json!(format!("{n:04}"));
            v
        })
        .collect();
    Some(json!({ "items": items, "start": word_start, "end": offset }))
}

pub fn complete(state: State<AppState>, path: String, text: String, offset: usize, explicit: bool) -> Value {
    if let Some(v) = lsp_complete(&state, &path, &text, offset, explicit) {
        return v;
    }
    let Some((lang, analysis)) = analysis_for(&state, &path, &text) else {
        return json!(null);
    };
    let cursor = utf16_to_byte(&text, offset);
    let word_suggestions = config(&state).settings.editor.word_suggestions;
    let root = project_root(&state);
    let index = state.index.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let req = complete::Request { lang, text: &text, cursor, analysis: &analysis, index: &index, explicit };
    let result = complete::complete(&req, &mut Scorer::default());
    let postfix = crate::features::postfix::complete(&lang.id, &text, cursor);
    let Some(result) = result.or_else(|| {
        postfix.as_ref().map(|p| complete::Completions { items: Vec::new(), replace: p.prefix_start..cursor })
    }) else {
        return json!(null);
    };
    let items: Vec<Value> = result
        .items
        .iter()
        .filter(|i| word_suggestions || i.kind != ItemKind::Word)
        .enumerate()
        .map(|(n, i)| {
            let kind = match i.kind {
                ItemKind::Symbol(k) => serde_json::to_value(k).unwrap_or(json!("variable")),
                ItemKind::Member => json!("field"),
                ItemKind::Keyword => json!("keyword"),
                ItemKind::Snippet => json!("snippet"),
                ItemKind::Word => json!("text"),
            };
            let mut v = json!({ "label": i.label, "kind": kind, "detail": i.detail, "insert": i.insert, "snippet": i.kind == ItemKind::Snippet, "sort": format!("{n:04}") });
            if n < 80
                && matches!(i.kind, ItemKind::Symbol(_))
                && !analysis.symbols.iter().any(|s| s.name == i.label)
                && let Some(root) = root.as_deref()
            {
                let defs = index.definitions(&i.label);
                let paths: std::collections::HashSet<&PathBuf> = defs.iter().map(|(p, _)| p).collect();
                if paths.len() == 1
                    && let Some((dp, ds)) = defs.first()
                {
                    let def_text = if matches!(lang.id.as_str(), "java" | "kotlin") { std::fs::read_to_string(dp).ok() } else { None };
                    if let Some(imp) = crate::features::autoimport::import_for(lang, &text, Path::new(&path), dp, def_text.as_deref(), ds, root) {
                        v["additionalEdit"] = json!({ "at": byte_to_utf16(&text, imp.at), "text": imp.text });
                        v["detail"] = json!(format!("{}  ·  {}", i.detail, imp.label));
                    }
                }
            }
            v
        })
        .collect();
    let mut items = items;
    if let Some(p) = postfix {
        let start = byte_to_utf16(&text, p.start);
        let base = items.len();
        items.extend(p.items.into_iter().enumerate().map(|(n, (key, detail, body))| {
            json!({ "label": key, "kind": "snippet", "detail": format!("postfix · {detail}"), "insert": body, "snippet": true, "replaceStart": start, "sort": format!("{:04}", base + n) })
        }));
    }
    json!({
        "items": items,
        "start": byte_to_utf16(&text, result.replace.start),
        "end": byte_to_utf16(&text, result.replace.end),
    })
}

fn word_at(a: &Analysis, text: &str, byte: usize) -> Option<String> {
    use crate::lang::lexer::Tok;
    a.tokens
        .iter()
        .find(|t| t.start <= byte && byte <= t.end && matches!(t.kind, Tok::Ident | Tok::Type))
        .map(|t| t.text(text).to_string())
}

fn definitions(state: &AppState, path: &str, a: &Analysis, name: &str) -> Vec<Value> {
    let mut local: Vec<Value> =
        a.symbols.iter().filter(|s| s.name == name).map(|s| sym_json(s, Some(Path::new(path)))).collect();
    if local.is_empty() {
        local = state
            .index
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .definitions(name)
            .iter()
            .take(50)
            .map(|(p, s)| sym_json(s, Some(p)))
            .collect();
    }
    local
}

pub fn hover(state: State<AppState>, path: String, text: String, offset: usize) -> Value {
    if let Some((srv, _)) = lsp_for(&state, &path, &text).filter(|(s, _)| s.has("hoverProvider"))
        && let Ok(h) = srv.request("textDocument/hover", lsp_doc(&path, &text, offset), Duration::from_millis(2000))
        && !h.is_null()
    {
        let md = crate::lsp::markdown_of(&h["contents"]);
        if !md.trim().is_empty() {
            let (sig, doc) = match md.strip_prefix("```") {
                Some(rest) => match rest.split_once("```") {
                    Some((code, tail)) => (
                        code.split_once('\n').map_or(code, |(_, c)| c).trim().to_string(),
                        tail.trim().trim_start_matches("---").trim().to_string(),
                    ),
                    None => (String::new(), md.clone()),
                },
                None => (String::new(), md.clone()),
            };
            return json!({ "name": "", "signature": sig, "doc": doc, "lsp": true });
        }
    }
    let Some((_, a)) = analysis_for(&state, &path, &text) else {
        return json!(null);
    };
    let Some(name) = word_at(&a, &text, utf16_to_byte(&text, offset)) else {
        return json!(null);
    };
    definitions(&state, &path, &a, &name).into_iter().next().unwrap_or(json!(null))
}

pub(crate) fn lsp_locations(
    state: &AppState,
    method: &str,
    cap: &str,
    path: &str,
    text: &str,
    offset: usize,
) -> Option<Vec<Value>> {
    let (srv, _) = lsp_for(state, path, text).filter(|(s, _)| s.has(cap))?;
    let mut params = lsp_doc(path, text, offset);
    if method == "textDocument/references" {
        params["context"] = json!({ "includeDeclaration": true });
    }
    let r = srv
        .request(method, params, Duration::from_secs(if method == "textDocument/references" { 30 } else { 4 }))
        .ok()?;
    let mut cache: HashMap<PathBuf, String> = HashMap::new();
    let out: Vec<Value> = crate::lsp::locations(&r).into_iter().map(|(p, range)| {
        let t = if p == Path::new(path) { text.to_string() } else { cache.entry(p.clone()).or_insert_with(|| std::fs::read_to_string(&p).unwrap_or_default()).clone() };
        let s16 = crate::lsp::offset(&t, &range["start"]);
        let e16 = crate::lsp::offset(&t, &range["end"]);
        let line = range["start"]["line"].as_u64().unwrap_or(0) as usize;
        let line_text = t.split('\n').nth(line).unwrap_or("").to_string();
        let (sb, eb) = (utf16_to_byte(&t, s16), utf16_to_byte(&t, e16));
        json!({ "path": p, "line": line + 1, "col": range["start"]["character"].as_u64().unwrap_or(0) + 1, "start16": s16, "end16": e16, "start": sb, "end": eb, "line_text": line_text, "name": t.get(sb..eb).unwrap_or("") })
    }).collect();
    Some(out)
}

pub fn definition(state: State<AppState>, path: String, text: String, offset: usize) -> Value {
    if let Some(v) = lsp_locations(&state, "textDocument/definition", "definitionProvider", &path, &text, offset)
        .filter(|v| !v.is_empty())
    {
        return json!(v);
    }
    let Some((_, a)) = analysis_for(&state, &path, &text) else {
        return json!([]);
    };
    let Some(name) = word_at(&a, &text, utf16_to_byte(&text, offset)) else {
        return json!([]);
    };
    json!(definitions(&state, &path, &a, &name))
}

pub fn word_at_offset(state: State<AppState>, path: String, text: String, offset: usize) -> Option<String> {
    let (_, a) = analysis_for(&state, &path, &text)?;
    word_at(&a, &text, utf16_to_byte(&text, offset))
}

#[derive(Serialize)]
pub struct RefOut {
    path: PathBuf,
    line: u32,
    col: u32,
    start16: usize,
    end16: usize,
    line_text: String,
    start: usize,
    end: usize,
}

pub async fn references(
    state: State<'_, AppState>,
    name: String,
    buffers: HashMap<String, String>,
    path: Option<String>,
    offset: Option<usize>,
) -> R<Vec<RefOut>> {
    if let (Some(p), Some(off)) = (&path, offset)
        && let Some(text) = buffers.get(p).cloned().or_else(|| std::fs::read_to_string(p).ok())
    {
        let st: &AppState = &state;
        if let Some(v) =
            lsp_locations(st, "textDocument/references", "referencesProvider", p, &text, off).filter(|v| !v.is_empty())
        {
            return Ok(v
                .into_iter()
                .map(|x| RefOut {
                    path: PathBuf::from(x["path"].as_str().unwrap_or("")),
                    line: x["line"].as_u64().unwrap_or(1) as u32,
                    col: x["col"].as_u64().unwrap_or(1) as u32,
                    start16: x["start16"].as_u64().unwrap_or(0) as usize,
                    end16: x["end16"].as_u64().unwrap_or(0) as usize,
                    line_text: x["line_text"].as_str().unwrap_or("").to_string(),
                    start: x["start"].as_u64().unwrap_or(0) as usize,
                    end: x["end"].as_u64().unwrap_or(0) as usize,
                })
                .collect());
        }
    }
    let root = root(&state)?;
    let buffers: HashMap<PathBuf, String> = buffers.into_iter().map(|(k, v)| (PathBuf::from(k), v)).collect();
    let texts = buffers.clone();
    let rx = index::find_references(&root, &name, buffers);
    let refs = rx.recv_timeout(Duration::from_secs(60)).map_err(|_| "search timed out".to_string())?;
    let mut cache: HashMap<PathBuf, String> = HashMap::new();
    Ok(refs
        .into_iter()
        .map(|r| {
            let text = texts.get(&r.path).cloned().unwrap_or_else(|| {
                cache
                    .entry(r.path.clone())
                    .or_insert_with(|| std::fs::read_to_string(&r.path).unwrap_or_default())
                    .clone()
            });
            RefOut {
                start16: byte_to_utf16(&text, r.start),
                end16: byte_to_utf16(&text, r.end),
                path: r.path,
                line: r.line,
                col: r.col,
                line_text: r.line_text,
                start: r.start,
                end: r.end,
            }
        })
        .collect())
}

#[derive(Deserialize)]
pub struct FileEdit {
    path: PathBuf,
    start: usize,
    end: usize,
}

pub fn rename_in_files(state: State<AppState>, edits: Vec<FileEdit>, new_name: String) -> R<usize> {
    let root = root(&state)?;
    if let Some(l) = edits.first().and_then(|e| lang::for_path(&e.path))
        && !index::is_valid_identifier(l, &new_name)
    {
        return Err(format!("`{new_name}` is not a valid name here"));
    }
    let mut by_file: HashMap<PathBuf, Vec<Reference>> = HashMap::new();
    for e in edits {
        if !e.path.starts_with(&root) {
            continue;
        }
        by_file.entry(e.path.clone()).or_default().push(Reference {
            path: e.path,
            line: 0,
            col: 0,
            start: e.start,
            end: e.end,
            line_text: String::new(),
        });
    }
    let mut changed = 0;
    for (path, mut refs) in by_file {
        refs.sort_by_key(|r| r.start);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::write(&path, index::apply_rename(&text, &refs, &new_name))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        changed += 1;
    }
    Ok(changed)
}

pub fn workspace_symbols(state: State<AppState>, query: String) -> Vec<Value> {
    state
        .index
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .search(&query, 200)
        .iter()
        .map(|(p, s, _)| sym_json(s, Some(p)))
        .collect()
}

pub fn project_files(state: State<AppState>) -> R<Vec<PathBuf>> {
    let root = root(&state)?;
    let mut out = Vec::new();
    let walker = crate::walkdir::WalkDir::new(&root).into_iter().filter_entry(|e| {
        let n = e.file_name().to_string_lossy();
        !(e.file_type().is_dir() && e.depth() > 0 && (index::SKIP_DIRS.contains(&n.as_ref()) || n.starts_with('.')))
    });
    for e in walker.flatten().filter(|e| e.file_type().is_file()) {
        out.push(e.into_path());
        if out.len() >= 50_000 {
            break;
        }
    }
    Ok(out)
}

pub fn get_config(state: State<AppState>) -> Value {
    let c = config(&state);
    let user_css = std::fs::read_to_string(c.config_dir.join("user.css")).unwrap_or_default();
    let user_js = if c.settings.allow_user_scripts {
        std::fs::read_to_string(c.config_dir.join("user.js")).unwrap_or_default()
    } else {
        String::new()
    };
    json!({ "config": c, "user_css": user_css, "user_js": user_js, "commands": COMMAND_TITLES })
}

pub fn config_file(state: State<AppState>, kind: String, language: Option<String>) -> R<String> {
    let dir = settings::config_dir();
    let (path, template): (PathBuf, String) = match kind.as_str() {
        "settings" => (dir.join("settings.json"), settings::SETTINGS_TEMPLATE.into()),
        "project" => {
            (root(&state)?.join(".cascade-ide/settings.json"), "{\n  \"editor\": { \"tab_size\": 4 }\n}\n".into())
        }
        "keybindings" => (dir.join("keybindings.json"), crate::templates::KEYBINDINGS.into()),
        "theme" => (dir.join("themes/my-theme.json"), crate::templates::THEME.into()),
        "language" => (dir.join("languages/mylang.json"), crate::templates::LANGUAGE.into()),
        "snippets" => (
            dir.join(format!("snippets/{}.json", language.unwrap_or_else(|| "global".into()))),
            crate::templates::SNIPPETS.into(),
        ),
        "css" => (dir.join("user.css"), crate::templates::USER_CSS.into()),
        "js" => (dir.join("user.js"), crate::templates::USER_JS.into()),
        _ => return Err(format!("unknown config file `{kind}`")),
    };
    settings::ensure_file(&path, &template).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

pub const COMMAND_TITLES: &[(&str, &str)] = &[
    ("file.save", "File: Save"),
    ("file.saveAll", "File: Save All"),
    ("file.close", "File: Close Editor"),
    ("file.new", "File: New File"),
    ("file.openFolder", "File: Open Folder"),
    ("view.commandPalette", "Show All Commands"),
    ("workspace.goToFile", "Go to File"),
    ("workspace.goToSymbol", "Go to Symbol in Project"),
    ("editor.outline", "Go to Symbol in File"),
    ("editor.triggerSuggest", "Trigger Suggestions"),
    ("editor.goToDefinition", "Go to Definition"),
    ("editor.findUsages", "Find Usages"),
    ("editor.rename", "Refactor: Rename Symbol"),
    ("editor.toggleComment", "Toggle Line Comment"),
    ("editor.format", "Format Document"),
    ("build.build", "Build"),
    ("build.run", "Run"),
    ("build.test", "Test"),
    ("build.release", "Release Build"),
    ("build.exportExecutable", "Export Executable"),
    ("build.exportLibrary", "Export Library (dll/so/dylib)"),
    ("build.clean", "Clean"),
    ("build.runFile", "Run Current File"),
    ("build.stop", "Stop Running Job"),
    ("debug.start", "Debug: Start"),
    ("debug.stop", "Debug: Stop"),
    ("debug.toggleBreakpoint", "Debug: Toggle Breakpoint"),
    ("view.explorer", "View: Explorer"),
    ("view.search", "View: Search Symbols"),
    ("view.git", "View: Source Control"),
    ("view.extensions", "View: Extensions"),
    ("view.toggleSide", "View: Toggle Side Bar"),
    ("view.toggleBottom", "View: Toggle Panel"),
    ("view.terminal", "View: Terminal"),
    ("view.problems", "View: Problems"),
    ("view.preview", "View: Web Preview"),
    ("view.zoomIn", "View: Zoom In"),
    ("view.zoomOut", "View: Zoom Out"),
    ("settings.open", "Preferences: Settings"),
    ("settings.openJson", "Preferences: Open Settings (JSON)"),
    ("jvm.project", "Maven / Gradle: Project Model"),
    ("extensions.new", "Extensions: New Extension"),
    ("sql.chooseSource", "SQL: Choose Data Source for SQL in Strings"),
    ("sql.injectionsHere", "Code: Show Embedded Languages in File"),
    ("extensions.docs", "Extensions: API Reference"),
    ("spring.endpoints", "Spring: Endpoints and Beans"),
    ("endpoints.show", "Endpoints: Show All HTTP Endpoints"),
    ("settings.projectSettings", "Preferences: Open Project Settings (JSON)"),
    ("settings.keybindings", "Preferences: Open Keybindings (JSON)"),
    ("settings.newTheme", "Preferences: Create Color Theme"),
    ("settings.newLanguage", "Preferences: Define a New Language"),
    ("settings.snippets", "Preferences: Edit Snippets for Current Language"),
    ("settings.userCss", "Preferences: Edit User Stylesheet"),
    ("settings.userJs", "Preferences: Edit User Script"),
    ("settings.reload", "Preferences: Reload Settings"),
    ("workspace.reindex", "Project: Rebuild Index"),
    ("editor.splitRight", "View: Split Editor Right"),
    ("editor.focusGroup1", "View: Focus First Editor Group"),
    ("editor.focusGroup2", "View: Focus Second Editor Group"),
    ("editor.focusGroup3", "View: Focus Third Editor Group"),
    ("editor.moveToNextGroup", "View: Move Editor into Next Group"),
    ("editor.closeGroup", "View: Close Editor Group"),
    ("editor.goToLine", "Go to Line"),
    ("file.reopenClosed", "File: Reopen Closed Editor"),
    ("file.closeAll", "File: Close All Editors"),
    ("view.welcome", "Help: Welcome"),
    ("search.findInFiles", "Find in Files"),
    ("search.replaceInFiles", "Replace in Files"),
    ("refactor.menu", "Refactor: Refactor This…"),
    ("refactor.extractVariable", "Refactor: Extract Variable"),
    ("refactor.extractMethod", "Refactor: Extract Method"),
    ("refactor.inlineVariable", "Refactor: Inline Variable"),
    ("refactor.safeDelete", "Refactor: Safe Delete"),
    ("code.generate", "Code: Generate…"),
    ("tools.run", "Tools: Run Project Tool…"),
    ("tools.suggestions", "Tools: Show Suggestions"),
    ("tools.refresh", "Tools: Rescan Project Toolsets"),
    ("localHistory.show", "Local History: Show History for File"),
    ("localHistory.showProject", "Local History: Show Project History"),
    ("localHistory.label", "Local History: Put Label"),
    ("todo.show", "View: TODO"),
    ("keymap.select", "Preferences: Keymap"),
    ("code.optimizeImports", "Code: Optimize Imports"),
    ("code.inspect", "Code: Inspect Code (Project)"),
    ("hierarchy.calls", "Navigate: Call Hierarchy"),
    ("hierarchy.types", "Navigate: Type Hierarchy"),
    ("terminal.new", "Terminal: New Terminal"),
    ("terminal.newWithShell", "Terminal: New Terminal with Shell…"),
    ("terminal.split", "Terminal: Split Right"),
    ("terminal.find", "Terminal: Find"),
    ("terminal.history", "Terminal: Command History"),
    ("terminal.complete", "Terminal: Complete Command"),
    ("terminal.copyLastOutput", "Terminal: Copy Last Command Output"),
    ("terminal.clear", "Terminal: Clear Buffer"),
    ("terminal.rename", "Terminal: Rename Session"),
    ("terminal.runAnything", "Run Anything…"),
    ("terminal.openAtFile", "Terminal: Open in Current File's Folder"),
    ("http.run", "HTTP Client: Run Request at Cursor"),
    ("http.runAll", "HTTP Client: Run All Requests in File"),
    ("http.selectEnv", "HTTP Client: Select Environment"),
    ("http.copyCurl", "HTTP Client: Copy Request as cURL"),
    ("http.fromCurl", "HTTP Client: Convert cURL to Request"),
    ("http.new", "HTTP Client: New Request File"),
    ("http.showResponse", "HTTP Client: Show Last Response"),
    ("http.resetSession", "HTTP Client: Clear Cookies and Variables"),
    ("test.runAtCursor", "Test: Run Test at Cursor"),
    ("test.runFile", "Test: Run Tests in Current File"),
    ("test.runAll", "Test: Run All Tests"),
    ("test.rerun", "Test: Rerun Last Run"),
    ("test.rerunFailed", "Test: Rerun Failed Tests"),
    ("test.showResults", "Test: Show Results"),
    ("test.toggleAuto", "Test: Toggle Auto-Test on Save"),
    ("test.coverageFile", "Test: Run Current File with Coverage"),
    ("test.coverageAll", "Test: Run All Tests with Coverage"),
    ("test.hideCoverage", "Test: Hide Coverage"),
    ("test.generate", "Test: Generate Test for Current Function"),
    ("run.context", "Run: Run Context Configuration"),
    ("run.configurations", "Run: Run Configurations…"),
    ("git.operations", "Git: VCS Operations…"),
    ("git.branches", "Git: Branches…"),
    ("git.newBranch", "Git: New Branch…"),
    ("git.fileHistory", "Git: Show History for Current File"),
    ("git.lineHistory", "Git: Show Commit for Current Line"),
    ("git.annotate", "Git: Annotate (Blame)"),
    ("git.log", "Git: Log…"),
    ("git.stash", "Git: Stash Changes…"),
    ("git.stashes", "Git: Stashes…"),
    ("git.cherryPick", "Git: Cherry-Pick…"),
    ("git.amend", "Git: Amend Last Commit…"),
    ("git.conflicts", "Git: Resolve Conflicts…"),
    ("git.continue", "Git: Continue Merge/Rebase/Cherry-Pick"),
    ("git.abort", "Git: Abort Merge/Rebase/Cherry-Pick"),
    ("scratch.new", "Scratch: New Scratch File…"),
    ("scratch.list", "Scratch: Open Scratch File…"),
    ("scratch.fromSelection", "Scratch: New Scratch from Selection"),
    ("code.findDuplicates", "Code: Locate Duplicates in Project"),
    ("refactor.changeSignature", "Refactor: Change Signature…"),
    ("refactor.move", "Refactor: Move File or Folder (update imports)…"),
    ("refactor.inlineMethod", "Refactor: Inline Method"),
    ("search.structural", "Search Structurally…"),
    ("project.structure", "File: Project Structure (Modules, Dependencies, SDKs)"),
    ("python.selectInterpreter", "Python: Select Interpreter / Virtualenv / Conda…"),
    ("python.runCell", "Python: Run Cell (# %%)"),
    ("python.runCellAndAdvance", "Python: Run Cell and Advance"),
    ("python.console", "Python: Open Console"),
    ("editor.runSelectionInConsole", "Run Selection in Console"),
    ("packages.manage", "Packages: Install, Upgrade, Remove or List…"),
    ("run.frameworks", "Run: Framework Targets (Django, Flask, FastAPI, scripts, Docker)…"),
    ("search.structuralReplace", "Replace Structurally…"),
    ("search.structuralTemplates", "Structural Search: Saved Templates…"),
    ("refactor.changeVisibility", "Refactor: Change Visibility…"),
    ("refactor.changeReturnType", "Refactor: Change Return Type…"),
    ("refactor.extractInterface", "Refactor: Extract Interface / Trait…"),
    ("refactor.extractSuperclass", "Refactor: Extract Superclass…"),
    ("refactor.pullUp", "Refactor: Pull Members Up…"),
    ("refactor.pushDown", "Refactor: Push Members Down…"),
    ("refactor.parameterObject", "Refactor: Introduce Parameter Object…"),
    ("refactor.convertLambda", "Refactor: Convert Lambda ↔ Function / Anonymous Class"),
    ("refactor.extractField", "Refactor: Extract Field…"),
    ("refactor.renameFile", "Refactor: Rename File (update imports)…"),
    ("code.quickFix", "Show Quick Fixes and Intention Actions"),
    ("diagram.dependencies", "Diagrams: Dependency Graph and Circular Dependencies"),
    ("template.surround", "Surround With…"),
    ("nav.searchEverywhere", "Search Everywhere"),
    ("debug.start", "Debug: Start / Continue"),
    ("profile.start", "Profiler: Profile Program (CPU / Memory / JFR / Valgrind)…"),
    ("profile.open", "Profiler: Open Snapshot…"),
    ("profile.compare", "Profiler: Compare Snapshots…"),
    ("perf.monitor", "Help: System Monitor (Memory, CPU, Index)"),
    ("perf.logs", "Help: Show Log"),
    ("perf.invalidateCaches", "File: Invalidate Caches and Rebuild Index"),
    ("debug.attach", "Debug: Attach to Process…"),
    ("debug.stop", "Debug: Stop"),
    ("debug.restart", "Debug: Restart"),
    ("debug.continue", "Debug: Resume"),
    ("debug.pause", "Debug: Pause"),
    ("debug.stepOver", "Debug: Step Over"),
    ("debug.stepInto", "Debug: Step Into"),
    ("debug.smartStepInto", "Debug: Smart Step Into"),
    ("debug.stepOut", "Debug: Step Out"),
    ("debug.runToCursor", "Debug: Run to Cursor"),
    ("debug.dropFrame", "Debug: Drop Frame"),
    ("debug.evaluate", "Debug: Evaluate Expression…"),
    ("debug.toggleBreakpoint", "Debug: Toggle Line Breakpoint"),
    ("debug.editBreakpoint", "Debug: Edit Breakpoint (Condition, Hit Count, Log)…"),
    ("debug.functionBreakpoint", "Debug: Add Method/Function Breakpoint…"),
    ("debug.muteBreakpoints", "Debug: Mute / Unmute Breakpoints"),
    ("debug.removeAllBreakpoints", "Debug: Remove All Breakpoints"),
    ("debug.addWatch", "Debug: Add Watch…"),
    ("editor.keyMode", "Editor: Key Mode (Default / Vim / Emacs)…"),
    ("build.rebuild", "Build: Rebuild Project"),
    ("build.toggleAuto", "Build: Toggle Build on Save"),
    ("run.editConfigurations", "Run: Edit Configurations"),
    ("run.addConfiguration", "Run: Add Configuration…"),
    ("run.rerunLast", "Run: Rerun Last Configuration"),
    ("editor.toggleVim", "Editor: Toggle Vim Mode"),
    ("nav.back", "Navigate Back"),
    ("nav.forward", "Navigate Forward"),
    ("nav.recentFiles", "Recent Files…"),
    ("nav.recentLocations", "Recent Locations…"),
    ("nav.lastEdit", "Last Edit Location"),
    ("nav.switcher", "Switcher: Open Files…"),
    ("nav.toggleBookmark", "Toggle Bookmark"),
    ("nav.toggleBookmarkMnemonic", "Toggle Bookmark with Mnemonic…"),
    ("nav.bookmarks", "Show Bookmarks…"),
    ("nav.favorites", "Favorites…"),
    ("nav.goToTest", "Go to Test / Subject"),
    ("nav.goToRelated", "Go to Related Symbol / Header ↔ Source"),
    ("nav.goToImplementation", "Go to Implementation(s)"),
    ("nav.goToSuper", "Go to Super Class / Method"),
    ("nav.goToSubclass", "Go to Subclass"),
    ("nav.fileStructure", "File Structure"),
    ("nav.goToTypeDeclaration", "Go to Type Declaration"),
    ("tabs.togglePin", "Pin / Unpin Tab"),
    ("template.insert", "Insert Live Template…"),
    ("template.editLive", "Templates: Edit Live Templates"),
    ("template.newFile", "New File from Template…"),
    ("template.editFileTemplates", "Templates: Edit File Templates"),
    ("emmet.expand", "Emmet: Expand Abbreviation"),
    ("editor.joinLines", "Join Lines"),
    ("editor.splitLine", "Split Line"),
    ("editor.completeStatement", "Complete Current Statement"),
    ("editor.camelNext", "Move Caret to Next Word (CamelHumps)"),
    ("editor.camelPrev", "Move Caret to Previous Word (CamelHumps)"),
    ("editor.camelSelectNext", "Select to Next Word (CamelHumps)"),
    ("editor.camelSelectPrev", "Select to Previous Word (CamelHumps)"),
    ("editor.quickDefinition", "Quick Definition"),
    ("editor.cyclicExpandWord", "Cyclic Expand Word"),
    ("editor.quickDoc", "Quick Documentation"),
    ("rust.cargo", "Rust: Cargo…"),
    ("cpp.templates", "C++: Templates in Project…"),
    ("cpp.instantiations", "C++: Show Template Instantiations"),
    ("cpp.includes", "C/C++: Include Hierarchy and Cycles"),
    ("lsp.servers", "Language Servers…"),
    ("lsp.restart", "Language Servers: Restart"),
    ("lsp.implementation", "Go to Implementation (language server)"),
    ("lsp.typeDefinition", "Go to Type Definition"),
    ("lsp.declaration", "Go to Declaration"),
    ("editor.parameterInfo", "Parameter Info"),
    ("db.view", "Database"),
    ("db.newSource", "Database: New Data Source…"),
    ("db.console", "Database: Open Query Console…"),
    ("db.detect", "Database: Detect Data Sources in Project"),
    ("db.services", "Services: Message Queues & Config (RabbitMQ, Kafka, MQTT, Consul, etcd, Nacos)…"),
    ("db.previewFile", "Database: Preview Data File (Parquet, CSV, JSON, XLSX)…"),
    ("db.transfer", "Database: Copy Table Between Data Sources…"),
    ("db.compareData", "Database: Compare Table Data and Generate Sync Script…"),
    ("db.importConnections", "Database: Import Connections from DBeaver / Navicat…"),
    ("db.exportSources", "Database: Export Connections (Encrypted)…"),
    ("db.importSources", "Database: Import Connections (Encrypted)…"),
    ("dev.start", "Dev Server: Start (HMR, TS/JSX, npm packages)…"),
    ("dev.stop", "Dev Server: Stop"),
    ("dev.open", "Dev Server: Open in Browser Window"),
    ("dev.bundleReport", "Web: Bundle Size Report"),
    ("project.newWeb", "New Web Project (Vite templates)…"),
    ("forge.signIn", "Git: Sign In to Hosting Service (GitHub, GitLab, Gitea, Bitbucket)…"),
    ("forge.pulls", "Git: Pull / Merge Requests…"),
    ("forge.createPull", "Git: Create Pull / Merge Request…"),
    ("forge.issues", "Git: Issues…"),
    ("forge.checks", "Git: CI Checks for Current Commit"),
    ("forge.runs", "Git: Pipelines / Workflow Runs…"),
    ("forge.copyLink", "Git: Copy Link to Line on Hosting Service"),
    ("forge.openOnWeb", "Git: Open File on Hosting Service"),
    ("forge.snippet", "Git: Create Gist / Snippet from Selection"),
    ("git.clone", "Git: Clone Repository…"),
    ("debug.hotSwap", "Debug: Reload Changed Classes (HotSwap)"),
    ("nav.goToGenerated", "Go to Generated Code"),
    ("file.newWindow", "New Window"),
    ("file.openInNewWindow", "Open Folder in New Window…"),
    ("window.detachEditor", "Open Editor in New Window"),
    ("refactor.extractDelegate", "Extract Delegate…"),
    ("refactor.typeMigration", "Type Migration…"),
    ("refactor.replaceInheritance", "Replace Inheritance with Delegation…"),
    ("hierarchy.methods", "Method Hierarchy"),
    ("rust.features", "Rust: Select Cargo Features…"),
    ("rust.expand", "Rust: Expand Macros (cargo expand)"),
    ("run.sanitizer", "Run with Sanitizer…"),
    ("deps.unused", "Find Unused Dependencies"),
    ("tools.sshKeys", "SSH Keys…"),
    ("tools.credentials", "Credentials (System Keychain)…"),
    ("git.merge3", "Git: Three-Way Merge Conflicted File"),
    ("notebook.open", "Open as Notebook"),
    ("file.synchronize", "File: Synchronize"),
    ("code.cleanup", "Code Cleanup"),
    ("code.rearrange", "Rearrange Code"),
    ("diagram.classes", "Diagrams: Class Diagram (UML)"),
    ("diagram.callers", "Diagrams: Call Diagram for Current Function"),
    ("diagram.typeHierarchy", "Diagrams: Type Hierarchy Diagram"),
    ("arch.rules", "Architecture: Edit Dependency Rules…"),
    ("code.configureInspections", "Code: Configure Inspections…"),
    ("code.analyzeProject", "Code: Analyze Project (Bugs, Security, Style)"),
    ("security.scanProject", "Security: Scan Project for Secrets and Unsafe Code"),
    ("security.auditDependencies", "Security: Audit Dependencies for Vulnerabilities"),
    ("refactor.introduceParameter", "Refactor: Introduce Parameter…"),
    ("refactor.introduceConstant", "Refactor: Introduce Constant…"),
    ("util.utilities", "Utilities: All Developer Utilities…"),
    ("diff.clipboard", "Compare with Clipboard"),
    ("diff.withSaved", "Compare with Saved File"),
    ("diff.files", "Compare Files…"),
    ("diff.folders", "Compare Folders…"),
    ("diff.createPatch", "Create Patch…"),
    ("diff.applyPatch", "Apply Patch…"),
    ("diff.revertPatch", "Revert Patch…"),
    ("localHistory.recoverDeleted", "Local History: Recover Deleted File…"),
    ("util.jsonFormat", "Utilities: Format JSON"),
    ("util.jsonMinify", "Utilities: Minify JSON"),
    ("util.jsonViewer", "Utilities: JSON Viewer"),
    ("util.jsonEscape", "Utilities: Escape as JSON String"),
    ("util.jsonUnescape", "Utilities: Unescape JSON String"),
    ("util.xmlFormat", "Utilities: Format XML"),
    ("util.yamlFormat", "Utilities: Format YAML"),
    ("util.base64Encode", "Utilities: Base64 Encode"),
    ("util.base64Decode", "Utilities: Base64 Decode"),
    ("util.urlEncode", "Utilities: URL Encode"),
    ("util.urlDecode", "Utilities: URL Decode"),
    ("util.htmlEscape", "Utilities: HTML Escape"),
    ("util.htmlUnescape", "Utilities: HTML Unescape"),
    ("util.uuid", "Utilities: Insert UUID"),
    ("util.timestamp", "Utilities: Convert Timestamp"),
    ("util.isoDate", "Utilities: Insert ISO Date"),
    ("util.jwt", "Utilities: Decode JWT"),
    ("util.regexTester", "Utilities: Regex Tester"),
    ("util.hexViewer", "Utilities: Hex Viewer"),
    ("util.encoding", "File: Encoding…"),
    ("util.lineEndings", "File: Line Endings…"),
    ("util.fileInfo", "File: File Information"),
    ("util.count", "Utilities: Count Characters and Words"),
    ("util.sortLines", "Edit: Sort Lines"),
    ("util.uniqueLines", "Edit: Remove Duplicate Lines"),
    ("util.reverseLines", "Edit: Reverse Lines"),
    ("util.upperCase", "Edit: To Upper Case"),
    ("util.lowerCase", "Edit: To Lower Case"),
    ("util.camelCase", "Edit: To camelCase"),
    ("util.snakeCase", "Edit: To snake_case"),
    ("code.findDuplicatesInFile", "Code: Locate Duplicates of Current File"),
];

#[derive(Serialize, Clone)]
struct JobLines {
    id: u32,
    lines: Vec<(bool, String)>,
}

pub(crate) type Capture = std::sync::Arc<Mutex<String>>;

fn watch_job(app: AppHandle, id: u32, mut job: Job, label: String, state_jobs: bool, capture: Option<Capture>) -> Job {
    let rx = std::mem::replace(&mut job.rx, std::sync::mpsc::channel().1);
    std::thread::spawn(move || {
        let mut kept = String::new();
        let mut batch: Vec<(bool, String)> = Vec::new();
        let mut last = Instant::now();
        let mut code = None;
        loop {
            match rx.recv_timeout(Duration::from_millis(30)) {
                Ok(Output::Stdout(l)) => batch.push((false, l)),
                Ok(Output::Stderr(l)) => batch.push((true, l)),
                Ok(Output::Exited(c)) => {
                    code = Some(c);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if !batch.is_empty() && (last.elapsed() > Duration::from_millis(30) || batch.len() > 500 || code.is_some())
            {
                if let Some(c) = &capture {
                    let mut c = c.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    for (_, l) in &batch {
                        if c.len() < 32 * 1024 * 1024 {
                            c.push_str(l);
                            c.push('\n');
                        }
                    }
                }
                for (_, l) in &batch {
                    if kept.len() < MAX_KEPT_OUTPUT {
                        kept.push_str(l);
                        kept.push('\n');
                    }
                }
                app.emit("job-output", JobLines { id, lines: std::mem::take(&mut batch) });
                last = Instant::now();
            }
            if code.is_some() && batch.is_empty() {
                break;
            }
        }
        let problems: Vec<Value> = diagnostics::parse(&kept)
            .into_iter()
            .map(|d| {
                let explanation = diagnostics::explain(&d);
                json!({ "diagnostic": d, "explanation": explanation })
            })
            .collect();
        let frames = diagnostics::stack_trace(&kept);
        app.emit(
            "job-exit",
            json!({ "id": id, "code": code.flatten(), "problems": problems, "frames": frames, "label": label }),
        );
        if state_jobs && let Some(state) = app.try_state::<AppState>() {
            state.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        }
    });
    job
}

fn sandbox_of(c: &Config) -> (Sandbox, bool) {
    (
        if c.settings.security.strict_sandbox { Sandbox::Strict } else { Sandbox::Standard },
        c.settings.security.allow_network,
    )
}

fn start_job(app: &AppHandle, state: &AppState, cmd: String, label: &str, cwd: &Path, sandbox: Option<Sandbox>) -> u32 {
    start_job_with(app, state, cmd, label, cwd, sandbox, None)
}

pub(crate) fn start_job_with(
    app: &AppHandle,
    state: &AppState,
    cmd: String,
    label: &str,
    cwd: &Path,
    sandbox: Option<Sandbox>,
    capture: Option<Capture>,
) -> u32 {
    start_job_env(app, state, cmd, label, cwd, sandbox, capture, &[])
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_job_env(
    app: &AppHandle,
    state: &AppState,
    cmd: String,
    label: &str,
    cwd: &Path,
    sandbox: Option<Sandbox>,
    capture: Option<Capture>,
    env: &[(String, String)],
) -> u32 {
    let c = config(state);
    let (sb, net) = sandbox_of(&c);
    let id = next_id(state);
    log_line(&format!("job {id} [{label}] {cmd}"));
    let job = process::spawn(
        &cmd,
        cwd,
        sandbox.unwrap_or(sb),
        net,
        &[toolchain::fast_build_env(cwd), env.to_vec()].concat(),
        true,
    );
    app.emit("job-start", json!({ "id": id, "label": label, "command": cmd, "sandbox": format!("{:?}", sandbox.unwrap_or(sb)), "speed": toolchain::speed_report() }));
    let job = watch_job(app.clone(), id, job, label.to_string(), true, capture);
    state.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, job);
    id
}

pub(crate) fn index_definitions(state: &AppState, name: &str) -> Vec<(PathBuf, crate::lang::analyze::Symbol)> {
    state.index.lock().unwrap_or_else(std::sync::PoisonError::into_inner).definitions(name)
}

pub(crate) fn invalidate_config(state: &AppState) {
    *state.config.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

pub(crate) fn current_settings(state: &AppState) -> crate::settings::Settings {
    config(state).settings
}

pub(crate) fn project_root(state: &AppState) -> Option<PathBuf> {
    state.root.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

pub(crate) fn start_tool_job(
    app: &AppHandle,
    state: &AppState,
    cmd: String,
    label: &str,
    cwd: &Path,
    env: Vec<(String, String)>,
) -> u32 {
    let id = next_id(state);
    let job = process::spawn(&cmd, cwd, Sandbox::Standard, true, &env, false);
    app.emit("job-start", json!({ "id": id, "label": label, "command": cmd, "sandbox": "Standard", "speed": "" }));
    let job = watch_job(app.clone(), id, job, label.to_string(), true, None);
    state.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, job);
    id
}

fn action_of(name: &str) -> Option<Action> {
    Some(match name {
        "build" => Action::Build,
        "run" => Action::Run,
        "test" => Action::Test,
        "release" => Action::Release,
        "exportExecutable" => Action::ExportExecutable,
        "exportLibrary" => Action::ExportLibrary,
        "clean" => Action::Clean,
        "rebuild" => Action::Rebuild,
        _ => return None,
    })
}

pub fn run_action(
    app: AppHandle,
    state: State<AppState>,
    action: String,
    target: Option<String>,
    file: Option<String>,
) -> R<u32> {
    let root = root(&state)?;
    let act = action_of(&action).ok_or_else(|| format!("unknown action {action}"))?;
    let c = config(&state);
    if let Some(bs) = toolchain::detect(&root) {
        let cmd = bs
            .command(act, target.as_deref().unwrap_or(""))
            .ok_or_else(|| format!("{} has no {} step", bs.name, act.label()))?;
        return Ok(start_job(&app, &state, cmd, &format!("{} · {}", bs.name, act.label()), &root, None));
    }
    let file = file.ok_or("no project build file found; open a file to run it directly")?;
    let path = PathBuf::from(&file);
    let lang_id = lang::for_path(&path).map(|l| l.id.clone());
    let custom = lang_id.as_deref().and_then(|id| c.settings.languages.get(id)).and_then(|l| match act {
        Action::Build => l.build.clone(),
        _ => l.run.clone(),
    });
    let tool = languages::detect(&path);
    let label = format!("{} · {}", tool.map_or("File", |l| l.name), act.label());
    let cwd = path.parent().map(Path::to_path_buf).unwrap_or(root.clone());
    if custom.is_none()
        && matches!(act, Action::Run | Action::Build)
        && let Some(spec) = tool.and_then(|l| buildcache::for_language(l.name))
    {
        let plan = buildcache::plan(spec, &path, &root)?;
        let cmd = match (act, &plan.compile) {
            (Action::Run, _) => plan.run_command(),
            (_, Some(c)) => c.clone(),
            (_, None) => {
                app.emit("toast", format!("{label}: up to date, nothing changed since the last build"));
                return Ok(0);
            }
        };
        let label = if plan.compile.is_none() { format!("{label} (cached build)") } else { label };
        let cmd = if cwd == root {
            cmd
        } else {
            let cd = if cfg!(windows) { "cd /d" } else { "cd" };
            format!("{cd} {} && {cmd}", languages::shell_quote(&cwd.to_string_lossy()))
        };
        return Ok(start_job(&app, &state, cmd, &label, &root, None));
    }
    let template = match act {
        Action::ExportLibrary => tool.and_then(|l| l.shared_lib).map(str::to_string),
        _ => custom.or_else(|| tool.and_then(|l| l.run_file).map(str::to_string)),
    }
    .ok_or("Cascade IDE doesn't know how to run this file type; add a \"run\" command for it in settings.json")?;
    let cmd = languages::fill_template(&template, &path);
    Ok(start_job(&app, &state, cmd, &label, &cwd, None))
}

pub fn run_task(app: AppHandle, state: State<AppState>, name: String) -> R<u32> {
    let root = root(&state)?;
    let task = config(&state)
        .settings
        .tasks
        .into_iter()
        .find(|t| t.name == name)
        .ok_or_else(|| format!("no task `{name}`"))?;
    Ok(start_job(&app, &state, task.command, &format!("Task · {}", task.name), &root, None))
}

pub fn run_shell(app: AppHandle, state: State<AppState>, command: String, label: String) -> R<u32> {
    let root = root(&state)?;
    Ok(start_job(&app, &state, command, &label, &root, None))
}

pub fn ui_log(level: String, message: String) {
    eprintln!("[ui {level}] {message}");
    log_line(&format!("[ui {level}] {message}"));
}

static LOG: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

pub(crate) fn log_line(line: &str) {
    let mut l = LOG.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    l.push_back(format!("{} {line}", crate::features::http::iso_time(secs)));
    while l.len() > 2000 {
        l.pop_front();
    }
}

pub fn app_logs() -> Vec<String> {
    LOG.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().cloned().collect()
}

fn process_usage() -> (u64, f64, usize) {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let field = |k: &str| {
            status
                .lines()
                .find_map(|l| l.strip_prefix(k))
                .map(|v| v.split_whitespace().next().unwrap_or("0").parse::<u64>().unwrap_or(0))
                .unwrap_or(0)
        };
        let rss = field("VmRSS:") * 1024;
        let threads = field("Threads:") as usize;
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
        let after = stat.rsplit_once(')').map(|x| x.1).unwrap_or("");
        let f: Vec<&str> = after.split_whitespace().collect();
        let ticks = f.get(11).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0)
            + f.get(12).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        static PREV: std::sync::Mutex<Option<(u64, Instant)>> = std::sync::Mutex::new(None);
        let mut prev = PREV.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        let cpu = match *prev {
            Some((t, at)) if now > at => {
                ((ticks.saturating_sub(t)) as f64 / 100.0) / now.duration_since(at).as_secs_f64() * 100.0
            }
            _ => 0.0,
        };
        *prev = Some((ticks, now));
        (rss, cpu, threads)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-o", "pcpu=", "-p", &std::process::id().to_string()])
            .output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut it = text.split_whitespace();
        let rss = it.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0) * 1024;
        let cpu = it.next().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
        (rss, cpu, 0)
    }
}

pub fn sys_stats(state: State<AppState>) -> Value {
    let (rss, cpu, threads) = process_usage();
    let idx = state.index.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    json!({
        "rss_bytes": rss,
        "cpu_percent": cpu,
        "threads": threads,
        "jobs": state.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len(),
        "debug_sessions": 0,
        "indexed_files": idx.file_count(),
        "indexed_symbols": idx.symbol_count(),
        "indexing": idx.indexing,
        "analysis_cache": state.analysis_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len(),
    })
}

pub fn invalidate_caches(app: AppHandle, state: State<AppState>) -> R<()> {
    state.analysis_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    invalidate_config(&state);
    log_line("caches invalidated");
    if let Some(root) = project_root(&state) {
        start_index(&app, &state, &root);
    }
    Ok(())
}

pub fn initial_folder() -> Option<String> {
    let p = PathBuf::from(std::env::args().nth(1)?);
    p.is_dir().then(|| p.canonicalize().unwrap_or(p).to_string_lossy().into_owned())
}

pub fn new_window(folder: Option<String>) -> R<()> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    if let Some(f) = folder {
        let p = PathBuf::from(&f);
        if !p.is_dir() {
            return Err(format!("{f} is not a folder"));
        }
        cmd.arg(p);
    }
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

pub fn detach_window(app: AppHandle, state: State<AppState>, path: String) -> R<()> {
    if !Path::new(&path).is_file() {
        return Err(format!("{path} is not a file"));
    }
    let enc = |s: &str| -> String {
        s.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect()
    };
    let root = project_root(&state).map(|r| format!("&root={}", enc(&r.to_string_lossy()))).unwrap_or_default();
    let label = format!(
        "editor-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
    );
    let title = format!(
        "Cascade IDE — {}",
        Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    );
    app.create_window(
        &label,
        json!({ "url": format!("index.html?open={}{root}", enc(&path)), "title": title, "width": 1000, "height": 760 }),
    )
}

pub fn job_input(state: State<AppState>, id: u32, line: String) -> bool {
    state.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).is_some_and(|j| j.send_line(&line))
}

pub fn kill_job(state: State<AppState>, id: u32) {
    if let Some(j) = state.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id) {
        j.kill();
    }
}

#[derive(Deserialize)]
pub struct Breakpoint {
    path: PathBuf,
    line: usize,
}

pub fn debug_start(app: AppHandle, state: State<AppState>, file: String, breakpoints: Vec<Breakpoint>) -> R<Value> {
    let root = root(&state)?;
    let path = PathBuf::from(&file);
    let c = config(&state);
    let lang_id = lang::for_path(&path).map(|l| l.id.clone());
    let custom = lang_id.as_deref().and_then(|id| c.settings.languages.get(id)).and_then(|l| l.debug.clone());
    let cmd = custom
        .map(|t| languages::fill_template(&t, &path))
        .or_else(|| {
            toolchain::detect(&root)
                .filter(|b| b.name == "Cargo")
                .and_then(|_| debug::cargo_package_name(&root))
                .map(|name| format!("cargo build && rust-gdb -q target/debug/{name}"))
        })
        .or_else(|| languages::detect(&path).and_then(|l| l.debug).map(|t| languages::fill_template(t, &path)))
        .ok_or("no debugger is configured for this language; set \"debug\" for it in settings.json")?;
    let dbg = Debugger::from_command(&cmd).ok_or("unrecognized debugger command")?;
    if let Some((old, _)) = state.debug.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
        && let Some(j) = state.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&old)
    {
        j.kill();
    }
    let id = start_job(&app, &state, cmd.clone(), "Debug", &root, None);
    let bps: Vec<(PathBuf, usize)> = breakpoints.into_iter().map(|b| (b.path, b.line)).collect();
    let startup = dbg.startup(&bps);
    if let Some(j) = state.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id) {
        for c in &startup {
            j.send_line(c);
        }
    }
    *state.debug.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id, dbg));
    let buttons: Vec<Value> = dbg.buttons().iter().map(|(l, c)| json!({"label": l, "command": c})).collect();
    Ok(json!({ "id": id, "command": cmd, "startup": startup, "buttons": buttons }))
}

pub fn git_status(state: State<AppState>) -> R<Value> {
    let root = root(&state)?;
    let out = ::git::cli::run(&root, ["status", "--porcelain=v1", "-b", "-z"].map(String::from).to_vec(), &[]);
    if !out.success() {
        return Ok(json!({ "repo": false }));
    }
    let text = out.text();
    let mut branch = String::new();
    let mut files = Vec::new();
    let mut parts = text.split('\0').filter(|p| !p.is_empty());
    while let Some(p) = parts.next() {
        if let Some(b) = p.strip_prefix("## ") {
            branch = b.to_string();
            continue;
        }
        if p.len() < 4 {
            continue;
        }
        let (code, file) = (&p[..2], &p[3..]);
        if code.starts_with('R') {
            parts.next();
        }
        files.push(json!({ "code": code, "path": root.join(file) }));
    }
    Ok(json!({ "repo": true, "branch": branch, "files": files }))
}

pub fn git_head_text(state: State<AppState>, path: String) -> R<String> {
    let root = root(&state)?;
    let rel = Path::new(&path).strip_prefix(&root).map_err(|_| "file is outside the project")?;
    let spec = format!("HEAD:{}", rel.to_string_lossy().replace('\\', "/"));
    let out = ::git::cli::run(&root, vec!["show".into(), spec], &[]);
    if out.success() { Ok(out.text()) } else { Ok(String::new()) }
}

pub fn git(
    app: AppHandle,
    state: State<AppState>,
    op: String,
    message: Option<String>,
    path: Option<String>,
) -> R<u32> {
    let root = root(&state)?;
    let q = languages::shell_quote;
    let cmd = match op.as_str() {
        "status" => "git status --short --branch".to_string(),
        "log" => "git --no-pager log --oneline --graph --decorate -30".to_string(),
        "diff" => "git --no-pager diff --stat".to_string(),
        "pull" => "git pull --ff-only".to_string(),
        "push" => "git push".to_string(),
        "fetch" => "git fetch --all --prune".to_string(),
        "init" => "git init".to_string(),
        "commit" => {
            let m = message.filter(|m| !m.trim().is_empty()).ok_or("write a commit message first")?;
            format!("git add -A && git commit -m {}", q(&m))
        }
        "stage" => format!("git add -- {}", q(&path.ok_or("no file")?)),
        "unstage" => format!("git restore --staged -- {}", q(&path.ok_or("no file")?)),
        "discard" => format!("git restore -- {}", q(&path.ok_or("no file")?)),
        _ => return Err(format!("unknown git operation {op}")),
    };
    Ok(start_job(&app, &state, cmd, &format!("Git · {op}"), &root, Some(Sandbox::Standard)))
}

#[derive(Serialize)]
pub struct PtyInfo {
    id: u32,
    name: String,
    shell: String,
    cwd: PathBuf,
    integration: bool,
}

pub fn pty_open(
    app: AppHandle,
    state: State<AppState>,
    cols: u16,
    rows: u16,
    shell: Option<String>,
    cwd: Option<String>,
) -> R<PtyInfo> {
    let ts = config(&state).settings.terminal;
    let root = state.root.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let start = if ts.start_dir.is_empty() {
        root.clone()
    } else {
        let p = PathBuf::from(&ts.start_dir);
        Some(if p.is_absolute() { p } else { root.clone().unwrap_or_default().join(p) })
    };
    let cwd = cwd
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or(start.filter(|p| p.is_dir()))
        .or(home)
        .unwrap_or_else(|| PathBuf::from("."));
    let pref = shell.unwrap_or_else(|| ts.shell.clone());
    let launch =
        crate::features::terminal::launch(&pref, if pref == ts.shell { &ts.args } else { &[] }, ts.shell_integration)?;
    let mut env = toolchain::fast_build_env(&cwd);
    env.extend(launch.env.iter().cloned());
    env.extend(ts.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    let id = next_id(&state);
    let (a1, a2) = (app.clone(), app.clone());
    let pty = Pty::open(
        &cwd,
        cols,
        rows,
        Some(launch.program.clone()),
        &launch.args,
        &env,
        move |data| {
            a1.emit("pty-data", json!({ "id": id, "data": data }));
        },
        move || {
            a2.emit("pty-exit", json!({ "id": id }));
        },
    )?;
    state.ptys.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, pty);
    Ok(PtyInfo { id, name: launch.name, shell: launch.program, cwd, integration: launch.integration })
}

pub fn pty_write(state: State<AppState>, id: u32, data: String) -> R<()> {
    state
        .ptys
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_mut(&id)
        .ok_or("terminal closed")?
        .write(&data)
}

pub fn pty_resize(state: State<AppState>, id: u32, cols: u16, rows: u16) -> R<()> {
    state
        .ptys
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&id)
        .ok_or("terminal closed")?
        .resize(cols, rows)
}

pub fn pty_kill(state: State<AppState>, id: u32) {
    if let Some(mut p) = state.ptys.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id) {
        p.kill();
    }
}

pub fn preview_url(state: State<AppState>, path: Option<String>) -> R<String> {
    let root = root(&state)?;
    let mut guard = state.preview.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.as_ref().is_none_or(|s| !root.starts_with(&s.root)) {
        *guard = Some(preview::Server::start(&root).map_err(|e| e.to_string())?);
    }
    let server = guard.as_ref().unwrap();
    let file = path.map(PathBuf::from).unwrap_or_else(|| root.clone());
    Ok(server.url_for(&file.canonicalize().unwrap_or(file)))
}

pub fn open_window(app: AppHandle, url: String) -> R<()> {
    let parsed: url::Url = url.parse().map_err(|e| format!("{url}: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("only http and https pages can be opened".into());
    }
    let label = format!(
        "preview-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
    );
    // No capability names `preview-*`, so the page cannot call the IDE's commands.
    app.create_window(&label, json!({ "url": parsed.as_str(), "title": format!("Cascade IDE Preview — {url}"), "width": 1100, "height": 800 }))
}

pub fn markdown_html(text: String) -> String {
    crate::markdown::render_html(&text)
}

pub fn json_format(text: String, minify: bool) -> R<String> {
    if minify { crate::markdown::json_minify(&text) } else { crate::markdown::json_pretty(&text) }
}

#[derive(Serialize)]
pub struct ExtensionInfo {
    name: String,
    version: String,
    description: String,
    permissions: Vec<String>,
    commands: Vec<(String, String)>,
    keys: Vec<(String, String)>,
    panels: Vec<extensions::PanelSpec>,
    user_level: bool,
    running: bool,
    error: Option<String>,
    dir: PathBuf,
}

pub fn extensions_list(state: State<AppState>) -> Vec<ExtensionInfo> {
    state
        .extensions
        .lock()
        .unwrap()
        .iter()
        .map(|e| ExtensionInfo {
            name: e.manifest.name.clone(),
            version: e.manifest.version.clone(),
            description: e.manifest.description.clone(),
            permissions: e.manifest.permissions.clone(),
            commands: e.manifest.commands.iter().map(|c| (c.id.clone(), c.title.clone())).collect(),
            keys: e.manifest.commands.iter().filter_map(|c| c.key.clone().map(|k| (c.id.clone(), k))).collect(),
            panels: e.manifest.panels.clone(),
            user_level: e.user_level,
            running: e.running(),
            error: e.error.clone(),
            dir: e.dir.clone(),
        })
        .collect()
}

pub fn extension_toggle(app: AppHandle, state: State<AppState>, name: String, enable: bool) -> R<()> {
    let root = root(&state)?;
    let mut exts = state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let e = exts.iter_mut().find(|e| e.manifest.name == name).ok_or("no such extension")?;
    if !enable {
        e.stop();
        return Ok(());
    }
    e.error = None;
    drop(exts);
    start_extension(&app, &state, &root, &name);
    Ok(())
}

pub(crate) fn start_extension(app: &AppHandle, state: &AppState, root: &Path, name: &str) {
    let settings = config(state).settings;
    let mut exts = state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(e) = exts.iter_mut().find(|e| e.manifest.name == name) else { return };
    e.start(root, settings.extensions.get(name).cloned().unwrap_or(Value::Null));
    if e.user_level || settings.lsp.project_local {
        for srv in &e.manifest.language_servers {
            let cmd: Vec<String> = srv
                .command
                .iter()
                .map(|a| {
                    if Path::new(a).is_absolute() || !e.dir.join(a).exists() {
                        a.clone()
                    } else {
                        e.dir.join(a).to_string_lossy().into_owned()
                    }
                })
                .collect();
            crate::lsp::register(&srv.name, &srv.languages, cmd);
        }
    }
    drop(exts);
    let (list, app, root, name) = (state.extensions.clone(), app.clone(), root.to_path_buf(), name.to_string());
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(40));
            let mut exts = list.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(e) = exts.iter_mut().find(|e| e.manifest.name == name) else {
                return;
            };
            for req in e.poll(&root) {
                app.emit("extension-request", &req);
            }
            if !e.running() {
                app.emit("extension-stopped", json!({ "name": name, "error": e.error }));
                return;
            }
        }
    });
}

pub fn extension_query(state: State<AppState>, kind: String, path: String, text: String, offset: usize) -> Vec<Value> {
    let rxs: Vec<(String, std::sync::mpsc::Receiver<Value>)> = state
        .extensions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter_map(|e| e.query(&kind, Path::new(&path), &text, offset).map(|rx| (e.manifest.name.clone(), rx)))
        .collect();
    let end = std::time::Instant::now() + Duration::from_millis(600);
    rxs.into_iter()
        .filter_map(|(name, rx)| {
            rx.recv_timeout(end.saturating_duration_since(std::time::Instant::now()))
                .ok()
                .filter(|v| !v.is_null())
                .map(|v| json!({ "extension": name, "result": v }))
        })
        .collect()
}

pub fn extension_resolve_path(state: State<AppState>, path: String) -> Option<PathBuf> {
    extensions::inside_root(&project_root(&state)?, &path)
}

pub fn extension_docs_path() -> R<PathBuf> {
    let p = crate::settings::config_dir().join("extensions/API.md");
    std::fs::create_dir_all(p.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
    std::fs::write(&p, extensions::API_DOC).map_err(|e| e.to_string())?;
    Ok(p)
}

pub fn extension_scaffold(app: AppHandle, state: State<AppState>, name: String) -> R<PathBuf> {
    let root = root(&state)?;
    let p = extensions::scaffold(&root, &name)?;
    let mut fresh = extensions::discover(&root);
    let mut exts = state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for e in std::mem::take(&mut *exts) {
        if let Some(slot) = fresh.iter_mut().find(|f| f.manifest.name == e.manifest.name) {
            *slot = e;
        }
    }
    *exts = fresh;
    drop(exts);
    app.emit("extension-stopped", json!({ "name": name }));
    Ok(p)
}

pub fn vscode_extensions(state: State<AppState>) -> R<Value> {
    let root = root(&state)?;
    let items: Vec<Value> = cascade_ide_extension::vscode::discover(&root)
        .into_iter()
        .map(|e| {
            json!({
                "id": e.id, "name": e.name, "version": e.version, "description": e.description, "dir": e.dir,
                "commands": e.commands.len(), "keybindings": e.keybindings.len(), "languages": e.languages.len(),
                "snippets": e.snippets.len(), "themes": e.themes.len(), "grammars": e.grammars.len(), "needs_host": e.needs_host,
            })
        })
        .collect();
    Ok(Value::Array(items))
}

pub fn experimental_vscode(state: State<AppState>, enabled: bool) -> R<()> {
    cascade_ide_extension::vscode::set_enabled(enabled);
    *state.config.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    Ok(())
}

pub fn vscode_install(path: String) -> R<PathBuf> {
    let base = settings::config_dir().join("vscode-extensions");
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    cascade_ide_extension::vscode::install_vsix(Path::new(&path), &base)
}

pub fn extension_reply(state: State<AppState>, name: String, request: u64, value: Value) -> R<()> {
    let exts = state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    exts.iter()
        .find(|e| e.manifest.name == name && e.running())
        .ok_or("extension is not running")?
        .reply(request, value);
    Ok(())
}

pub fn extension_command(
    state: State<AppState>,
    name: String,
    command: String,
    path: Option<String>,
    text: Option<String>,
    line: usize,
) -> R<()> {
    let exts = state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let e = exts.iter().find(|e| e.manifest.name == name && e.running()).ok_or("extension is not running")?;
    e.run_command(&command, path.as_deref().map(Path::new), text.as_deref(), line);
    Ok(())
}

pub fn notify_open(state: State<AppState>, path: String, text: String) {
    for e in state.extensions.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().filter(|e| e.running()) {
        e.notify("open", Path::new(&path), &text);
    }
}

pub fn explain_problem(file: Option<String>, line: usize, message: String, code: Option<String>) -> String {
    diagnostics::explain(&Diagnostic {
        severity: diagnostics::Severity::Error,
        file: file.map(PathBuf::from),
        line,
        column: 0,
        code,
        message,
    })
}

pub fn symbol_kinds() -> Vec<(SymKind, &'static str)> {
    use SymKind::*;
    [
        Function, Method, Class, Struct, Enum, EnumMember, Interface, Trait, Impl, Module, Type, Variable, Constant,
        Field, Macro,
    ]
    .into_iter()
    .map(|k| (k, k.label()))
    .collect()
}

/// This module's commands, by the names the frontend calls.
pub(crate) fn lwlaf_commands(builder: lwlaf::Builder) -> lwlaf::Builder {
    use lwlaf::host;
    let builder = builder.command("startup_ms", |_args, app| host::json(startup_ms(app.state::<AppState>())));
    let builder = builder.command("pick_folder", |_args, app| host::json(host::block_on(pick_folder(app.clone()))));
    let builder = builder.command("open_workspace", |args, app| {
        host::reply(open_workspace(app.clone(), app.state::<AppState>(), host::arg::<String>(&args, "path")?))
    });
    let builder = builder.command("list_dir", |args, app| {
        host::reply(list_dir(app.state::<AppState>(), host::arg::<String>(&args, "path")?))
    });
    let builder =
        builder.command("read_file", |args, _app| host::reply(read_file(host::arg::<String>(&args, "path")?)));
    let builder = builder.command("write_file", |args, app| {
        host::reply(write_file(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
        ))
    });
    let builder = builder.command("create_path", |args, _app| {
        host::reply(create_path(host::arg::<String>(&args, "path")?, host::arg::<bool>(&args, "dir")?))
    });
    let builder = builder.command("rename_path", |args, _app| {
        host::reply(rename_path(host::arg::<String>(&args, "from")?, host::arg::<String>(&args, "to")?))
    });
    let builder = builder.command("delete_path", |args, app| {
        host::reply(delete_path(app.state::<AppState>(), host::arg::<String>(&args, "path")?))
    });
    let builder = builder.command("get_languages", |_args, _app| host::json(get_languages()));
    let builder = builder.command("analyze_file", |args, app| {
        host::json(analyze_file(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
        ))
    });
    let builder = builder.command("complete", |args, app| {
        host::json(complete(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<bool>(&args, "explicit")?,
        ))
    });
    let builder = builder.command("hover", |args, app| {
        host::json(hover(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("definition", |args, app| {
        host::json(definition(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("word_at_offset", |args, app| {
        host::json(word_at_offset(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("references", |args, app| {
        host::reply(host::block_on(references(
            app.state::<AppState>(),
            host::arg::<String>(&args, "name")?,
            host::arg::<HashMap<String, String>>(&args, "buffers")?,
            host::arg::<Option<String>>(&args, "path")?,
            host::arg::<Option<usize>>(&args, "offset")?,
        )))
    });
    let builder = builder.command("rename_in_files", |args, app| {
        host::reply(rename_in_files(
            app.state::<AppState>(),
            host::arg::<Vec<FileEdit>>(&args, "edits")?,
            host::arg::<String>(&args, "newName")?,
        ))
    });
    let builder = builder.command("workspace_symbols", |args, app| {
        host::json(workspace_symbols(app.state::<AppState>(), host::arg::<String>(&args, "query")?))
    });
    let builder = builder.command("project_files", |_args, app| host::reply(project_files(app.state::<AppState>())));
    let builder = builder.command("get_config", |_args, app| host::json(get_config(app.state::<AppState>())));
    let builder = builder.command("config_file", |args, app| {
        host::reply(config_file(
            app.state::<AppState>(),
            host::arg::<String>(&args, "kind")?,
            host::arg::<Option<String>>(&args, "language")?,
        ))
    });
    let builder = builder.command("run_action", |args, app| {
        host::reply(run_action(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "action")?,
            host::arg::<Option<String>>(&args, "target")?,
            host::arg::<Option<String>>(&args, "file")?,
        ))
    });
    let builder = builder.command("run_task", |args, app| {
        host::reply(run_task(app.clone(), app.state::<AppState>(), host::arg::<String>(&args, "name")?))
    });
    let builder = builder.command("run_shell", |args, app| {
        host::reply(run_shell(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "command")?,
            host::arg::<String>(&args, "label")?,
        ))
    });
    let builder = builder.command("ui_log", |args, _app| {
        ui_log(host::arg::<String>(&args, "level")?, host::arg::<String>(&args, "message")?);
        Ok(serde_json::Value::Null)
    });
    let builder = builder.command("app_logs", |_args, _app| host::json(app_logs()));
    let builder = builder.command("sys_stats", |_args, app| host::json(sys_stats(app.state::<AppState>())));
    let builder = builder.command("invalidate_caches", |_args, app| {
        host::reply(invalidate_caches(app.clone(), app.state::<AppState>()))
    });
    let builder = builder.command("initial_folder", |_args, _app| host::json(initial_folder()));
    let builder = builder
        .command("new_window", |args, _app| host::reply(new_window(host::arg::<Option<String>>(&args, "folder")?)));
    let builder = builder.command("detach_window", |args, app| {
        host::reply(detach_window(app.clone(), app.state::<AppState>(), host::arg::<String>(&args, "path")?))
    });
    let builder = builder.command("job_input", |args, app| {
        host::json(job_input(
            app.state::<AppState>(),
            host::arg::<u32>(&args, "id")?,
            host::arg::<String>(&args, "line")?,
        ))
    });
    let builder = builder.command("kill_job", |args, app| {
        kill_job(app.state::<AppState>(), host::arg::<u32>(&args, "id")?);
        Ok(serde_json::Value::Null)
    });
    let builder = builder.command("debug_start", |args, app| {
        host::reply(debug_start(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "file")?,
            host::arg::<Vec<Breakpoint>>(&args, "breakpoints")?,
        ))
    });
    let builder = builder.command("git_status", |_args, app| host::reply(git_status(app.state::<AppState>())));
    let builder = builder.command("git_head_text", |args, app| {
        host::reply(git_head_text(app.state::<AppState>(), host::arg::<String>(&args, "path")?))
    });
    let builder = builder.command("git", |args, app| {
        host::reply(git(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "op")?,
            host::arg::<Option<String>>(&args, "message")?,
            host::arg::<Option<String>>(&args, "path")?,
        ))
    });
    let builder = builder.command("pty_open", |args, app| {
        host::reply(pty_open(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<u16>(&args, "cols")?,
            host::arg::<u16>(&args, "rows")?,
            host::arg::<Option<String>>(&args, "shell")?,
            host::arg::<Option<String>>(&args, "cwd")?,
        ))
    });
    let builder = builder.command("pty_write", |args, app| {
        host::reply(pty_write(
            app.state::<AppState>(),
            host::arg::<u32>(&args, "id")?,
            host::arg::<String>(&args, "data")?,
        ))
    });
    let builder = builder.command("pty_resize", |args, app| {
        host::reply(pty_resize(
            app.state::<AppState>(),
            host::arg::<u32>(&args, "id")?,
            host::arg::<u16>(&args, "cols")?,
            host::arg::<u16>(&args, "rows")?,
        ))
    });
    let builder = builder.command("pty_kill", |args, app| {
        pty_kill(app.state::<AppState>(), host::arg::<u32>(&args, "id")?);
        Ok(serde_json::Value::Null)
    });
    let builder = builder.command("preview_url", |args, app| {
        host::reply(preview_url(app.state::<AppState>(), host::arg::<Option<String>>(&args, "path")?))
    });
    let builder = builder
        .command("open_window", |args, app| host::reply(open_window(app.clone(), host::arg::<String>(&args, "url")?)));
    let builder =
        builder.command("markdown_html", |args, _app| host::json(markdown_html(host::arg::<String>(&args, "text")?)));
    let builder = builder.command("json_format", |args, _app| {
        host::reply(json_format(host::arg::<String>(&args, "text")?, host::arg::<bool>(&args, "minify")?))
    });
    let builder = builder.command("extensions_list", |_args, app| host::json(extensions_list(app.state::<AppState>())));
    let builder = builder.command("extension_toggle", |args, app| {
        host::reply(extension_toggle(
            app.clone(),
            app.state::<AppState>(),
            host::arg::<String>(&args, "name")?,
            host::arg::<bool>(&args, "enable")?,
        ))
    });
    let builder = builder.command("extension_query", |args, app| {
        host::json(extension_query(
            app.state::<AppState>(),
            host::arg::<String>(&args, "kind")?,
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("extension_resolve_path", |args, app| {
        host::json(extension_resolve_path(app.state::<AppState>(), host::arg::<String>(&args, "path")?))
    });
    let builder = builder.command("extension_docs_path", |_args, _app| host::reply(extension_docs_path()));
    let builder = builder.command("extension_scaffold", |args, app| {
        host::reply(extension_scaffold(app.clone(), app.state::<AppState>(), host::arg::<String>(&args, "name")?))
    });
    let builder =
        builder.command("vscode_extensions", |_args, app| host::reply(vscode_extensions(app.state::<AppState>())));
    let builder = builder.command("experimental_vscode", |args, app| {
        host::reply(experimental_vscode(app.state::<AppState>(), host::arg::<bool>(&args, "enabled")?))
    });
    let builder = builder
        .command("vscode_install", |args, _app| host::reply(vscode_install(host::arg::<String>(&args, "path")?)));
    let builder = builder.command("extension_reply", |args, app| {
        host::reply(extension_reply(
            app.state::<AppState>(),
            host::arg::<String>(&args, "name")?,
            host::arg::<u64>(&args, "request")?,
            host::arg::<Value>(&args, "value")?,
        ))
    });
    let builder = builder.command("extension_command", |args, app| {
        host::reply(extension_command(
            app.state::<AppState>(),
            host::arg::<String>(&args, "name")?,
            host::arg::<String>(&args, "command")?,
            host::arg::<Option<String>>(&args, "path")?,
            host::arg::<Option<String>>(&args, "text")?,
            host::arg::<usize>(&args, "line")?,
        ))
    });
    let builder = builder.command("notify_open", |args, app| {
        notify_open(app.state::<AppState>(), host::arg::<String>(&args, "path")?, host::arg::<String>(&args, "text")?);
        Ok(serde_json::Value::Null)
    });
    let builder = builder.command("explain_problem", |args, _app| {
        host::json(explain_problem(
            host::arg::<Option<String>>(&args, "file")?,
            host::arg::<usize>(&args, "line")?,
            host::arg::<String>(&args, "message")?,
            host::arg::<Option<String>>(&args, "code")?,
        ))
    });
    let builder = builder.command("symbol_kinds", |_args, _app| host::json(symbol_kinds()));
    let builder = builder.command("lsp_servers", |_args, _app| host::json(lsp_servers()));
    let builder = builder.command("lsp_restart", |_args, _app| {
        lsp_restart();
        Ok(serde_json::Value::Null)
    });
    let builder = builder.command("lsp_rename", |args, app| {
        host::reply(lsp_rename(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
            host::arg::<String>(&args, "newName")?,
        ))
    });
    let builder = builder.command("lsp_format", |args, app| {
        host::reply(lsp_format(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<Option<u32>>(&args, "tabSize")?,
            host::arg::<Option<bool>>(&args, "spaces")?,
            host::arg::<Option<usize>>(&args, "start")?,
            host::arg::<Option<usize>>(&args, "end")?,
        ))
    });
    let builder = builder.command("lsp_code_actions", |args, app| {
        host::reply(lsp_code_actions(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "start")?,
            host::arg::<usize>(&args, "end")?,
            host::arg::<Option<Vec<String>>>(&args, "only")?,
        ))
    });
    let builder = builder.command("lsp_apply_action", |args, app| {
        host::reply(lsp_apply_action(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<Value>(&args, "action")?,
        ))
    });
    let builder = builder.command("lsp_signature", |args, app| {
        host::json(lsp_signature(
            app.state::<AppState>(),
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });
    let builder = builder.command("lsp_goto", |args, app| {
        host::reply(lsp_goto(
            app.state::<AppState>(),
            host::arg::<String>(&args, "kind")?,
            host::arg::<String>(&args, "path")?,
            host::arg::<String>(&args, "text")?,
            host::arg::<usize>(&args, "offset")?,
        ))
    });

    builder.command("apply_text_edits", |args, app| {
        host::reply(apply_text_edits(app.state::<AppState>(), host::arg::<Vec<Value>>(&args, "edits")?))
    })
}

pub fn lsp_servers() -> Vec<Value> {
    crate::lsp::available()
}

pub fn lsp_restart() {
    crate::lsp::restart_all();
}

pub fn lsp_rename(state: State<AppState>, path: String, text: String, offset: usize, new_name: String) -> R<Value> {
    let (srv, _) = lsp_for(&state, &path, &text)
        .filter(|(s, _)| s.has("renameProvider"))
        .ok_or("no language server rename for this file")?;
    let mut p = lsp_doc(&path, &text, offset);
    p["newName"] = json!(new_name);
    let r = srv.request("textDocument/rename", p, Duration::from_secs(30))?;
    if r.is_null() {
        return Err("nothing to rename here".into());
    }
    let mut edits = srv.edits(&r);
    for e in edits.iter_mut() {
        if e["path"].as_str() == Some(path.as_str()) {
            let s16 = e["start16"].as_u64().unwrap_or(0) as usize;
            let e16 = e["end16"].as_u64().unwrap_or(0) as usize;
            e["start"] = json!(utf16_to_byte(&text, s16));
            e["end"] = json!(utf16_to_byte(&text, e16));
        }
    }
    Ok(json!(edits))
}

fn text_edits_for(text: &str, path: &str, list: &Value) -> Vec<Value> {
    let get = |_: &Path| Some(text.to_string());
    crate::lsp::edit_list(&get, Path::new(path), list.as_array().map(Vec::as_slice).unwrap_or(&[]))
}

pub fn lsp_format(
    state: State<AppState>,
    path: String,
    text: String,
    tab_size: Option<u32>,
    spaces: Option<bool>,
    start: Option<usize>,
    end: Option<usize>,
) -> R<Value> {
    let (srv, _) = lsp_for(&state, &path, &text).ok_or("no language server for this file")?;
    let options = json!({ "tabSize": tab_size.unwrap_or(4), "insertSpaces": spaces.unwrap_or(true), "trimTrailingWhitespace": true, "insertFinalNewline": true });
    let r = match (start, end) {
        (Some(a), Some(b)) if srv.has("documentRangeFormattingProvider") => srv.request("textDocument/rangeFormatting", json!({ "textDocument": { "uri": crate::lsp::uri(Path::new(&path)) }, "range": { "start": crate::lsp::position(&text, a), "end": crate::lsp::position(&text, b) }, "options": options }), Duration::from_secs(20))?,
        _ if srv.has("documentFormattingProvider") => srv.request("textDocument/formatting", json!({ "textDocument": { "uri": crate::lsp::uri(Path::new(&path)) }, "options": options }), Duration::from_secs(20))?,
        _ => return Err(format!("{} cannot format", srv.name)),
    };
    Ok(json!(text_edits_for(&text, &path, &r)))
}

pub fn lsp_code_actions(
    state: State<AppState>,
    path: String,
    text: String,
    start: usize,
    end: usize,
    only: Option<Vec<String>>,
) -> R<Value> {
    let (srv, _) = lsp_for(&state, &path, &text)
        .filter(|(s, _)| s.has("codeActionProvider"))
        .ok_or("no language server code actions for this file")?;
    let (a, b) = (crate::lsp::position(&text, start), crate::lsp::position(&text, end));
    let diags: Vec<Value> = crate::lsp::diagnostics(Path::new(&path))
        .unwrap_or_default()
        .into_iter()
        .filter(|d| {
            let ds = crate::lsp::offset(&text, &d["range"]["start"]);
            let de = crate::lsp::offset(&text, &d["range"]["end"]);
            ds <= end && de >= start
        })
        .collect();
    let mut context = json!({ "diagnostics": diags, "triggerKind": 1 });
    if let Some(o) = &only {
        context["only"] = json!(o);
    }
    let r = srv.request("textDocument/codeAction", json!({ "textDocument": { "uri": crate::lsp::uri(Path::new(&path)) }, "range": { "start": a, "end": b }, "context": context }), Duration::from_secs(10))?;
    let wanted = |x: &Value| {
        only.as_ref().is_none_or(|o| {
            x["kind"].as_str().is_some_and(|k| o.iter().any(|p| k == p || k.starts_with(&format!("{p}."))))
        })
    };
    Ok(json!(
        r.as_array()
            .into_iter()
            .flatten()
            .filter(|x| x["disabled"].is_null() && wanted(x))
            .map(|x| json!({ "title": x["title"], "kind": x["kind"], "preferred": x["isPreferred"], "action": x }))
            .collect::<Vec<_>>()
    ))
}

pub fn lsp_apply_action(state: State<AppState>, path: String, text: String, action: Value) -> R<Value> {
    let (srv, _) = lsp_for(&state, &path, &text).ok_or("no language server for this file")?;
    let mut act = action;
    if act["edit"].is_null()
        && act["command"].is_null()
        && srv.has("codeActionProvider")
        && let Ok(r) = srv.request("codeAction/resolve", act.clone(), Duration::from_secs(10))
    {
        act = r;
    }
    let mut edits = srv.edits(&act["edit"]);
    let cmd = if act["command"].is_object() {
        act["command"].clone()
    } else if act["command"].is_string() {
        json!({ "command": act["command"], "arguments": act["arguments"] })
    } else {
        Value::Null
    };
    if !cmd.is_null() {
        edits.extend(srv.execute_capturing(&cmd["command"], &cmd["arguments"]));
    }
    Ok(json!(edits))
}

pub fn lsp_signature(state: State<AppState>, path: String, text: String, offset: usize) -> Value {
    let Some((srv, _)) = lsp_for(&state, &path, &text).filter(|(s, _)| s.has("signatureHelpProvider")) else {
        return Value::Null;
    };
    let r = srv
        .request("textDocument/signatureHelp", lsp_doc(&path, &text, offset), Duration::from_millis(1500))
        .unwrap_or(Value::Null);
    let Some(sig) = r["signatures"]
        .as_array()
        .and_then(|a| a.get(r["activeSignature"].as_u64().unwrap_or(0) as usize).or(a.first()))
    else {
        return Value::Null;
    };
    let active = sig["activeParameter"].as_u64().or(r["activeParameter"].as_u64()).unwrap_or(0) as usize;
    let label = sig["label"].as_str().unwrap_or("");
    let param = sig["parameters"].as_array().and_then(|p| p.get(active)).map(|p| match &p["label"] {
        Value::Array(range) => {
            let a = range[0].as_u64().unwrap_or(0) as usize;
            let b = range[1].as_u64().unwrap_or(0) as usize;
            label.encode_utf16().collect::<Vec<_>>().get(a..b).map(String::from_utf16_lossy).unwrap_or_default()
        }
        other => other.as_str().unwrap_or("").to_string(),
    });
    json!({ "label": label, "active": param, "doc": crate::lsp::markdown_of(&sig["documentation"]) })
}

pub fn lsp_goto(state: State<AppState>, kind: String, path: String, text: String, offset: usize) -> R<Value> {
    let (method, cap) = match kind.as_str() {
        "implementation" => ("textDocument/implementation", "implementationProvider"),
        "typeDefinition" => ("textDocument/typeDefinition", "typeDefinitionProvider"),
        "declaration" => ("textDocument/declaration", "declarationProvider"),
        _ => ("textDocument/definition", "definitionProvider"),
    };
    lsp_locations(&state, method, cap, &path, &text, offset)
        .map(Value::from)
        .ok_or_else(|| "no language server for this file".to_string())
}

pub fn apply_text_edits(state: State<AppState>, edits: Vec<Value>) -> R<usize> {
    let root = root(&state)?;
    let mut by: HashMap<PathBuf, Vec<(usize, usize, String)>> = HashMap::new();
    for e in edits {
        let p = PathBuf::from(e["path"].as_str().unwrap_or(""));
        by.entry(p).or_default().push((
            e["start"].as_u64().unwrap_or(0) as usize,
            e["end"].as_u64().unwrap_or(0) as usize,
            e["text"].as_str().unwrap_or("").to_string(),
        ));
    }
    let mut n = 0;
    for (p, mut list) in by {
        let canon = p.canonicalize().map_err(|e| format!("{}: {e}", p.display()))?;
        if !canon.starts_with(root.canonicalize().unwrap_or(root.clone())) {
            return Err(format!("{} is outside the project", p.display()));
        }
        let mut text = std::fs::read_to_string(&canon).map_err(|e| e.to_string())?;
        list.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (s, e, t) in list {
            if s <= e && e <= text.len() && text.is_char_boundary(s) && text.is_char_boundary(e) {
                text.replace_range(s..e, &t);
            }
        }
        std::fs::write(&canon, text).map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn dump_ui_fixtures() {
        let Ok(out) = std::env::var("CASCADE_IDE_FIXTURES") else { return };
        let c = crate::settings::Config::load(None);
        let config =
            serde_json::json!({ "config": c, "user_css": "", "user_js": "", "commands": super::COMMAND_TITLES });
        std::fs::write(format!("{out}/config.json"), config.to_string()).unwrap();
        std::fs::write(format!("{out}/languages.json"), serde_json::to_string(&super::get_languages()).unwrap())
            .unwrap();
    }

    use super::*;

    #[test]
    fn utf16_offsets_round_trip() {
        let t = "aé😀b";
        assert_eq!(utf16_to_byte(t, 0), 0);
        assert_eq!(utf16_to_byte(t, 2), 3);
        assert_eq!(utf16_to_byte(t, 4), 7);
        assert_eq!(byte_to_utf16(t, 7), 4);
        assert_eq!(byte_to_utf16(t, t.len()), 5);
    }
}

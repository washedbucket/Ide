//! Toolsets: the compilers, runtimes and tools a project needs, detected, suggested and installed.

use regex::Regex;
use serde::{Deserialize, Serialize};

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Tool {
    pub id: String,
    pub label: String,
    pub category: &'static str,
    pub command: String,
    pub cwd: String,
    pub file_scoped: bool,
    pub confirm: bool,
    pub available: bool,
    pub exts: &'static [&'static str],
    pub tests_only: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Toolset {
    pub id: &'static str,
    pub name: &'static str,
    pub ide: &'static str,
    pub cwd: String,
    pub reasons: Vec<String>,
    pub tools: Vec<Tool>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Suggestion {
    pub tool: Tool,
    pub reason: String,
    pub auto: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Open,
    FileOpen,
    Save,
    Output,
}

pub fn quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@=+,".contains(c)) {
        return s.to_string();
    }
    if cfg!(windows) { format!("\"{}\"", s.replace('"', "\"\"")) } else { format!("'{}'", s.replace('\'', "'\\''")) }
}

fn exe_names(bin: &str) -> Vec<String> {
    if cfg!(windows) {
        vec![format!("{bin}.exe"), format!("{bin}.cmd"), format!("{bin}.bat"), bin.to_string()]
    } else {
        vec![bin.to_string()]
    }
}

pub fn which(bin: &str, extra: &[PathBuf]) -> bool {
    if bin.contains('/') || bin.contains('\\') {
        return extra.iter().any(|d| d.join(bin).exists());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    extra
        .iter()
        .cloned()
        .chain(std::env::split_paths(&path))
        .any(|d| exe_names(bin).iter().any(|n| d.join(n).is_file()))
}

fn read(p: &Path) -> String {
    if std::fs::metadata(p).map_or(true, |m| m.len() > 2 * 1024 * 1024) {
        return String::new();
    }
    std::fs::read_to_string(p).unwrap_or_default()
}

fn mentions(text: &str, name: &str) -> bool {
    let re = Regex::new(&format!(r#"(?im)(^|[\s"'\[,{{(])({})([\s"'=<>~!\[\];,:^)]|$)"#, regex::escape(name)))
        .expect("valid");
    re.is_match(text)
}

fn has_ext(dir: &Path, exts: &[&str], depth: usize) -> bool {
    crate::walkdir::WalkDir::new(dir)
        .max_depth(depth)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0 || !crate::lang::index::SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref())
        })
        .flatten()
        .take(4000)
        .any(|e| {
            e.file_type().is_file()
                && e.path().extension().is_some_and(|x| exts.iter().any(|w| x.eq_ignore_ascii_case(w)))
        })
}

fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 214
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:@/+".contains(c))
        && !s.starts_with('-')
        && !s.contains("..")
}

struct B<'a> {
    set: &'static str,
    cwd: &'a str,
    extra: Vec<PathBuf>,
    tools: Vec<Tool>,
}

impl B<'_> {
    fn add(&mut self, slug: &str, label: &str, category: &'static str, bin: &str, command: String) -> &mut Tool {
        let id = if self.cwd.is_empty() {
            format!("{}:{slug}", self.set)
        } else {
            format!("{}:{slug}@{}", self.set, self.cwd)
        };
        let available = bin.is_empty() || which(bin, &self.extra);
        self.tools.push(Tool {
            id,
            label: label.to_string(),
            category,
            command,
            cwd: self.cwd.to_string(),
            file_scoped: false,
            confirm: false,
            available,
            exts: &[],
            tests_only: false,
        });
        self.tools.last_mut().expect("pushed")
    }
}

trait ToolExt {
    fn confirm(&mut self) -> &mut Self;
    fn file(&mut self, exts: &'static [&'static str]) -> &mut Self;
    fn tests(&mut self) -> &mut Self;
}

impl ToolExt for Tool {
    fn confirm(&mut self) -> &mut Self {
        self.confirm = true;
        self
    }
    fn file(&mut self, exts: &'static [&'static str]) -> &mut Self {
        self.file_scoped = true;
        self.exts = exts;
        self
    }
    fn tests(&mut self) -> &mut Self {
        self.tests_only = true;
        self
    }
}

const JS: &[&str] = &["js", "jsx", "ts", "tsx", "mjs", "cjs", "vue", "svelte"];
const JS_FMT: &[&str] = &[
    "js", "jsx", "ts", "tsx", "mjs", "cjs", "vue", "svelte", "json", "css", "scss", "less", "html", "md", "yaml", "yml",
];
const CSS: &[&str] = &["css", "scss", "sass", "less", "vue", "svelte"];
const PY: &[&str] = &["py", "pyi"];
const GO: &[&str] = &["go"];
const RS: &[&str] = &["rs"];
const CC: &[&str] = &["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "hxx"];
const JVM: &[&str] = &["java", "kt", "kts", "groovy", "scala"];
const CS: &[&str] = &["cs", "fs", "vb"];
const PHP: &[&str] = &["php"];
const RB: &[&str] = &["rb", "rake"];
const DART: &[&str] = &["dart"];
const TF: &[&str] = &["tf"];

pub fn node_pm(dir: &Path) -> &'static str {
    if dir.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if dir.join("yarn.lock").exists() {
        "yarn"
    } else if dir.join("bun.lockb").exists() || dir.join("bun.lock").exists() {
        "bun"
    } else {
        "npm"
    }
}

fn node_exec(pm: &str, bin: &str) -> String {
    match pm {
        "pnpm" => format!("pnpm exec {bin}"),
        "yarn" => format!("yarn {bin}"),
        "bun" => format!("bunx {bin}"),
        _ => format!("npx --no-install {bin}"),
    }
}

fn node(dir: &Path, cwd: &str) -> Option<Toolset> {
    let text = read(&dir.join("package.json"));
    if text.is_empty() {
        return None;
    }
    let pkg: serde_json::Value = serde_json::from_str(&text).ok()?;
    let pm = node_pm(dir);
    let mut deps: Vec<String> = Vec::new();
    for k in ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"] {
        if let Some(o) = pkg.get(k).and_then(|v| v.as_object()) {
            deps.extend(o.keys().cloned());
        }
    }
    let has = |n: &str| deps.iter().any(|d| d == n);
    let mut b = B { set: "webstorm", cwd, extra: vec![dir.join("node_modules/.bin")], tools: Vec::new() };
    let mut reasons = vec![format!("package.json ({pm})")];
    b.add("install", &format!("{pm} install"), "setup", pm, format!("{pm} install")).confirm();
    if let Some(scripts) = pkg.get("scripts").and_then(|v| v.as_object()) {
        for (name, body) in scripts.iter().take(60) {
            if !safe_name(name) {
                continue;
            }
            let cat = match name.as_str() {
                n if n.starts_with("test") => "test",
                n if n.starts_with("lint") || n.starts_with("check") || n.starts_with("typecheck") => "lint",
                n if n.starts_with("format") || n == "fmt" => "format",
                n if n.starts_with("build") || n.starts_with("compile") => "build",
                n if n.starts_with("dev") || n.starts_with("start") || n.starts_with("serve") || n == "preview" => {
                    "run"
                }
                _ => "script",
            };
            let run = if pm == "npm" && name != "test" && name != "start" {
                format!("npm run {name}")
            } else if pm == "npm" {
                format!("npm {name}")
            } else {
                format!("{pm} run {name}")
            };
            let t = b.add(
                &format!("script:{name}"),
                &format!("{name}: {}", body.as_str().unwrap_or("").chars().take(80).collect::<String>()),
                cat,
                pm,
                run,
            );
            if matches!(name.as_str(), "deploy" | "publish" | "release") || name.starts_with("db:") {
                t.confirm();
            }
        }
    }
    let x = |bin: &str| node_exec(pm, bin);
    if has("typescript") || dir.join("tsconfig.json").exists() {
        reasons.push("TypeScript".into());
        b.add("tsc", "Type-check (tsc --noEmit)", "lint", "tsc", x("tsc --noEmit"));
    }
    if has("eslint") {
        reasons.push("ESLint".into());
        b.add("eslint", "ESLint: project", "lint", "eslint", x("eslint ."));
        b.add("eslint-file", "ESLint: this file", "lint", "eslint", x("eslint {file}")).file(JS);
        b.add("eslint-fix", "ESLint: fix this file", "format", "eslint", x("eslint --fix {file}")).file(JS);
    }
    if has("@biomejs/biome") {
        b.add("biome", "Biome: check", "lint", "biome", x("biome check ."));
        b.add("biome-file", "Biome: format this file", "format", "biome", x("biome format --write {file}"))
            .file(JS_FMT);
    }
    if has("stylelint") {
        reasons.push("Stylelint".into());
        b.add("stylelint", "Stylelint: project", "lint", "stylelint", x("stylelint \"**/*.{css,scss,less}\""));
        b.add("stylelint-file", "Stylelint: this file", "lint", "stylelint", x("stylelint {file}")).file(CSS);
        b.add("stylelint-fix", "Stylelint: fix this file", "format", "stylelint", x("stylelint --fix {file}"))
            .file(CSS);
    }
    if has("prettier") {
        b.add("prettier-file", "Prettier: format this file", "format", "prettier", x("prettier --write {file}"))
            .file(JS_FMT);
        b.add("prettier-check", "Prettier: check project", "lint", "prettier", x("prettier --check ."));
    }
    if has("jest") {
        reasons.push("Jest".into());
        b.add("jest", "Jest: all tests", "test", "jest", x("jest"));
        b.add("jest-file", "Jest: this file", "test", "jest", x("jest {file}")).file(JS).tests();
        b.add("jest-cov", "Jest: coverage", "test", "jest", x("jest --coverage"));
    }
    if has("vitest") {
        reasons.push("Vitest".into());
        b.add("vitest", "Vitest: all tests", "test", "vitest", x("vitest run"));
        b.add("vitest-file", "Vitest: this file", "test", "vitest", x("vitest run {file}")).file(JS).tests();
        b.add("vitest-cov", "Vitest: coverage", "test", "vitest", x("vitest run --coverage"));
    }
    if has("mocha") {
        b.add("mocha-file", "Mocha: this file", "test", "mocha", x("mocha {file}")).file(JS).tests();
    }
    if has("@playwright/test") {
        reasons.push("Playwright".into());
        b.add("playwright", "Playwright: all tests", "test", "playwright", x("playwright test"));
        b.add("playwright-file", "Playwright: this file", "test", "playwright", x("playwright test {file}"))
            .file(JS)
            .tests();
        b.add("playwright-report", "Playwright: show report", "run", "playwright", x("playwright show-report"));
    }
    if has("cypress") {
        b.add("cypress", "Cypress: run", "test", "cypress", x("cypress run"));
    }
    for (dep, label, cmd) in [
        ("next", "Next.js dev server", "next dev"),
        ("vite", "Vite dev server", "vite"),
        ("nuxt", "Nuxt dev server", "nuxt dev"),
        ("@sveltejs/kit", "SvelteKit dev server", "vite dev"),
        ("astro", "Astro dev server", "astro dev"),
        ("@angular/cli", "Angular: ng serve", "ng serve"),
        ("@nestjs/cli", "NestJS: start --watch", "nest start --watch"),
        ("expo", "Expo: start", "expo start"),
        ("electron", "Electron: start", "electron ."),
        ("storybook", "Storybook", "storybook dev"),
    ] {
        if has(dep) {
            reasons.push(label.split(':').next().unwrap_or(label).split(" dev").next().unwrap_or(label).to_string());
            let bin = cmd.split(' ').next().unwrap_or(cmd);
            b.add(&format!("dev:{bin}"), label, "run", bin, x(cmd));
        }
    }
    if has("prisma") || has("@prisma/client") {
        reasons.push("Prisma".into());
        b.add("prisma-generate", "Prisma: generate client", "generate", "prisma", x("prisma generate"));
        b.add("prisma-migrate", "Prisma: migrate dev", "db", "prisma", x("prisma migrate dev")).confirm();
        b.add("prisma-studio", "Prisma: studio", "db", "prisma", x("prisma studio"));
        b.add("prisma-validate", "Prisma: validate schema", "lint", "prisma", x("prisma validate"));
    }
    if has("drizzle-kit") {
        b.add("drizzle-generate", "Drizzle: generate migrations", "db", "drizzle-kit", x("drizzle-kit generate"));
        b.add("drizzle-migrate", "Drizzle: migrate", "db", "drizzle-kit", x("drizzle-kit migrate")).confirm();
    }
    if has("@tauri-apps/cli") {
        b.add("tauri-dev", "Tauri: dev", "run", "tauri", x("tauri dev"));
        b.add("tauri-build", "Tauri: build", "build", "tauri", x("tauri build"));
    }
    b.add("outdated", &format!("{pm} outdated"), "deps", pm, format!("{pm} outdated"));
    if pm != "bun" {
        b.add("audit", &format!("{pm} audit"), "deps", pm, format!("{pm} audit"));
    }
    b.add("node-file", "Node: run this file", "run", "node", "node {file}".into()).file(&["js", "mjs", "cjs"]);
    if has("tsx") {
        b.add("tsx-file", "tsx: run this file", "run", "tsx", x("tsx {file}")).file(&["ts", "tsx", "mts"]);
    }
    Some(Toolset {
        id: "webstorm",
        name: "JavaScript / TypeScript",
        ide: "WebStorm",
        cwd: cwd.to_string(),
        reasons,
        tools: b.tools,
    })
}

fn deno(dir: &Path, cwd: &str) -> Option<Toolset> {
    let f = ["deno.json", "deno.jsonc"].into_iter().map(|n| dir.join(n)).find(|p| p.exists())?;
    let mut b = B { set: "deno", cwd, extra: vec![], tools: Vec::new() };
    let v: serde_json::Value = serde_json::from_str(&crate::settings::strip_jsonc(&read(&f))).unwrap_or_default();
    if let Some(tasks) = v.get("tasks").and_then(|t| t.as_object()) {
        for name in tasks.keys().filter(|n| safe_name(n)).take(40) {
            b.add(&format!("task:{name}"), &format!("deno task {name}"), "script", "deno", format!("deno task {name}"));
        }
    }
    b.add("test", "deno test", "test", "deno", "deno test".into());
    b.add("test-file", "deno test: this file", "test", "deno", "deno test {file}".into()).file(JS).tests();
    b.add("lint", "deno lint", "lint", "deno", "deno lint".into());
    b.add("check", "deno check", "lint", "deno", "deno check .".into());
    b.add("fmt-file", "deno fmt: this file", "format", "deno", "deno fmt {file}".into()).file(JS_FMT);
    b.add("run-file", "deno run: this file", "run", "deno", "deno run {file}".into()).file(JS);
    Some(Toolset {
        id: "deno",
        name: "Deno",
        ide: "WebStorm",
        cwd: cwd.to_string(),
        reasons: vec!["deno.json".into()],
        tools: b.tools,
    })
}

pub fn python_bin(dir: &Path) -> (String, Vec<PathBuf>) {
    for v in [".venv", "venv", "env", ".env"] {
        let d = dir.join(v);
        if d.join("pyvenv.cfg").exists() {
            let bin = if cfg!(windows) { d.join("Scripts") } else { d.join("bin") };
            let py = bin.join(if cfg!(windows) { "python.exe" } else { "python" });
            return (quote(&py.to_string_lossy()), vec![bin]);
        }
    }
    (if cfg!(windows) { "python".into() } else { "python3".into() }, vec![])
}

fn python(dir: &Path, cwd: &str) -> Option<Toolset> {
    let files = [
        "pyproject.toml",
        "requirements.txt",
        "requirements-dev.txt",
        "requirements/dev.txt",
        "requirements/base.txt",
        "setup.py",
        "setup.cfg",
        "Pipfile",
        "environment.yml",
    ];
    let text: String = files.iter().map(|f| read(&dir.join(f))).collect::<Vec<_>>().join("\n");
    let manage = dir.join("manage.py").exists();
    if text.trim().is_empty() && !manage {
        return None;
    }
    let (py, extra) = python_bin(dir);
    let mut b = B { set: "pycharm", cwd, extra, tools: Vec::new() };
    let has = |n: &str| mentions(&text, n);
    let m = |module: &str| format!("{py} -m {module}");
    let mut reasons: Vec<String> =
        vec![files.iter().find(|f| dir.join(f).exists()).map_or("manage.py".into(), |f| f.to_string())];
    let uv = dir.join("uv.lock").exists();
    let poetry = text.contains("[tool.poetry]") || dir.join("poetry.lock").exists();
    if !b.extra.is_empty() {
        reasons.push("virtualenv".into());
    } else {
        b.add("venv", "Create virtualenv (.venv)", "setup", "", format!("{py} -m venv .venv")).confirm();
    }
    if uv {
        reasons.push("uv".into());
        b.add("uv-sync", "uv sync", "setup", "uv", "uv sync".into()).confirm();
    } else if poetry {
        reasons.push("Poetry".into());
        b.add("poetry-install", "poetry install", "setup", "poetry", "poetry install".into()).confirm();
    } else if dir.join("requirements.txt").exists() {
        b.add("pip-install", "pip install -r requirements.txt", "setup", "", m("pip install -r requirements.txt"))
            .confirm();
    } else if dir.join("pyproject.toml").exists() {
        b.add("pip-install-e", "pip install -e .", "setup", "", m("pip install -e .")).confirm();
    }
    b.add("pip-outdated", "pip list --outdated", "deps", "", m("pip list --outdated"));
    b.add("run-file", "Python: run this file", "run", "", format!("{py} {{file}}")).file(PY);
    if has("pytest")
        || dir.join("pytest.ini").exists()
        || dir.join("conftest.py").exists()
        || text.contains("[tool.pytest")
    {
        reasons.push("pytest".into());
        b.add("pytest", "pytest: all tests", "test", "", m("pytest"));
        b.add("pytest-file", "pytest: this file", "test", "", m("pytest {file}")).file(PY).tests();
        b.add("pytest-failed", "pytest: rerun failures", "test", "", m("pytest --lf"));
        if has("pytest-cov") {
            b.add("pytest-cov", "pytest: coverage", "test", "", m("pytest --cov"));
        }
    } else {
        b.add("unittest", "unittest: discover", "test", "", m("unittest discover"));
    }
    for (tool, label, cmd, cat, file_cmd) in [
        ("ruff", "Ruff: check", "ruff check .", "lint", Some("ruff check --fix {file}")),
        ("black", "Black: check", "black --check .", "lint", Some("black {file}")),
        ("flake8", "Flake8", "flake8", "lint", None),
        ("mypy", "mypy", "mypy .", "lint", Some("mypy {file}")),
        ("pyright", "Pyright", "pyright", "lint", None),
        ("pylint", "Pylint", "pylint **/*.py", "lint", Some("pylint {file}")),
        ("isort", "isort: check", "isort --check-only .", "lint", Some("isort {file}")),
    ] {
        if has(tool) || text.contains(&format!("[tool.{tool}")) {
            reasons.push(label.split(':').next().unwrap_or(label).to_string());
            b.add(tool, label, cat, "", m(cmd));
            if let Some(fc) = file_cmd {
                let cat = if tool == "mypy" || tool == "pylint" { "lint" } else { "format" };
                b.add(
                    &format!("{tool}-file"),
                    &format!("{}: this file", label.split(':').next().unwrap_or(label)),
                    cat,
                    "",
                    m(fc),
                )
                .file(PY);
            }
        }
    }
    if has("ruff") {
        b.add("ruff-format-file", "Ruff: format this file", "format", "", m("ruff format {file}")).file(PY);
    }
    if manage || has("django") {
        reasons.push("Django".into());
        let mg = format!("{py} manage.py");
        b.add("django-run", "Django: runserver", "run", "", format!("{mg} runserver"));
        b.add("django-migrate", "Django: migrate", "db", "", format!("{mg} migrate")).confirm();
        b.add("django-makemigrations", "Django: makemigrations", "db", "", format!("{mg} makemigrations"));
        b.add("django-showmigrations", "Django: showmigrations", "db", "", format!("{mg} showmigrations"));
        b.add("django-check", "Django: check", "lint", "", format!("{mg} check"));
        b.add("django-test", "Django: test", "test", "", format!("{mg} test"));
        b.add("django-shell", "Django: shell", "run", "", format!("{mg} shell"));
        b.add("django-collectstatic", "Django: collectstatic", "build", "", format!("{mg} collectstatic --noinput"))
            .confirm();
    }
    if has("flask") {
        reasons.push("Flask".into());
        b.add("flask-run", "Flask: run (debug)", "run", "", m("flask run --debug"));
        b.add("flask-routes", "Flask: routes", "run", "", m("flask routes"));
    }
    if has("fastapi") {
        reasons.push("FastAPI".into());
        let app = ["main.py", "app/main.py", "src/main.py", "app.py"]
            .into_iter()
            .find(|f| dir.join(f).exists())
            .map(|f| f.trim_end_matches(".py").replace('/', "."))
            .unwrap_or_else(|| "main".into());
        b.add("uvicorn", "FastAPI: uvicorn --reload", "run", "", m(&format!("uvicorn {app}:app --reload")));
    }
    if has("alembic") || dir.join("alembic.ini").exists() {
        b.add("alembic-upgrade", "Alembic: upgrade head", "db", "", m("alembic upgrade head")).confirm();
        b.add("alembic-revision", "Alembic: autogenerate revision", "db", "", m("alembic revision --autogenerate"));
        b.add("alembic-current", "Alembic: current", "db", "", m("alembic current"));
    }
    if has("streamlit") {
        b.add("streamlit-file", "Streamlit: run this file", "run", "", m("streamlit run {file}")).file(PY);
    }
    if has("jupyter") || has("notebook") || has("jupyterlab") || has_ext(dir, &["ipynb"], 3) {
        reasons.push("Jupyter".into());
        b.add("jupyter-lab", "Jupyter Lab", "run", "", m("jupyter lab"));
        b.add(
            "nbconvert-file",
            "Execute notebook",
            "run",
            "",
            m("jupyter nbconvert --to notebook --execute --inplace {file}"),
        )
        .file(&["ipynb"])
        .confirm();
    }
    if has("celery") {
        b.add("celery-worker", "Celery: worker", "run", "", m("celery worker -l info"));
    }
    if has("scrapy") {
        b.add("scrapy-list", "Scrapy: list spiders", "run", "", m("scrapy list"));
    }
    if has("build") || text.contains("[build-system]") {
        b.add("build", "Build sdist/wheel", "build", "", m("build"));
    }
    Some(Toolset { id: "pycharm", name: "Python", ide: "PyCharm", cwd: cwd.to_string(), reasons, tools: b.tools })
}

fn go(dir: &Path, cwd: &str) -> Option<Toolset> {
    let gomod = read(&dir.join("go.mod"));
    if gomod.is_empty() {
        return None;
    }
    let mut b = B { set: "goland", cwd, extra: vec![], tools: Vec::new() };
    let mut reasons = vec![gomod.lines().next().unwrap_or("go.mod").to_string()];
    b.add("build", "go build ./...", "build", "go", "go build ./...".into());
    b.add("test", "go test ./...", "test", "go", "go test ./...".into());
    b.add("test-race", "go test -race ./...", "test", "go", "go test -race ./...".into());
    b.add("test-pkg", "go test: this package", "test", "go", "go test ./{dir}".into()).file(GO);
    b.add(
        "test-cover",
        "go test: coverage",
        "test",
        "go",
        "go test -coverprofile=coverage.out ./... && go tool cover -func=coverage.out".into(),
    );
    b.add("bench", "go test -bench", "test", "go", "go test -run=^$ -bench=. ./...".into());
    b.add("vet", "go vet ./...", "lint", "go", "go vet ./...".into());
    b.add("fmt-file", "gofmt: this file", "format", "gofmt", "gofmt -w {file}".into()).file(GO);
    b.add("tidy", "go mod tidy", "deps", "go", "go mod tidy".into());
    b.add("download", "go mod download", "setup", "go", "go mod download".into());
    b.add("generate", "go generate ./...", "generate", "go", "go generate ./...".into());
    b.add("run-file", "go run: this file", "run", "go", "go run {file}".into()).file(GO);
    b.add("list-updates", "go list -u -m all", "deps", "go", "go list -u -m all".into());
    if dir.join(".golangci.yml").exists() || dir.join(".golangci.yaml").exists() || which("golangci-lint", &[]) {
        reasons.push("golangci-lint".into());
        b.add("golangci", "golangci-lint run", "lint", "golangci-lint", "golangci-lint run".into());
    }
    if which("staticcheck", &[]) {
        b.add("staticcheck", "staticcheck", "lint", "staticcheck", "staticcheck ./...".into());
    }
    if which("dlv", &[]) {
        reasons.push("Delve".into());
    }
    if read(&dir.join("main.go")).contains("package main") {
        b.add("run", "go run .", "run", "go", "go run .".into());
    }
    if let Ok(rd) = std::fs::read_dir(dir.join("cmd")) {
        for e in rd.flatten().filter(|e| e.path().is_dir()).take(20) {
            let n = e.file_name().to_string_lossy().to_string();
            if safe_name(&n) {
                b.add(&format!("run:{n}"), &format!("go run ./cmd/{n}"), "run", "go", format!("go run ./cmd/{n}"));
            }
        }
    }
    for (dep, label) in [
        ("github.com/gin-gonic/gin", "Gin"),
        ("github.com/labstack/echo", "Echo"),
        ("github.com/gofiber/fiber", "Fiber"),
        ("google.golang.org/grpc", "gRPC"),
        ("github.com/spf13/cobra", "Cobra"),
    ] {
        if gomod.contains(dep) {
            reasons.push(label.into());
        }
    }
    if has_ext(dir, &["proto"], 4) && which("buf", &[]) {
        b.add("buf-generate", "buf generate", "generate", "buf", "buf generate".into());
    }
    Some(Toolset { id: "goland", name: "Go", ide: "GoLand", cwd: cwd.to_string(), reasons, tools: b.tools })
}

fn rust(dir: &Path, cwd: &str) -> Option<Toolset> {
    let manifest = read(&dir.join("Cargo.toml"));
    if manifest.is_empty() {
        return None;
    }
    let mut b = B { set: "rustrover", cwd, extra: vec![], tools: Vec::new() };
    let mut reasons = vec!["Cargo.toml".to_string()];
    let workspace = manifest.contains("[workspace]");
    if workspace {
        reasons.push("workspace".into());
    }
    b.add("check", "cargo check", "lint", "cargo", "cargo check --all-targets".into());
    b.add("clippy", "cargo clippy", "lint", "cargo", "cargo clippy --all-targets".into());
    b.add(
        "clippy-fix",
        "cargo clippy --fix",
        "format",
        "cargo",
        "cargo clippy --fix --allow-dirty --allow-staged".into(),
    )
    .confirm();
    b.add("fmt", "cargo fmt", "format", "cargo", "cargo fmt".into());
    b.add("fmt-check", "cargo fmt --check", "lint", "cargo", "cargo fmt --check".into());
    b.add("build", "cargo build", "build", "cargo", "cargo build".into());
    b.add("release", "cargo build --release", "build", "cargo", "cargo build --release".into());
    b.add("test", "cargo test", "test", "cargo", "cargo test".into());
    b.add("test-module", "cargo test: this module", "test", "cargo", "cargo test {module}".into()).file(RS);
    b.add("doc", "cargo doc", "build", "cargo", "cargo doc --no-deps".into());
    b.add("update", "cargo update", "deps", "cargo", "cargo update".into()).confirm();
    b.add("tree", "cargo tree", "deps", "cargo", "cargo tree".into());
    if dir.join("benches").is_dir() || manifest.contains("[[bench]]") {
        b.add("bench", "cargo bench", "test", "cargo", "cargo bench".into());
    }
    for (sub, label, bin) in [
        ("nextest", "cargo nextest run", "cargo-nextest"),
        ("audit", "cargo audit", "cargo-audit"),
        ("deny", "cargo deny check", "cargo-deny"),
        ("outdated", "cargo outdated", "cargo-outdated"),
        ("expand", "cargo expand", "cargo-expand"),
        ("udeps", "cargo +nightly udeps", "cargo-udeps"),
        ("machete", "cargo machete", "cargo-machete"),
    ] {
        if which(bin, &[]) {
            let cat = match sub {
                "nextest" => "test",
                "expand" => "generate",
                _ => "deps",
            };
            b.add(sub, label, cat, bin, label.into());
        }
    }
    let mut bins: Vec<String> = Vec::new();
    let bin_re = Regex::new(r#"(?s)\[\[bin\]\][^\[]*?name\s*=\s*"([^"]+)""#).expect("valid");
    bins.extend(bin_re.captures_iter(&manifest).map(|c| c[1].to_string()));
    if let Ok(rd) = std::fs::read_dir(dir.join("src/bin")) {
        bins.extend(rd.flatten().filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().to_string())));
    }
    if dir.join("src/main.rs").exists() {
        b.add("run", "cargo run", "run", "cargo", "cargo run".into());
    }
    for n in bins.iter().filter(|n| safe_name(n)).take(20) {
        b.add(&format!("run:{n}"), &format!("cargo run --bin {n}"), "run", "cargo", format!("cargo run --bin {n}"));
    }
    if let Ok(rd) = std::fs::read_dir(dir.join("examples")) {
        for n in rd
            .flatten()
            .filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().to_string()))
            .filter(|n| safe_name(n))
            .take(30)
        {
            b.add(
                &format!("example:{n}"),
                &format!("cargo run --example {n}"),
                "run",
                "cargo",
                format!("cargo run --example {n}"),
            );
        }
    }
    if manifest.contains("tauri") {
        reasons.push("Tauri".into());
        if which("cargo-tauri", &[]) {
            b.add("tauri-dev", "cargo tauri dev", "run", "cargo-tauri", "cargo tauri dev".into());
        }
    }
    if manifest.contains("wasm-bindgen") && which("wasm-pack", &[]) {
        reasons.push("wasm".into());
        b.add("wasm-pack", "wasm-pack build", "build", "wasm-pack", "wasm-pack build".into());
    }
    Some(Toolset { id: "rustrover", name: "Rust", ide: "RustRover", cwd: cwd.to_string(), reasons, tools: b.tools })
}

fn cpp(dir: &Path, cwd: &str) -> Option<Toolset> {
    let cmake = dir.join("CMakeLists.txt").exists();
    let make = ["Makefile", "makefile", "GNUmakefile"].into_iter().map(|n| dir.join(n)).find(|p| p.exists());
    let meson = dir.join("meson.build").exists();
    if !cmake && make.is_none() && !meson {
        return None;
    }
    let mut b = B { set: "clion", cwd, extra: vec![], tools: Vec::new() };
    let mut reasons = Vec::new();
    if cmake {
        reasons.push("CMake".into());
        let presets = read(&dir.join("CMakePresets.json"));
        let names: Vec<String> = serde_json::from_str::<serde_json::Value>(&presets)
            .ok()
            .and_then(|v| {
                v.get("configurePresets").and_then(|p| p.as_array()).map(|a| {
                    a.iter().filter_map(|x| x.get("name").and_then(|n| n.as_str()).map(str::to_string)).collect()
                })
            })
            .unwrap_or_default();
        if names.is_empty() {
            let generator = if which("ninja", &[]) { " -G Ninja" } else { "" };
            b.add(
                "configure",
                "CMake: configure (Debug)",
                "setup",
                "cmake",
                format!("cmake -S . -B build{generator} -DCMAKE_BUILD_TYPE=Debug -DCMAKE_EXPORT_COMPILE_COMMANDS=ON"),
            );
            b.add(
                "configure-release",
                "CMake: configure (Release)",
                "setup",
                "cmake",
                format!("cmake -S . -B build-release{generator} -DCMAKE_BUILD_TYPE=Release"),
            );
        } else {
            reasons.push("CMake presets".into());
            for n in names.iter().filter(|n| safe_name(n)).take(20) {
                b.add(
                    &format!("preset:{n}"),
                    &format!("CMake: configure preset {n}"),
                    "setup",
                    "cmake",
                    format!("cmake --preset {n}"),
                );
            }
        }
        b.add(
            "build",
            "CMake: build",
            "build",
            "cmake",
            format!("cmake --build build -j {}", std::thread::available_parallelism().map_or(4, |n| n.get())),
        );
        b.add("ctest", "CTest", "test", "ctest", "ctest --test-dir build --output-on-failure".into());
        b.add("clean", "CMake: clean", "build", "cmake", "cmake --build build --target clean".into());
        b.add("install", "CMake: install", "build", "cmake", "cmake --install build".into()).confirm();
    }
    if let Some(mf) = make {
        reasons.push("Makefile".into());
        let text = read(&mf);
        let re = Regex::new(r"(?m)^([A-Za-z0-9_][A-Za-z0-9_.\-/]*)\s*:([^=]|$)").expect("valid");
        let mut seen = std::collections::HashSet::new();
        for c in re.captures_iter(&text).take(200) {
            let t = c[1].to_string();
            if t.contains('%')
                || t.contains('.')
                    && !t.contains('/')
                    && t.rsplit('.').next().is_some_and(|e| e.len() <= 4)
                    && t != "all"
            {
                continue;
            }
            if seen.insert(t.clone()) && safe_name(&t) && seen.len() <= 40 {
                let cat = if t.contains("test") || t == "check" {
                    "test"
                } else if t == "clean" {
                    "build"
                } else if t.contains("install") || t.contains("deploy") {
                    "script"
                } else {
                    "build"
                };
                let tool = b.add(&format!("make:{t}"), &format!("make {t}"), cat, "make", format!("make {t}"));
                if t.contains("install") || t.contains("deploy") || t.contains("release") || t.contains("publish") {
                    tool.confirm();
                }
            }
        }
    }
    if meson {
        reasons.push("Meson".into());
        b.add("meson-setup", "Meson: setup", "setup", "meson", "meson setup builddir".into());
        b.add("meson-compile", "Meson: compile", "build", "meson", "meson compile -C builddir".into());
        b.add("meson-test", "Meson: test", "test", "meson", "meson test -C builddir".into());
    }
    if dir.join(".clang-format").exists() || which("clang-format", &[]) {
        b.add(
            "clang-format-file",
            "clang-format: this file",
            "format",
            "clang-format",
            "clang-format -i {file}".into(),
        )
        .file(CC);
    }
    if dir.join(".clang-tidy").exists() || which("clang-tidy", &[]) {
        b.add("clang-tidy-file", "clang-tidy: this file", "lint", "clang-tidy", "clang-tidy -p build {file}".into())
            .file(CC);
    }
    if which("cppcheck", &[]) {
        b.add(
            "cppcheck",
            "cppcheck",
            "lint",
            "cppcheck",
            "cppcheck --enable=warning,style,performance --quiet .".into(),
        );
    }
    if which("valgrind", &[]) {
        reasons.push("Valgrind".into());
    }
    if read(&dir.join("CMakeLists.txt")).contains("find_package(Qt") {
        reasons.push("Qt".into());
    }
    if dir.join("platformio.ini").exists() {
        reasons.push("PlatformIO".into());
        b.add("pio-run", "PlatformIO: build", "build", "pio", "pio run".into());
        b.add("pio-upload", "PlatformIO: upload", "run", "pio", "pio run -t upload".into()).confirm();
        b.add("pio-monitor", "PlatformIO: serial monitor", "run", "pio", "pio device monitor".into());
    }
    b.add(
        "gcc-run-file",
        "Compile & run this file",
        "run",
        "cc",
        if cfg!(windows) {
            "cc {file} -o %TEMP%\\cascade-ide-run.exe && %TEMP%\\cascade-ide-run.exe".into()
        } else {
            "cc -g -Wall {file} -o /tmp/cascade-ide-run && /tmp/cascade-ide-run".into()
        },
    )
    .file(&["c"]);
    b.add(
        "gpp-run-file",
        "Compile & run this file (C++)",
        "run",
        "c++",
        if cfg!(windows) {
            "c++ -std=c++20 {file} -o %TEMP%\\cascade-ide-run.exe && %TEMP%\\cascade-ide-run.exe".into()
        } else {
            "c++ -std=c++20 -g -Wall {file} -o /tmp/cascade-ide-run && /tmp/cascade-ide-run".into()
        },
    )
    .file(&["cpp", "cc", "cxx"]);
    Some(Toolset { id: "clion", name: "C / C++", ide: "CLion", cwd: cwd.to_string(), reasons, tools: b.tools })
}

fn jvm(dir: &Path, cwd: &str) -> Vec<Toolset> {
    let mut out = Vec::new();
    let gradle_files: String = [
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
        "app/build.gradle",
        "app/build.gradle.kts",
    ]
    .iter()
    .map(|f| read(&dir.join(f)))
    .collect::<Vec<_>>()
    .join("\n");
    let pom = read(&dir.join("pom.xml"));
    let sbt = dir.join("build.sbt").exists();
    if gradle_files.trim().is_empty() && pom.is_empty() && !sbt {
        return out;
    }
    let android = gradle_files.contains("com.android.application")
        || gradle_files.contains("com.android.library")
        || gradle_files.contains("id(\"com.android")
        || dir.join("app/src/main/AndroidManifest.xml").exists();
    let mut b = B { set: "intellij", cwd, extra: vec![dir.to_path_buf()], tools: Vec::new() };
    let mut reasons = Vec::new();
    let spring = gradle_files.contains("org.springframework.boot") || pom.contains("spring-boot");
    if !gradle_files.trim().is_empty() {
        reasons.push("Gradle".into());
        let gw = if dir.join("gradlew").exists() {
            if cfg!(windows) { "gradlew.bat".to_string() } else { "./gradlew".to_string() }
        } else {
            "gradle".into()
        };
        let bin = if gw.starts_with("./") { "gradlew" } else { gw.as_str() };
        let bin = bin.to_string();
        b.add("gradle-build", "Gradle: build", "build", &bin, format!("{gw} build"));
        b.add("gradle-test", "Gradle: test", "test", &bin, format!("{gw} test"));
        b.add("gradle-test-class", "Gradle: test this class", "test", &bin, format!("{gw} test --tests {{class}}"))
            .file(JVM)
            .tests();
        b.add("gradle-clean", "Gradle: clean", "build", &bin, format!("{gw} clean"));
        b.add("gradle-deps", "Gradle: dependencies", "deps", &bin, format!("{gw} dependencies"));
        b.add("gradle-tasks", "Gradle: tasks", "script", &bin, format!("{gw} tasks"));
        if gradle_files.contains("application") && !android {
            b.add("gradle-run", "Gradle: run", "run", &bin, format!("{gw} run"));
        }
        if spring {
            b.add("gradle-bootrun", "Spring Boot: bootRun", "run", &bin, format!("{gw} bootRun"));
        }
        if gradle_files.contains("ktlint") {
            b.add("ktlint", "ktlint check", "lint", &bin, format!("{gw} ktlintCheck"));
        }
        if gradle_files.contains("detekt") {
            b.add("detekt", "detekt", "lint", &bin, format!("{gw} detekt"));
        }
        if gradle_files.contains("spotless") {
            b.add("spotless", "Spotless: apply", "format", &bin, format!("{gw} spotlessApply"));
        }
        if android {
            let mut a = B { set: "android", cwd, extra: b.extra.clone(), tools: Vec::new() };
            a.add("assemble-debug", "Assemble debug APK", "build", &bin, format!("{gw} assembleDebug"));
            a.add("install-debug", "Install debug on device", "run", &bin, format!("{gw} installDebug"));
            a.add("bundle-release", "Bundle release (AAB)", "build", &bin, format!("{gw} bundleRelease"));
            a.add("lint", "Android lint", "lint", &bin, format!("{gw} lint"));
            a.add("unit-test", "Unit tests", "test", &bin, format!("{gw} testDebugUnitTest"));
            a.add("instrumented", "Instrumented tests", "test", &bin, format!("{gw} connectedAndroidTest"));
            a.add("devices", "adb devices", "run", "adb", "adb devices -l".into());
            a.add("logcat", "adb logcat", "run", "adb", "adb logcat -v color".into());
            a.add("avds", "List emulators", "run", "emulator", "emulator -list-avds".into());
            let mut r = vec!["Android Gradle plugin".to_string()];
            if gradle_files.contains("compose") {
                r.push("Jetpack Compose".into());
            }
            out.push(Toolset {
                id: "android",
                name: "Android",
                ide: "Android Studio",
                cwd: cwd.to_string(),
                reasons: r,
                tools: a.tools,
            });
        }
    }
    if !pom.is_empty() {
        reasons.push("Maven".into());
        let mvn = if dir.join("mvnw").exists() { if cfg!(windows) { "mvnw.cmd" } else { "./mvnw" } } else { "mvn" };
        let bin = if mvn == "./mvnw" { "mvnw" } else { mvn };
        b.add("mvn-compile", "Maven: compile", "build", bin, format!("{mvn} compile"));
        b.add("mvn-test", "Maven: test", "test", bin, format!("{mvn} test"));
        b.add("mvn-test-class", "Maven: test this class", "test", bin, format!("{mvn} test -Dtest={{class}}"))
            .file(JVM)
            .tests();
        b.add("mvn-package", "Maven: package", "build", bin, format!("{mvn} package"));
        b.add("mvn-verify", "Maven: verify", "test", bin, format!("{mvn} verify"));
        b.add("mvn-clean", "Maven: clean", "build", bin, format!("{mvn} clean"));
        b.add("mvn-tree", "Maven: dependency tree", "deps", bin, format!("{mvn} dependency:tree"));
        b.add(
            "mvn-updates",
            "Maven: dependency updates",
            "deps",
            bin,
            format!("{mvn} versions:display-dependency-updates"),
        );
        if spring {
            b.add("mvn-spring", "Spring Boot: run", "run", bin, format!("{mvn} spring-boot:run"));
        }
        if pom.contains("quarkus") {
            reasons.push("Quarkus".into());
            b.add("quarkus-dev", "Quarkus: dev", "run", bin, format!("{mvn} quarkus:dev"));
        }
    }
    if spring {
        reasons.push("Spring Boot".into());
    }
    if sbt {
        reasons.push("sbt".into());
        b.add("sbt-compile", "sbt compile", "build", "sbt", "sbt compile".into());
        b.add("sbt-test", "sbt test", "test", "sbt", "sbt test".into());
        b.add("sbt-run", "sbt run", "run", "sbt", "sbt run".into());
        b.add("sbt-fmt", "sbt scalafmtAll", "format", "sbt", "sbt scalafmtAll".into());
    }
    b.add("java-file", "Java: run this file", "run", "java", "java {file}".into()).file(&["java"]);
    b.add("kotlin-script", "Kotlin: run this script", "run", "kotlin", "kotlin {file}".into()).file(&["kts"]);
    if b.tools.len() > 2 {
        out.insert(
            0,
            Toolset {
                id: "intellij",
                name: "Java / Kotlin",
                ide: "IntelliJ IDEA",
                cwd: cwd.to_string(),
                reasons,
                tools: b.tools,
            },
        );
    }
    out
}

fn dotnet(dir: &Path, cwd: &str) -> Option<Toolset> {
    let entries: Vec<String> =
        std::fs::read_dir(dir).ok()?.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    let sln = entries.iter().find(|n| n.ends_with(".sln") || n.ends_with(".slnx"));
    let projects: Vec<&String> =
        entries.iter().filter(|n| n.ends_with(".csproj") || n.ends_with(".fsproj") || n.ends_with(".vbproj")).collect();
    if sln.is_none() && projects.is_empty() {
        return None;
    }
    let mut b = B { set: "rider", cwd, extra: vec![], tools: Vec::new() };
    let mut reasons: Vec<String> =
        sln.iter().map(|s| s.to_string()).chain(projects.iter().map(|p| p.to_string())).take(3).collect();
    b.add("restore", "dotnet restore", "setup", "dotnet", "dotnet restore".into());
    b.add("build", "dotnet build", "build", "dotnet", "dotnet build".into());
    b.add("test", "dotnet test", "test", "dotnet", "dotnet test".into());
    b.add(
        "test-class",
        "dotnet test: this class",
        "test",
        "dotnet",
        "dotnet test --filter FullyQualifiedName~{class}".into(),
    )
    .file(CS)
    .tests();
    b.add("format", "dotnet format", "format", "dotnet", "dotnet format".into());
    b.add("clean", "dotnet clean", "build", "dotnet", "dotnet clean".into());
    b.add("outdated", "dotnet list package --outdated", "deps", "dotnet", "dotnet list package --outdated".into());
    b.add(
        "vulnerable",
        "dotnet list package --vulnerable",
        "deps",
        "dotnet",
        "dotnet list package --vulnerable".into(),
    );
    b.add("publish", "dotnet publish -c Release", "build", "dotnet", "dotnet publish -c Release".into());
    let all: String = projects.iter().map(|p| read(&dir.join(p))).collect::<Vec<_>>().join("\n");
    for p in projects.iter().take(10) {
        let text = read(&dir.join(p));
        if text.contains("<OutputType>Exe")
            || text.contains("Microsoft.NET.Sdk.Web")
            || text.contains("Microsoft.NET.Sdk.Worker")
        {
            b.add(
                &format!("run:{p}"),
                &format!("dotnet run --project {p}"),
                "run",
                "dotnet",
                format!("dotnet run --project {}", quote(p)),
            );
            b.add(
                &format!("watch:{p}"),
                &format!("dotnet watch --project {p}"),
                "run",
                "dotnet",
                format!("dotnet watch --project {}", quote(p)),
            );
        }
    }
    if all.contains("Microsoft.NET.Sdk.Web") {
        reasons.push("ASP.NET Core".into());
    }
    if all.contains("Microsoft.EntityFrameworkCore") {
        reasons.push("Entity Framework Core".into());
        b.add("ef-update", "EF Core: database update", "db", "dotnet-ef", "dotnet ef database update".into()).confirm();
        b.add("ef-migrations", "EF Core: list migrations", "db", "dotnet-ef", "dotnet ef migrations list".into());
    }
    if all.contains("Unity") || dir.join("ProjectSettings/ProjectVersion.txt").exists() {
        reasons.push("Unity".into());
    }
    if all.contains("Maui") || all.contains("<UseMaui>") {
        reasons.push(".NET MAUI".into());
    }
    b.add("script-file", "dotnet run: this C# file", "run", "dotnet", "dotnet run {file}".into()).file(&["cs"]);
    Some(Toolset { id: "rider", name: ".NET", ide: "Rider", cwd: cwd.to_string(), reasons, tools: b.tools })
}

fn php(dir: &Path, cwd: &str) -> Option<Toolset> {
    let text = read(&dir.join("composer.json"));
    let artisan = dir.join("artisan").exists();
    if text.is_empty() && !artisan {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let mut deps: Vec<String> = Vec::new();
    for k in ["require", "require-dev"] {
        if let Some(o) = v.get(k).and_then(|x| x.as_object()) {
            deps.extend(o.keys().cloned());
        }
    }
    let has = |n: &str| deps.iter().any(|d| d == n || d.starts_with(&format!("{n}/")));
    let mut b = B { set: "phpstorm", cwd, extra: vec![dir.join("vendor/bin")], tools: Vec::new() };
    let mut reasons = vec!["composer.json".to_string()];
    b.add("composer-install", "composer install", "setup", "composer", "composer install".into()).confirm();
    b.add("composer-outdated", "composer outdated", "deps", "composer", "composer outdated --direct".into());
    b.add("composer-audit", "composer audit", "deps", "composer", "composer audit".into());
    b.add("composer-dump", "composer dump-autoload", "generate", "composer", "composer dump-autoload".into());
    if let Some(s) = v.get("scripts").and_then(|x| x.as_object()) {
        for n in s.keys().filter(|n| safe_name(n) && !n.starts_with("pre-") && !n.starts_with("post-")).take(30) {
            b.add(
                &format!("script:{n}"),
                &format!("composer run {n}"),
                "script",
                "composer",
                format!("composer run {n}"),
            );
        }
    }
    let vb = |t: &str| if cfg!(windows) { format!("vendor\\bin\\{t}") } else { format!("vendor/bin/{t}") };
    if has("phpunit/phpunit") {
        reasons.push("PHPUnit".into());
        b.add("phpunit", "PHPUnit: all", "test", "phpunit", vb("phpunit"));
        b.add("phpunit-file", "PHPUnit: this file", "test", "phpunit", vb("phpunit {file}")).file(PHP).tests();
    }
    if has("pestphp/pest") {
        reasons.push("Pest".into());
        b.add("pest", "Pest: all", "test", "pest", vb("pest"));
        b.add("pest-file", "Pest: this file", "test", "pest", vb("pest {file}")).file(PHP).tests();
    }
    if has("phpstan/phpstan") || has("larastan/larastan") {
        b.add("phpstan", "PHPStan", "lint", "phpstan", vb("phpstan analyse"));
    }
    if has("vimeo/psalm") {
        b.add("psalm", "Psalm", "lint", "psalm", vb("psalm"));
    }
    if has("friendsofphp/php-cs-fixer") {
        b.add("cs-fixer-file", "PHP CS Fixer: this file", "format", "php-cs-fixer", vb("php-cs-fixer fix {file}"))
            .file(PHP);
    }
    if has("laravel/pint") {
        b.add("pint-file", "Pint: this file", "format", "pint", vb("pint {file}")).file(PHP);
    }
    if artisan || has("laravel/framework") {
        reasons.push("Laravel".into());
        b.add("artisan-serve", "Artisan: serve", "run", "php", "php artisan serve".into());
        b.add("artisan-migrate", "Artisan: migrate", "db", "php", "php artisan migrate".into()).confirm();
        b.add("artisan-status", "Artisan: migrate:status", "db", "php", "php artisan migrate:status".into());
        b.add("artisan-routes", "Artisan: route:list", "run", "php", "php artisan route:list".into());
        b.add("artisan-test", "Artisan: test", "test", "php", "php artisan test".into());
        b.add("artisan-tinker", "Artisan: tinker", "run", "php", "php artisan tinker".into());
        b.add("artisan-clear", "Artisan: optimize:clear", "build", "php", "php artisan optimize:clear".into());
    }
    if dir.join("bin/console").exists() && has("symfony") {
        reasons.push("Symfony".into());
        b.add("sf-routes", "Symfony: debug:router", "run", "php", "php bin/console debug:router".into());
        b.add("sf-cache", "Symfony: cache:clear", "build", "php", "php bin/console cache:clear".into());
        b.add(
            "sf-migrate",
            "Doctrine: migrate",
            "db",
            "php",
            "php bin/console doctrine:migrations:migrate --no-interaction".into(),
        )
        .confirm();
    }
    b.add("php-lint-file", "php -l: this file", "lint", "php", "php -l {file}".into()).file(PHP);
    b.add("php-run-file", "PHP: run this file", "run", "php", "php {file}".into()).file(PHP);
    Some(Toolset { id: "phpstorm", name: "PHP", ide: "PhpStorm", cwd: cwd.to_string(), reasons, tools: b.tools })
}

fn ruby(dir: &Path, cwd: &str) -> Option<Toolset> {
    let gemfile = read(&dir.join("Gemfile"));
    if gemfile.is_empty() {
        return None;
    }
    let mut b = B { set: "rubymine", cwd, extra: vec![dir.join("bin")], tools: Vec::new() };
    let mut reasons = vec!["Gemfile".to_string()];
    let has = |n: &str| gemfile.contains(&format!("'{n}'")) || gemfile.contains(&format!("\"{n}\""));
    b.add("bundle-install", "bundle install", "setup", "bundle", "bundle install".into()).confirm();
    b.add("bundle-outdated", "bundle outdated", "deps", "bundle", "bundle outdated".into());
    b.add("ruby-file", "Ruby: run this file", "run", "ruby", "ruby {file}".into()).file(RB);
    if has("rspec") || has("rspec-rails") || dir.join("spec").is_dir() {
        reasons.push("RSpec".into());
        b.add("rspec", "RSpec: all", "test", "bundle", "bundle exec rspec".into());
        b.add("rspec-file", "RSpec: this file", "test", "bundle", "bundle exec rspec {file}".into()).file(RB).tests();
    }
    if has("rubocop") {
        b.add("rubocop", "RuboCop", "lint", "bundle", "bundle exec rubocop".into());
        b.add("rubocop-file", "RuboCop: fix this file", "format", "bundle", "bundle exec rubocop -a {file}".into())
            .file(RB);
    }
    if has("rails") {
        reasons.push("Rails".into());
        let r = if dir.join("bin/rails").exists() { "bin/rails" } else { "bundle exec rails" };
        b.add("rails-server", "Rails: server", "run", "", format!("{r} server"));
        b.add("rails-console", "Rails: console", "run", "", format!("{r} console"));
        b.add("rails-migrate", "Rails: db:migrate", "db", "", format!("{r} db:migrate")).confirm();
        b.add("rails-status", "Rails: db:migrate:status", "db", "", format!("{r} db:migrate:status"));
        b.add("rails-routes", "Rails: routes", "run", "", format!("{r} routes"));
        b.add("rails-test", "Rails: test", "test", "", format!("{r} test"));
        b.add("rails-test-file", "Rails: test this file", "test", "", format!("{r} test {{file}}")).file(RB).tests();
    } else if dir.join("Rakefile").exists() {
        b.add("rake-test", "rake test", "test", "bundle", "bundle exec rake test".into());
        b.add("rake-tasks", "rake -T", "script", "bundle", "bundle exec rake -T".into());
    }
    Some(Toolset { id: "rubymine", name: "Ruby", ide: "RubyMine", cwd: cwd.to_string(), reasons, tools: b.tools })
}

fn dart(dir: &Path, cwd: &str) -> Option<Toolset> {
    let spec = read(&dir.join("pubspec.yaml"));
    if spec.is_empty() {
        return None;
    }
    let flutter = spec.contains("sdk: flutter");
    let c = if flutter { "flutter" } else { "dart" };
    let mut b = B { set: "flutter", cwd, extra: vec![], tools: Vec::new() };
    b.add("pub-get", &format!("{c} pub get"), "setup", c, format!("{c} pub get"));
    b.add("pub-outdated", &format!("{c} pub outdated"), "deps", c, format!("{c} pub outdated"));
    b.add("analyze", &format!("{c} analyze"), "lint", c, format!("{c} analyze"));
    b.add("test", &format!("{c} test"), "test", c, format!("{c} test"));
    b.add("test-file", &format!("{c} test: this file"), "test", c, format!("{c} test {{file}}")).file(DART).tests();
    b.add("format-file", "dart format: this file", "format", "dart", "dart format {file}".into()).file(DART);
    b.add("fix", "dart fix --apply", "format", "dart", "dart fix --apply".into()).confirm();
    if flutter {
        b.add("run", "flutter run", "run", "flutter", "flutter run".into());
        b.add("devices", "flutter devices", "run", "flutter", "flutter devices".into());
        b.add("doctor", "flutter doctor", "setup", "flutter", "flutter doctor".into());
        b.add("build-apk", "flutter build apk", "build", "flutter", "flutter build apk".into());
        b.add("build-web", "flutter build web", "build", "flutter", "flutter build web".into());
        b.add("clean", "flutter clean", "build", "flutter", "flutter clean".into());
    } else {
        b.add("run", "dart run", "run", "dart", "dart run".into());
        b.add("run-file", "dart run: this file", "run", "dart", "dart run {file}".into()).file(DART);
    }
    if spec.contains("build_runner") {
        b.add(
            "build-runner",
            "build_runner build",
            "generate",
            "dart",
            "dart run build_runner build --delete-conflicting-outputs".into(),
        );
    }
    Some(Toolset {
        id: "flutter",
        name: if flutter { "Flutter" } else { "Dart" },
        ide: "Android Studio (Flutter)",
        cwd: cwd.to_string(),
        reasons: vec![if flutter { "Flutter SDK".into() } else { "pubspec.yaml".into() }],
        tools: b.tools,
    })
}

fn misc(dir: &Path, cwd: &str) -> Vec<Toolset> {
    let mut out = Vec::new();
    if dir.join("mix.exs").exists() {
        let mix = read(&dir.join("mix.exs"));
        let mut b = B { set: "elixir", cwd, extra: vec![], tools: Vec::new() };
        b.add("deps", "mix deps.get", "setup", "mix", "mix deps.get".into());
        b.add("compile", "mix compile", "build", "mix", "mix compile".into());
        b.add("test", "mix test", "test", "mix", "mix test".into());
        b.add("test-file", "mix test: this file", "test", "mix", "mix test {file}".into()).file(&["exs", "ex"]).tests();
        b.add("format", "mix format", "format", "mix", "mix format".into());
        let mut reasons = vec!["mix.exs".to_string()];
        if mix.contains(":phoenix") {
            reasons.push("Phoenix".into());
            b.add("phx-server", "Phoenix: server", "run", "mix", "mix phx.server".into());
            b.add("phx-routes", "Phoenix: routes", "run", "mix", "mix phx.routes".into());
        }
        if mix.contains(":ecto") {
            b.add("ecto-migrate", "Ecto: migrate", "db", "mix", "mix ecto.migrate".into()).confirm();
        }
        if mix.contains(":credo") {
            b.add("credo", "Credo", "lint", "mix", "mix credo".into());
        }
        out.push(Toolset {
            id: "elixir",
            name: "Elixir",
            ide: "IntelliJ Elixir",
            cwd: cwd.to_string(),
            reasons,
            tools: b.tools,
        });
    }
    if dir.join("Package.swift").exists() {
        let mut b = B { set: "swift", cwd, extra: vec![], tools: Vec::new() };
        b.add("build", "swift build", "build", "swift", "swift build".into());
        b.add("test", "swift test", "test", "swift", "swift test".into());
        b.add("run", "swift run", "run", "swift", "swift run".into());
        b.add("resolve", "swift package resolve", "setup", "swift", "swift package resolve".into());
        if which("swiftlint", &[]) {
            b.add("swiftlint", "SwiftLint", "lint", "swiftlint", "swiftlint".into());
        }
        out.push(Toolset {
            id: "swift",
            name: "Swift",
            ide: "AppCode",
            cwd: cwd.to_string(),
            reasons: vec!["Package.swift".into()],
            tools: b.tools,
        });
    }
    if dir.join("build.zig").exists() {
        let mut b = B { set: "zig", cwd, extra: vec![], tools: Vec::new() };
        b.add("build", "zig build", "build", "zig", "zig build".into());
        b.add("test", "zig build test", "test", "zig", "zig build test".into());
        b.add("run", "zig build run", "run", "zig", "zig build run".into());
        b.add("fmt-file", "zig fmt: this file", "format", "zig", "zig fmt {file}".into()).file(&["zig"]);
        out.push(Toolset {
            id: "zig",
            name: "Zig",
            ide: "Zig",
            cwd: cwd.to_string(),
            reasons: vec!["build.zig".into()],
            tools: b.tools,
        });
    }
    if has_ext(dir, TF, 1) {
        let mut b = B { set: "terraform", cwd, extra: vec![], tools: Vec::new() };
        let tf = if which("tofu", &[]) && !which("terraform", &[]) { "tofu" } else { "terraform" };
        b.add("init", &format!("{tf} init"), "setup", tf, format!("{tf} init"));
        b.add("validate", &format!("{tf} validate"), "lint", tf, format!("{tf} validate"));
        b.add("fmt", &format!("{tf} fmt"), "format", tf, format!("{tf} fmt -recursive"));
        b.add("plan", &format!("{tf} plan"), "run", tf, format!("{tf} plan"));
        b.add("apply", &format!("{tf} apply"), "run", tf, format!("{tf} apply")).confirm();
        out.push(Toolset {
            id: "terraform",
            name: "Terraform",
            ide: "IntelliJ (HCL)",
            cwd: cwd.to_string(),
            reasons: vec!["*.tf".into()],
            tools: b.tools,
        });
    }
    if dir.join("Chart.yaml").exists()
        || dir.join("kustomization.yaml").exists()
        || dir.join("k8s").is_dir()
        || dir.join("kubernetes").is_dir()
        || dir.join("helm").is_dir()
    {
        let mut b = B { set: "kubernetes", cwd, extra: vec![], tools: Vec::new() };
        let mut reasons = Vec::new();
        if dir.join("Chart.yaml").exists() {
            reasons.push("Helm chart".into());
            b.add("helm-lint", "helm lint", "lint", "helm", "helm lint .".into());
            b.add("helm-template", "helm template", "generate", "helm", "helm template .".into());
        }
        if dir.join("kustomization.yaml").exists() {
            reasons.push("Kustomize".into());
            b.add("kustomize", "kubectl kustomize", "generate", "kubectl", "kubectl kustomize .".into());
        }
        b.add(
            "dry-run-file",
            "kubectl apply --dry-run: this file",
            "lint",
            "kubectl",
            "kubectl apply --dry-run=client -f {file}".into(),
        )
        .file(&["yaml", "yml"]);
        b.add("apply-file", "kubectl apply: this file", "run", "kubectl", "kubectl apply -f {file}".into())
            .file(&["yaml", "yml"])
            .confirm();
        b.add("pods", "kubectl get pods", "run", "kubectl", "kubectl get pods".into());
        b.add("context", "kubectl current context", "run", "kubectl", "kubectl config current-context".into());
        if reasons.is_empty() {
            reasons.push("Kubernetes manifests".into());
        }
        out.push(Toolset {
            id: "kubernetes",
            name: "Kubernetes",
            ide: "IntelliJ (Kubernetes)",
            cwd: cwd.to_string(),
            reasons,
            tools: b.tools,
        });
    }
    if dir.join("ansible.cfg").exists()
        || dir.join("playbook.yml").exists()
        || dir.join("site.yml").exists() && dir.join("roles").is_dir()
    {
        let mut b = B { set: "ansible", cwd, extra: vec![], tools: Vec::new() };
        b.add(
            "check-file",
            "ansible-playbook --check: this file",
            "lint",
            "ansible-playbook",
            "ansible-playbook --check {file}".into(),
        )
        .file(&["yml", "yaml"]);
        b.add("lint", "ansible-lint", "lint", "ansible-lint", "ansible-lint".into());
        out.push(Toolset {
            id: "ansible",
            name: "Ansible",
            ide: "IntelliJ (Ansible)",
            cwd: cwd.to_string(),
            reasons: vec!["ansible.cfg".into()],
            tools: b.tools,
        });
    }
    out
}

pub fn compose_services(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_services = false;
    let mut child_indent: Option<usize> = None;
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            in_services = line.trim_end() == "services:";
            child_indent = None;
            continue;
        }
        if !in_services {
            continue;
        }
        let ci = *child_indent.get_or_insert(indent);
        if indent == ci
            && let Some(name) = line.trim().strip_suffix(':')
        {
            let name = name.trim_matches(['"', '\'']);
            if safe_name(name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

fn docker(dir: &Path, cwd: &str) -> Option<Toolset> {
    let compose = ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"]
        .into_iter()
        .find(|f| dir.join(f).exists());
    let dockerfile = dir.join("Dockerfile").exists() || dir.join("dockerfile").exists();
    let devcontainer = dir.join(".devcontainer").is_dir();
    if compose.is_none() && !dockerfile && !devcontainer {
        return None;
    }
    let mut b = B { set: "docker", cwd, extra: vec![], tools: Vec::new() };
    let mut reasons = Vec::new();
    let engine = if !which("docker", &[]) && which("podman", &[]) { "podman" } else { "docker" };
    if dockerfile {
        reasons.push("Dockerfile".into());
        let tag = dir
            .file_name()
            .map(|n| {
                n.to_string_lossy()
                    .to_lowercase()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "app".into());
        b.add("build", &format!("{engine} build -t {tag}"), "build", engine, format!("{engine} build -t {tag} ."));
        b.add("run", &format!("{engine} run --rm {tag}"), "run", engine, format!("{engine} run --rm -it {tag}"));
        if which("hadolint", &[]) {
            b.add("hadolint", "hadolint Dockerfile", "lint", "hadolint", "hadolint Dockerfile".into());
        }
    }
    if let Some(f) = compose {
        reasons.push(f.to_string());
        let c = format!("{engine} compose -f {f}");
        b.add("up", "compose up -d", "run", engine, format!("{c} up -d"));
        b.add("up-build", "compose up --build -d", "run", engine, format!("{c} up --build -d"));
        b.add("down", "compose down", "run", engine, format!("{c} down"));
        b.add("ps", "compose ps", "run", engine, format!("{c} ps"));
        b.add("logs", "compose logs -f", "run", engine, format!("{c} logs -f --tail=200"));
        b.add("pull", "compose pull", "setup", engine, format!("{c} pull"));
        b.add("config", "compose config (validate)", "lint", engine, format!("{c} config --quiet"));
        for s in compose_services(&read(&dir.join(f))).into_iter().take(20) {
            b.add(&format!("up:{s}"), &format!("{s}: up"), "run", engine, format!("{c} up -d {s}"));
            b.add(&format!("logs:{s}"), &format!("{s}: logs"), "run", engine, format!("{c} logs -f --tail=200 {s}"));
            b.add(&format!("restart:{s}"), &format!("{s}: restart"), "run", engine, format!("{c} restart {s}"));
            b.add(&format!("sh:{s}"), &format!("{s}: shell"), "run", engine, format!("{c} exec {s} sh"));
        }
    }
    if devcontainer {
        reasons.push("Dev Container".into());
        if which("devcontainer", &[]) {
            b.add(
                "devcontainer-up",
                "devcontainer up",
                "setup",
                "devcontainer",
                "devcontainer up --workspace-folder .".into(),
            );
        }
    }
    b.add("containers", &format!("{engine} ps"), "run", engine, format!("{engine} ps"));
    b.add("images", &format!("{engine} images"), "run", engine, format!("{engine} images"));
    b.add("prune", &format!("{engine} system prune"), "run", engine, format!("{engine} system prune -f")).confirm();
    Some(Toolset { id: "docker", name: "Docker", ide: "Docker plugin", cwd: cwd.to_string(), reasons, tools: b.tools })
}

fn detect_dir(dir: &Path, cwd: &str) -> Vec<Toolset> {
    let mut out: Vec<Toolset> = Vec::new();
    out.extend(node(dir, cwd));
    out.extend(deno(dir, cwd));
    out.extend(python(dir, cwd));
    out.extend(go(dir, cwd));
    out.extend(rust(dir, cwd));
    out.extend(cpp(dir, cwd));
    out.extend(jvm(dir, cwd));
    out.extend(dotnet(dir, cwd));
    out.extend(php(dir, cwd));
    out.extend(ruby(dir, cwd));
    out.extend(dart(dir, cwd));
    out.extend(misc(dir, cwd));
    out.extend(docker(dir, cwd));
    out
}

const MARKERS: &[&str] = &[
    "package.json",
    "deno.json",
    "pyproject.toml",
    "requirements.txt",
    "manage.py",
    "go.mod",
    "Cargo.toml",
    "CMakeLists.txt",
    "Makefile",
    "build.gradle",
    "build.gradle.kts",
    "pom.xml",
    "composer.json",
    "Gemfile",
    "pubspec.yaml",
    "mix.exs",
    "Package.swift",
    "build.zig",
    "Dockerfile",
    "compose.yaml",
    "docker-compose.yml",
];

pub fn detect(root: &Path) -> Vec<Toolset> {
    let mut out = detect_dir(root, "");
    let root_manifest = read(&root.join("Cargo.toml"));
    let ignore = super::search::Ignore::load(root);
    let walker = crate::walkdir::WalkDir::new(root).min_depth(1).max_depth(3).into_iter().filter_entry(|e| {
        let n = e.file_name().to_string_lossy();
        e.file_type().is_dir()
            && !n.starts_with('.')
            && !crate::lang::index::SKIP_DIRS.contains(&n.as_ref())
            && !matches!(n.as_ref(), "vendor" | "examples" | "testdata" | "fixtures" | "tests" | "test" | "docs")
    });
    for e in walker.flatten().take(3000) {
        let dir = e.path();
        let rel = dir.strip_prefix(root).unwrap_or(dir).to_string_lossy().replace('\\', "/");
        if ignore.ignored(&rel) || !MARKERS.iter().any(|m| dir.join(m).exists()) {
            continue;
        }
        if dir.join("Cargo.toml").exists() && root_manifest.contains("[workspace]") {
            continue;
        }
        out.extend(detect_dir(dir, &rel));
        if out.len() > 40 {
            break;
        }
    }
    out
}

fn to_rel(root: &Path, file: &Path) -> String {
    file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\', "/")
}

fn java_class(file: &Path) -> String {
    let text = read(file);
    let pkg = Regex::new(r"(?m)^\s*package\s+([\w.]+)").expect("valid").captures(&text).map(|c| c[1].to_string());
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    match pkg {
        Some(p) => format!("{p}.{stem}"),
        None => stem,
    }
}

fn rust_module(root: &Path, file: &Path) -> String {
    let rel = to_rel(root, file);
    let rel = rel.strip_prefix("src/").unwrap_or(&rel).trim_end_matches(".rs").to_string();
    let parts: Vec<&str> = rel.split('/').filter(|p| !matches!(*p, "main" | "lib" | "mod")).collect();
    parts.join("::")
}

pub fn render(root: &Path, tool: &Tool, file: Option<&Path>) -> Result<String, String> {
    let mut cmd = tool.command.clone();
    if tool.file_scoped {
        let file = file.ok_or("open a file first")?;
        let base = root.join(&tool.cwd);
        if !file.starts_with(root) {
            return Err("the file is outside the project".into());
        }
        let rel = file
            .strip_prefix(&base)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| file.to_string_lossy().to_string());
        let dir = Path::new(&rel).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        cmd = cmd
            .replace("{file}", &quote(&rel))
            .replace("./{dir}", &quote(&if dir.is_empty() { ".".to_string() } else { format!("./{dir}") }))
            .replace("{class}", &quote(&java_class(file)))
            .replace("{module}", &quote(&rust_module(&base, file)));
    }
    Ok(cmd)
}

pub fn is_test_file(path: &Path) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)(^|[/\\])(tests?|spec|__tests__)[/\\]|[._-](test|spec)s?\.[a-z]+$|(^|[/\\])test_[^/\\]+\.py$|_test\.(go|py|exs|dart)$|Tests?\.(java|kt|cs|php|swift)$|_spec\.rb$").expect("valid"));
    re.is_match(&path.to_string_lossy())
}

fn applies(tool: &Tool, file: &Path) -> bool {
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    tool.exts.iter().any(|e| *e == ext) && (!tool.tests_only || is_test_file(file))
}

fn fix(
    set: &str,
    slug: &str,
    label: String,
    category: &'static str,
    command: String,
    cwd: &str,
    confirm: bool,
) -> Tool {
    Tool {
        id: format!("fix:{set}:{slug}"),
        label,
        category,
        command,
        cwd: cwd.to_string(),
        file_scoped: false,
        confirm,
        available: true,
        exts: &[],
        tests_only: false,
    }
}

const PY_PACKAGES: &[(&str, &str)] = &[
    ("cv2", "opencv-python"),
    ("PIL", "pillow"),
    ("yaml", "pyyaml"),
    ("sklearn", "scikit-learn"),
    ("skimage", "scikit-image"),
    ("bs4", "beautifulsoup4"),
    ("dotenv", "python-dotenv"),
    ("jwt", "PyJWT"),
    ("attr", "attrs"),
    ("Crypto", "pycryptodome"),
    ("dateutil", "python-dateutil"),
    ("magic", "python-magic"),
    ("serial", "pyserial"),
    ("usb", "pyusb"),
    ("docx", "python-docx"),
    ("pptx", "python-pptx"),
    ("fitz", "pymupdf"),
    ("gi", "PyGObject"),
    ("OpenSSL", "pyOpenSSL"),
    ("jose", "python-jose"),
    ("multipart", "python-multipart"),
    ("google.protobuf", "protobuf"),
    ("psycopg2", "psycopg2-binary"),
    ("MySQLdb", "mysqlclient"),
    ("win32api", "pywin32"),
    ("zmq", "pyzmq"),
    ("telegram", "python-telegram-bot"),
    ("discord", "discord.py"),
];

fn python_package(module: &str) -> String {
    let top = module.split('.').next().unwrap_or(module);
    PY_PACKAGES.iter().find(|(m, _)| *m == module || *m == top).map_or(top.to_string(), |(_, p)| p.to_string())
}

pub fn suggest(
    root: &Path,
    sets: &[Toolset],
    event: Event,
    file: Option<&Path>,
    output: Option<&str>,
) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = Vec::new();
    let mut push = |tool: &Tool, reason: String, auto: bool| {
        if !out.iter().any(|s: &Suggestion| s.tool.id == tool.id) {
            let reason = if tool.available { reason } else { format!("{reason} (the tool is not installed)") };
            out.push(Suggestion { tool: tool.clone(), reason, auto: auto && !tool.confirm && tool.available });
        }
    };
    let find = |slug: &str, set: &Toolset| {
        set.tools
            .iter()
            .find(|t| t.id.split(':').skip(1).collect::<Vec<_>>().join(":").split('@').next() == Some(slug))
            .cloned()
    };
    match event {
        Event::Open => {
            for s in sets {
                let dir = root.join(&s.cwd);
                let newer = |a: &Path, b: &Path| match (
                    std::fs::metadata(a).and_then(|m| m.modified()),
                    std::fs::metadata(b).and_then(|m| m.modified()),
                ) {
                    (Ok(x), Ok(y)) => x > y,
                    (Ok(_), Err(_)) => true,
                    _ => false,
                };
                match s.id {
                    "webstorm" => {
                        let lock = ["package-lock.json", "pnpm-lock.yaml", "yarn.lock", "bun.lock", "bun.lockb"]
                            .into_iter()
                            .map(|f| dir.join(f))
                            .find(|p| p.exists());
                        if let Some(t) = find("install", s) {
                            if !dir.join("node_modules").is_dir() {
                                push(&t, "node_modules is missing".into(), false);
                            } else if lock.as_ref().is_some_and(|l| {
                                newer(l, &dir.join("node_modules/.package-lock.json"))
                                    && newer(l, &dir.join("node_modules/.modules.yaml"))
                                    && newer(l, &dir.join("node_modules/.yarn-state.yml"))
                            }) {
                                push(&t, "the lockfile changed since the last install".into(), false);
                            }
                        }
                        if let Some(t) = find("prisma-generate", s)
                            && dir.join("node_modules").is_dir()
                            && !dir.join("node_modules/.prisma/client").is_dir()
                        {
                            push(&t, "the Prisma client has not been generated".into(), false);
                        }
                    }
                    "pycharm" => {
                        if let Some(t) = find("venv", s) {
                            push(&t, "no virtualenv was found".into(), false);
                        }
                    }
                    "phpstorm" => {
                        if !dir.join("vendor").is_dir()
                            && let Some(t) = find("composer-install", s)
                        {
                            push(&t, "vendor/ is missing".into(), false);
                        }
                    }
                    "rubymine" => {
                        if !dir.join("Gemfile.lock").exists()
                            && let Some(t) = find("bundle-install", s)
                        {
                            push(&t, "Gemfile.lock is missing".into(), false);
                        }
                    }
                    "flutter" => {
                        if (!dir.join(".dart_tool").is_dir()
                            || newer(&dir.join("pubspec.yaml"), &dir.join(".dart_tool/package_config.json")))
                            && let Some(t) = find("pub-get", s)
                        {
                            push(&t, "packages are not fetched".into(), true);
                        }
                    }
                    "rider" => {
                        if !has_ext(&dir, &["assets.json"], 3)
                            && let Some(t) = find("restore", s)
                        {
                            push(&t, "NuGet packages are not restored".into(), true);
                        }
                    }
                    "clion" => {
                        if dir.join("CMakeLists.txt").exists()
                            && !dir.join("build").is_dir()
                            && !dir.join("CMakePresets.json").exists()
                            && let Some(t) = find("configure", s)
                        {
                            push(&t, "the CMake build directory does not exist".into(), true);
                        }
                    }
                    "goland" => {
                        if !dir.join("go.sum").exists()
                            && read(&dir.join("go.mod")).contains("require")
                            && let Some(t) = find("tidy", s)
                        {
                            push(&t, "go.sum is missing".into(), false);
                        }
                    }
                    "elixir" => {
                        if !dir.join("deps").is_dir()
                            && let Some(t) = find("deps", s)
                        {
                            push(&t, "deps/ is missing".into(), false);
                        }
                    }
                    _ => {}
                }
                if dir.join(".env.example").exists() && !dir.join(".env").exists() {
                    let copy = if cfg!(windows) { "copy .env.example .env" } else { "cp -n .env.example .env" };
                    push(
                        &fix("env", &s.cwd, "Create .env from .env.example".into(), "setup", copy.into(), &s.cwd, true),
                        ".env is missing".into(),
                        false,
                    );
                }
            }
        }
        Event::FileOpen | Event::Save => {
            let Some(f) = file else { return out };
            for s in sets {
                if !f.starts_with(root.join(&s.cwd)) {
                    continue;
                }
                for t in &s.tools {
                    if !t.file_scoped || !applies(t, f) {
                        continue;
                    }
                    match (t.category, event) {
                        ("test", _) if t.tests_only => push(t, "this is a test file".into(), false),
                        ("lint", Event::Save) => push(t, "check the saved file".into(), true),
                        ("format", Event::Save) => push(t, "format the saved file".into(), false),
                        _ => {}
                    }
                }
            }
        }
        Event::Output => {
            let Some(text) = output else { return out };
            let text: String = text.chars().rev().take(64 * 1024).collect::<Vec<_>>().into_iter().rev().collect();
            let first = |re: &str| Regex::new(re).expect("valid").captures(&text).map(|c| c[1].to_string());
            let set = |id: &str| sets.iter().find(|s| s.id == id);
            if let Some(m) = first(r#"Cannot find (?:module|package) '([^'./][^']*)'"#)
                .or_else(|| first(r#"Module not found: Error: Can't resolve '([^'./][^']*)'"#))
                && let Some(s) = set("webstorm")
            {
                let pkg = if m.starts_with('@') {
                    m.splitn(3, '/').take(2).collect::<Vec<_>>().join("/")
                } else {
                    m.split('/').next().unwrap_or(&m).to_string()
                };
                if safe_name(&pkg) && !pkg.starts_with("node:") {
                    let pm = node_pm(&root.join(&s.cwd));
                    let verb = if pm == "npm" { "install" } else { "add" };
                    push(
                        &fix(
                            "webstorm",
                            &format!("add:{pkg}"),
                            format!("{pm} {verb} {pkg}"),
                            "deps",
                            format!("{pm} {verb} {}", quote(&pkg)),
                            &s.cwd,
                            true,
                        ),
                        format!("module `{pkg}` is not installed"),
                        false,
                    );
                }
            }
            if let Some(m) = first(r"Could not find a declaration file for module '([^'./][^']*)'")
                && let Some(s) = set("webstorm")
            {
                let types = format!("@types/{}", m.trim_start_matches('@').replacen('/', "__", 1));
                if safe_name(&types) {
                    let pm = node_pm(&root.join(&s.cwd));
                    let verb = if pm == "npm" { "install -D" } else { "add -D" };
                    push(
                        &fix(
                            "webstorm",
                            &format!("types:{types}"),
                            format!("{pm} {verb} {types}"),
                            "deps",
                            format!("{pm} {verb} {}", quote(&types)),
                            &s.cwd,
                            true,
                        ),
                        format!("`{m}` has no type declarations"),
                        false,
                    );
                }
            }
            if let Some(m) = first(r"(?:ModuleNotFoundError|ImportError): No module named '([\w.]+)'")
                && let Some(s) = set("pycharm")
            {
                let pkg = python_package(&m);
                if safe_name(&pkg) {
                    let (py, _) = python_bin(&root.join(&s.cwd));
                    push(
                        &fix(
                            "pycharm",
                            &format!("pip:{pkg}"),
                            format!("pip install {pkg}"),
                            "deps",
                            format!("{py} -m pip install {}", quote(&pkg)),
                            &s.cwd,
                            true,
                        ),
                        format!("Python module `{m}` is missing"),
                        false,
                    );
                }
            }
            if text.contains("externally-managed-environment")
                && let Some(t) = set("pycharm").and_then(|s| find("venv", s))
            {
                push(&t, "the system Python refuses package installs".into(), false);
            }
            if (text.contains("unapplied migration") || text.contains("You have unapplied"))
                && let Some(t) = set("pycharm").and_then(|s| find("django-migrate", s))
            {
                push(&t, "there are unapplied Django migrations".into(), false);
            }
            if let Some(m) = first(r"no required module provides package ([\w./\-]+)")
                && let Some(s) = set("goland")
                && safe_name(&m)
            {
                push(
                    &fix(
                        "goland",
                        &format!("get:{m}"),
                        format!("go get {m}"),
                        "deps",
                        format!("go get {}", quote(&m)),
                        &s.cwd,
                        true,
                    ),
                    format!("package `{m}` is not in go.mod"),
                    false,
                );
            }
            if (text.contains("missing go.sum entry") || text.contains("updates to go.mod needed"))
                && let Some(t) = set("goland").and_then(|s| find("tidy", s))
            {
                push(&t, "go.mod / go.sum are out of date".into(), false);
            }
            if let Some(m) = first(
                r"(?:use of undeclared crate or module|unresolved import|failed to resolve: use of unresolved module or unlinked crate) `(\w+)`",
            ) && let Some(s) = set("rustrover")
                && !matches!(m.as_str(), "crate" | "self" | "super" | "std" | "core" | "alloc")
                && safe_name(&m)
            {
                let manifest = read(&root.join(&s.cwd).join("Cargo.toml"));
                if !mentions(&manifest, &m) && !mentions(&manifest, &m.replace('_', "-")) {
                    let krate = m.replace('_', "-");
                    push(
                        &fix(
                            "rustrover",
                            &format!("add:{krate}"),
                            format!("cargo add {krate}"),
                            "deps",
                            format!("cargo add {}", quote(&krate)),
                            &s.cwd,
                            true,
                        ),
                        format!("crate `{krate}` is not a dependency (check the name on crates.io)"),
                        false,
                    );
                }
            }
            if let Some(m) = first(r"error: no such command: `([\w-]+)`")
                && safe_name(&m)
            {
                push(
                    &fix(
                        "rustrover",
                        &format!("install:{m}"),
                        format!("cargo install cargo-{m}"),
                        "setup",
                        format!("cargo install {}", quote(&format!("cargo-{m}"))),
                        "",
                        true,
                    ),
                    format!("cargo-{m} is not installed"),
                    false,
                );
            }
            if (text.contains("@prisma/client did not initialize yet") || text.contains("prisma generate"))
                && let Some(t) = set("webstorm").and_then(|s| find("prisma-generate", s))
            {
                push(&t, "the Prisma client is out of date".into(), false);
            }
            if (text.contains("Bundler::GemNotFound")
                || text.contains("Could not find gem")
                || text.contains("Run `bundle install`"))
                && let Some(t) = set("rubymine").and_then(|s| find("bundle-install", s))
            {
                push(&t, "gems are missing".into(), false);
            }
            if text.contains("ActiveRecord::PendingMigrationError")
                && let Some(t) = set("rubymine").and_then(|s| find("rails-migrate", s))
            {
                push(&t, "there are pending Rails migrations".into(), false);
            }
            if (text.contains("vendor/autoload.php") && text.contains("No such file"))
                && let Some(t) = set("phpstorm").and_then(|s| find("composer-install", s))
            {
                push(&t, "Composer dependencies are missing".into(), false);
            }
            if text.contains("Could not resolve all")
                && let Some(t) = set("intellij").and_then(|s| find("gradle-deps", s))
            {
                push(&t, "Gradle could not resolve dependencies".into(), false);
            }
            if (text.contains("assets file") && text.contains("not found") || text.contains("NETSDK1004"))
                && let Some(t) = set("rider").and_then(|s| find("restore", s))
            {
                push(&t, "NuGet packages are not restored".into(), true);
            }
            if text.contains("Target of URI doesn't exist: 'package:")
                && let Some(t) = set("flutter").and_then(|s| find("pub-get", s))
            {
                push(&t, "Dart packages are missing".into(), true);
            }
            if let Some(port) = first(r"(?:EADDRINUSE[^\n]*?:(\d{2,5})|[Aa]ddress already in use[^\n]*?:(\d{2,5}))")
                .or_else(|| first(r"port (\d{2,5}) is already (?:in use|allocated)"))
            {
                let cmd = if cfg!(windows) {
                    format!("netstat -ano | findstr :{port}")
                } else if which("lsof", &[]) {
                    format!("lsof -nP -iTCP:{port} -sTCP:LISTEN")
                } else if cfg!(target_os = "openbsd") {
                    format!("fstat | grep ':{port}$'")
                } else if cfg!(any(target_os = "freebsd", target_os = "netbsd", target_os = "dragonfly")) {
                    format!("sockstat -l -p {port}")
                } else {
                    format!("ss -ltnp 'sport = :{port}'")
                };
                push(
                    &fix(
                        "system",
                        &format!("port:{port}"),
                        format!("Show what is using port {port}"),
                        "run",
                        cmd,
                        "",
                        false,
                    ),
                    format!("port {port} is already in use"),
                    true,
                );
            }
            // The BSDs run no Docker daemon, so there is nothing to start there.
            if !cfg!(any(target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly"))
                && (text.contains("Cannot connect to the Docker daemon")
                    || text.contains("error during connect") && text.contains("docker"))
            {
                let cmd = if cfg!(target_os = "macos") {
                    "open -a Docker"
                } else if cfg!(windows) {
                    "start \"\" \"Docker Desktop\""
                } else {
                    "systemctl --user start docker || sudo systemctl start docker"
                };
                push(
                    &fix("docker", "start", "Start the Docker engine".into(), "setup", cmd.into(), "", true),
                    "the Docker daemon is not running".into(),
                    false,
                );
            }
            for (bin, set_id, slug) in [
                ("tsc", "webstorm", "install"),
                ("eslint", "webstorm", "install"),
                ("vite", "webstorm", "install"),
                ("next", "webstorm", "install"),
                ("jest", "webstorm", "install"),
                ("vitest", "webstorm", "install"),
            ] {
                if (text.contains(&format!("{bin}: not found"))
                    || text.contains(&format!("{bin}: command not found"))
                    || text.contains(&format!("'{bin}' is not recognized")))
                    && let Some(t) = set(set_id).and_then(|s| find(slug, s))
                {
                    push(&t, format!("`{bin}` is not installed locally"), false);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cascade-ide-ts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn ids(t: &Toolset) -> Vec<String> {
        t.tools.iter().map(|x| x.id.clone()).collect()
    }

    #[test]
    fn detects_stacks() {
        let d = tmp("detect");
        std::fs::write(d.join("package.json"), r#"{"scripts":{"dev":"vite","test":"vitest","bad name;rm":"x"},"devDependencies":{"vitest":"1","typescript":"5","eslint":"9","prisma":"5"}}"#).unwrap();
        std::fs::write(d.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::create_dir_all(d.join("api")).unwrap();
        std::fs::write(
            d.join("api/pyproject.toml"),
            "[project]\ndependencies = [\"django>=5\", \"pytest\"]\n[tool.ruff]\n",
        )
        .unwrap();
        std::fs::write(d.join("api/manage.py"), "").unwrap();
        std::fs::write(
            d.join("compose.yaml"),
            "services:\n  db:\n    image: postgres\n  web:\n    build: .\nvolumes:\n  data:\n",
        )
        .unwrap();
        std::fs::write(d.join(".env.example"), "A=1").unwrap();
        let sets = detect(&d);
        let web = sets.iter().find(|s| s.id == "webstorm").unwrap();
        let w = ids(web);
        assert!(
            w.contains(&"webstorm:script:dev".to_string())
                && w.contains(&"webstorm:vitest-file".to_string())
                && w.contains(&"webstorm:prisma-migrate".to_string()),
            "{w:?}"
        );
        assert!(!w.iter().any(|i| i.contains("bad name")));
        assert_eq!(web.tools.iter().find(|t| t.id == "webstorm:script:test").unwrap().command, "pnpm run test");
        let py = sets.iter().find(|s| s.id == "pycharm").unwrap();
        assert_eq!(py.cwd, "api");
        assert!(
            ids(py).contains(&"pycharm:django-migrate@api".to_string())
                && ids(py).contains(&"pycharm:ruff-file@api".to_string()),
            "{:?}",
            ids(py)
        );
        let dk = sets.iter().find(|s| s.id == "docker").unwrap();
        assert!(ids(dk).iter().any(|i| i == "docker:logs:web") && !ids(dk).iter().any(|i| i.contains("data")));
        let open = suggest(&d, &sets, Event::Open, None, None);
        assert!(
            open.iter().any(|s| s.tool.id == "webstorm:install" && !s.auto)
                && open.iter().any(|s| s.tool.id == "fix:env:"),
            "{:?}",
            open.iter().map(|s| &s.tool.id).collect::<Vec<_>>()
        );
        let f = d.join("src/app.test.ts");
        let save = suggest(&d, &sets, Event::Save, Some(&f), None);
        assert!(save.iter().any(|s| s.tool.id == "webstorm:vitest-file"));
        let t = web.tools.iter().find(|t| t.id == "webstorm:vitest-file").unwrap();
        assert_eq!(render(&d, t, Some(&f)).unwrap(), "pnpm exec vitest run src/app.test.ts");
        let evil = d.join("src/a b;rm -rf ~.test.ts");
        assert!(render(&d, t, Some(&evil)).unwrap().ends_with("'src/a b;rm -rf ~.test.ts'") || cfg!(windows));
        assert!(render(&d, t, Some(Path::new("/etc/passwd.test.ts"))).is_err());
        let out = suggest(
            &d,
            &sets,
            Event::Output,
            None,
            Some(
                "Error: Cannot find module 'left-pad/x'\nModuleNotFoundError: No module named 'cv2'\nError: Cannot find module '$(rm -rf /)'\nlisten EADDRINUSE: address already in use :::3000",
            ),
        );
        let o: Vec<&str> = out.iter().map(|s| s.tool.command.as_str()).collect();
        assert!(o.contains(&"pnpm add left-pad"), "{o:?}");
        assert!(o.iter().any(|c| c.ends_with("-m pip install opencv-python")), "{o:?}");
        assert!(!o.iter().any(|c| c.contains("rm -rf")));
        assert!(out.iter().any(|s| s.tool.id == "fix:system:port:3000" && s.auto));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn test_files_and_modules() {
        for p in ["src/a.test.ts", "tests/x.rs", "pkg/a_test.go", "test_x.py", "FooTest.java", "spec/a_spec.rb"] {
            assert!(is_test_file(Path::new(p)), "{p}");
        }
        assert!(!is_test_file(Path::new("src/latest.ts")));
        assert_eq!(rust_module(Path::new("/r"), Path::new("/r/src/features/mod.rs")), "features");
        assert_eq!(
            compose_services("services:\n  api:\n    image: x\n    ports:\n      - 1\n  \"db\":\n    image: y\n"),
            vec!["api", "db"]
        );
    }
}

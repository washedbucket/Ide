//! Java and Kotlin: finding main classes, starting the Java debugger and reading build files for dependencies and
//! endpoints.

use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

use super::dap::LaunchConfig;

pub struct JavaDebug {
    pub port: u16,
    pub args: Value,
    pub main_class: String,
}

fn pick_main(mains: &[Value], cfg: &LaunchConfig) -> Result<Value, String> {
    if mains.is_empty() {
        return Err("no class with a main method was found".into());
    }
    if !cfg.module.is_empty() {
        return mains
            .iter()
            .find(|m| m["mainClass"] == cfg.module.as_str())
            .cloned()
            .ok_or_else(|| format!("main class {} was not found", cfg.module));
    }
    if !cfg.program.is_empty() {
        let want = Path::new(&cfg.program);
        if let Some(m) = mains.iter().find(|m| m["filePath"].as_str().is_some_and(|f| Path::new(f) == want)) {
            return Ok(m.clone());
        }
        if want.extension().is_some_and(|e| e == "java") {
            return Err(format!(
                "{} has no main method",
                want.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            ));
        }
    }
    Ok(mains[0].clone())
}

pub fn java_debug(root: &Path, cfg: &LaunchConfig) -> Result<JavaDebug, String> {
    if crate::lsp::java_debug_bundles().is_empty() {
        return Err(format!(
            "Java debugging needs the java-debug plugin: put com.microsoft.java.debug.plugin-*.jar in {} or set JAVA_DEBUG_JAR, then restart the language servers",
            crate::settings::config_dir().join("java-debug").display()
        ));
    }
    let srv = crate::lsp::server_wait(root, "java", Duration::from_secs(120))
        .map_err(|e| format!("{e}; install jdtls (Eclipse JDT Language Server)"))?;
    let t = Duration::from_secs(60);
    if cfg.request == "attach" {
        let port = srv
            .execute("vscode.java.startDebugSession", json!([]), t)?
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .ok_or("jdtls did not start a debug session; restart the language servers after adding java-debug")?;
        let mut args = json!({ "type": "java", "request": "attach", "name": "Cascade IDE", "hostName": "127.0.0.1", "port": cfg.pid.unwrap_or(5005), "timeout": 30000 });
        merge(&mut args, &cfg.extra);
        return Ok(JavaDebug { port, args, main_class: String::new() });
    }
    let end = Instant::now() + Duration::from_secs(90);
    let mains = loop {
        let r = srv.execute("vscode.java.resolveMainClass", json!([crate::lsp::uri(root)]), t)?;
        let list = r.as_array().cloned().unwrap_or_default();
        if !list.is_empty() || Instant::now() > end {
            break list;
        }
        std::thread::sleep(Duration::from_millis(1000));
    };
    let main = pick_main(&mains, cfg)?;
    let main_class = main["mainClass"].as_str().unwrap_or("").to_string();
    let project = main["projectName"].clone();
    let cp = srv.execute("vscode.java.resolveClasspath", json!([main_class, project]), t)?;
    let port = srv
        .execute("vscode.java.startDebugSession", json!([]), t)?
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .ok_or("jdtls did not start a debug session; restart the language servers after adding java-debug")?;
    let mut args = json!({
        "type": "java",
        "request": "launch",
        "name": "Cascade IDE",
        "mainClass": main_class,
        "projectName": project,
        "modulePaths": cp[0],
        "classPaths": cp[1],
        "args": cfg.args.join(" "),
        "cwd": if cfg.cwd.is_empty() { root.to_string_lossy().into_owned() } else { cfg.cwd.clone() },
        "env": cfg.env,
        "stopOnEntry": cfg.stop_on_entry,
        "console": "internalConsole",
        "noDebug": false,
    });
    merge(&mut args, &cfg.extra);
    Ok(JavaDebug { port, args, main_class })
}

fn merge(a: &mut Value, extra: &Value) {
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            a[k] = v.clone();
        }
    }
}

pub fn kotlin_main_class(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let package = text
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("package "))
        .map(|p| p.trim_end_matches(';').trim().to_string());
    if let Some(name) = text
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("@file:JvmName(\"").and_then(|r| r.split('"').next()).map(String::from))
    {
        return Some(package.map_or(name.clone(), |p| format!("{p}.{name}")));
    }
    let stem = path.file_stem()?.to_string_lossy();
    let mut cls: String = stem.chars().take(1).flat_map(char::to_uppercase).collect();
    cls.push_str(&stem[stem.chars().next()?.len_utf8()..]);
    cls.push_str("Kt");
    Some(package.map_or(cls.clone(), |p| format!("{p}.{cls}")))
}

pub fn kotlin_args(cfg: &LaunchConfig, root: &Path) -> Value {
    let main = if cfg.module.is_empty() {
        kotlin_main_class(Path::new(&cfg.program)).unwrap_or_default()
    } else {
        cfg.module.clone()
    };
    let mut a = if cfg.request == "attach" {
        json!({ "type": "kotlin", "request": "attach", "name": "Cascade IDE", "projectRoot": root, "hostName": "127.0.0.1", "port": cfg.pid.unwrap_or(5005), "timeout": 30000 })
    } else {
        json!({ "type": "kotlin", "request": "launch", "name": "Cascade IDE", "projectRoot": root, "mainClass": main, "noDebug": false })
    };
    merge(&mut a, &cfg.extra);
    a
}

fn push(out: &mut Value, key: &str, v: Value) {
    if let Some(a) = out[key].as_array_mut() {
        a.push(v);
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn re(pattern: &str) -> regex::Regex {
    regex::Regex::new(pattern).expect("valid regex")
}

fn strip_blocks(text: &str, tags: &[&str]) -> String {
    let mut out = text.to_string();
    for t in tags {
        out = re(&format!(r"(?s)<{t}\b[^>]*>.*?</{t}>")).replace_all(&out, "").into_owned();
    }
    out
}

fn tag(text: &str, name: &str) -> Option<String> {
    re(&format!(r"(?s)<{name}>\s*([^<]*?)\s*</{name}>")).captures(text).map(|c| c[1].to_string())
}

fn resolve(v: &str, props: &std::collections::HashMap<String, String>) -> String {
    re(r"\$\{([^}]+)\}")
        .replace_all(v, |c: &regex::Captures| props.get(&c[1]).cloned().unwrap_or_else(|| c[0].to_string()))
        .into_owned()
}

fn maven_model(root: &Path, dir: &Path, module: &str, out: &mut Value, depth: usize) {
    let text = re(r"(?s)<!--.*?-->").replace_all(&read(&dir.join("pom.xml")), "").into_owned();
    if text.is_empty() {
        return;
    }
    let mut props = std::collections::HashMap::new();
    if let Some(block) = re(r"(?s)<properties>(.*?)</properties>").captures(&text) {
        for c in re(r"(?s)<([\w.\-]+)>\s*([^<]*?)\s*</([\w.\-]+)>").captures_iter(&block[1]) {
            props.insert(c[1].to_string(), c[2].to_string());
        }
    }
    let head = strip_blocks(
        &text,
        &["parent", "dependencies", "dependencyManagement", "build", "profiles", "properties", "modules", "reporting"],
    );
    let parent = re(r"(?s)<parent>(.*?)</parent>").captures(&text).map(|c| c[1].to_string()).unwrap_or_default();
    let artifact = tag(&head, "artifactId")
        .unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let group = tag(&head, "groupId").or_else(|| tag(&parent, "groupId")).unwrap_or_default();
    let version = tag(&head, "version").or_else(|| tag(&parent, "version")).unwrap_or_default();
    props.insert("project.version".into(), version.clone());
    props.insert("project.groupId".into(), group.clone());
    let rel = dir.strip_prefix(root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    push(
        out,
        "modules",
        json!({ "name": artifact, "path": rel, "group": group, "version": version, "packaging": tag(&head, "packaging").unwrap_or_else(|| "jar".into()), "parent": tag(&parent, "artifactId") }),
    );
    let body = strip_blocks(&text, &["dependencyManagement", "build", "profiles"]);
    for d in re(r"(?s)<dependency>(.*?)</dependency>").captures_iter(&body) {
        let d = &d[1];
        push(
            out,
            "dependencies",
            json!({ "group": tag(d, "groupId").map(|g| resolve(&g, &props)), "artifact": tag(d, "artifactId").map(|a| resolve(&a, &props)), "version": tag(d, "version").map(|v| resolve(&v, &props)), "scope": tag(d, "scope").unwrap_or_else(|| "compile".into()), "module": if module.is_empty() { artifact.clone() } else { module.to_string() } }),
        );
    }
    if let Some(build) = re(r"(?s)<build>(.*?)</build>").captures(&text) {
        for p in re(r"(?s)<plugin>(.*?)</plugin>").captures_iter(&build[1]) {
            if let Some(a) = tag(&strip_blocks(&p[1], &["dependencies", "configuration", "executions"]), "artifactId") {
                push(out, "plugins", json!(a));
            }
        }
    }
    for p in re(r"(?s)<profile>(.*?)</profile>").captures_iter(&text) {
        if let Some(id) = tag(&p[1], "id") {
            push(out, "profiles", json!(id));
        }
    }
    if depth < 4 {
        for m in re(r"<module>\s*([^<]+?)\s*</module>").captures_iter(&text) {
            let sub = dir.join(&m[1]);
            if sub.starts_with(root) && !m[1].contains("..") {
                maven_model(root, &sub, "", out, depth + 1);
            }
        }
    }
}

fn gradle_model(root: &Path, out: &mut Value) {
    let settings = read(&root.join("settings.gradle.kts")) + &read(&root.join("settings.gradle"));
    let mut modules = vec![String::new()];
    for c in re(r#"include\s*\(?([^)\n]*)"#).captures_iter(&settings) {
        modules.extend(re(r#"["']:?([\w\-:./]+)["']"#).captures_iter(&c[1]).map(|m| m[1].replace(':', "/")));
    }
    let name = re(r#"rootProject\.name\s*=\s*["']([^"']+)"#)
        .captures(&settings)
        .map(|c| c[1].to_string())
        .unwrap_or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let dep = re(
        r#"(?m)^\s*(implementation|api|compileOnly|runtimeOnly|testImplementation|testRuntimeOnly|testCompileOnly|annotationProcessor|kapt|ksp|developmentOnly)\s*\(?\s*(?:platform\()?["']([^:"'\s]+):([^:"'\s]+)(?::([^"'\s]+))?["']"#,
    );
    let plugin = re(
        r#"(?m)^\s*(?:id\s*\(?\s*["']([\w.\-]+)["']|kotlin\s*\(\s*["']([\w.\-]+)["']\s*\)|`([\w\-]+)`|apply\s+plugin:\s*["']([\w.\-]+)["'])"#,
    );
    for m in modules.iter().filter(|m| !m.contains("..")) {
        let dir = root.join(m);
        let build = read(&dir.join("build.gradle.kts")) + &read(&dir.join("build.gradle"));
        if build.is_empty() && !m.is_empty() {
            continue;
        }
        let label = if m.is_empty() { name.clone() } else { m.clone() };
        let version = re(r#"(?m)^\s*version\s*=\s*["']([^"']+)"#).captures(&build).map(|c| c[1].to_string());
        let group = re(r#"(?m)^\s*group\s*=\s*["']([^"']+)"#).captures(&build).map(|c| c[1].to_string());
        push(
            out,
            "modules",
            json!({ "name": label, "path": m, "group": group, "version": version, "packaging": if build.contains("com.android.application") { "apk" } else { "jar" } }),
        );
        for c in dep.captures_iter(&build) {
            let scope = &c[1];
            push(
                out,
                "dependencies",
                json!({ "group": &c[2], "artifact": &c[3], "version": c.get(4).map(|x| x.as_str()), "scope": scope, "module": label }),
            );
        }
        for c in plugin.captures_iter(&build) {
            if let Some(p) = (1..=4).find_map(|i| c.get(i)) {
                push(out, "plugins", json!(p.as_str()));
            }
        }
    }
}

fn sources(root: &Path) -> Vec<std::path::PathBuf> {
    crate::walkdir::WalkDir::new(root)
        .max_depth(16)
        .into_iter()
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str().unwrap_or(""),
                "target" | "build" | "out" | ".git" | ".gradle" | "node_modules" | ".idea" | "bin"
            )
        })
        .flatten()
        .filter(|e| e.file_type().is_file() && e.path().extension().is_some_and(|x| x == "java" || x == "kt"))
        .take(20000)
        .map(|e| e.into_path())
        .collect()
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn first_string(args: &str) -> String {
    let named = re(r#"(?:value|path)\s*=\s*(?:\[|\{|arrayOf\()?\s*"([^"]*)""#).captures(args).map(|c| c[1].to_string());
    named.or_else(|| re(r#""([^"]*)""#).captures(args).map(|c| c[1].to_string())).unwrap_or_default()
}

fn join_paths(a: &str, b: &str) -> String {
    let p = format!("/{}/{}", a.trim_matches('/'), b.trim_matches('/'));
    let p = re("/+").replace_all(&p, "/").into_owned();
    if p.len() > 1 { p.trim_end_matches('/').to_string() } else { p }
}

pub fn spring_and_mains(root: &Path) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let mapping = re(r"@(Get|Post|Put|Delete|Patch|Request)Mapping\s*(\(([^)]*)\))?");
    let class_decl = re(r"\b(class|interface|object)\s+(\w+)");
    let handler = re(r"(?:fun\s+(\w+)\s*\(|(\w+)\s*\([^;{]*\)\s*(?:throws[^{]*)?\{|(\w+)\s*\()");
    let stereo = re(r"@(Component|Service|Repository|Controller|RestController|Configuration|SpringBootApplication)\b");
    let bean =
        re(r"@Bean\b[^\n]*\n\s*(?:public\s+|protected\s+|private\s+)?(?:fun\s+(\w+)|[\w<>\[\], ?]+\s+(\w+)\s*\()");
    let java_main = re(r"static\s+void\s+main\s*\(|static\s+public\s+void\s+main\s*\(");
    let kotlin_main = re(r"(?m)^fun\s+main\s*\(");
    let (mut endpoints, mut beans, mut mains) = (Vec::new(), Vec::new(), Vec::new());
    for f in sources(root) {
        let text = read(&f);
        let kotlin = f.extension().is_some_and(|x| x == "kt");
        let rel = f.to_string_lossy().into_owned();
        let pkg = re(r"(?m)^\s*package\s+([\w.]+)").captures(&text).map(|c| c[1].to_string());
        let fq = |n: &str| pkg.as_ref().map_or(n.to_string(), |p| format!("{p}.{n}"));
        let first_class = class_decl.find(&text).map_or(usize::MAX, |m| m.start());
        let mut prefix = String::new();
        if let Some(m) =
            mapping.captures(&text).filter(|m| m.get(0).is_some_and(|x| x.start() < first_class) && &m[1] == "Request")
        {
            prefix = first_string(m.get(3).map_or("", |x| x.as_str()));
        }
        for m in mapping.captures_iter(&text) {
            let start = m.get(0).map_or(0, |x| x.start());
            if start < first_class {
                continue;
            }
            let args = m.get(3).map_or("", |x| x.as_str());
            let method = match &m[1] {
                "Request" => re(r"RequestMethod\.(\w+)").captures(args).map_or("ANY".to_string(), |c| c[1].to_string()),
                other => other.to_uppercase(),
            };
            let after = &text[m.get(0).map_or(0, |x| x.end())..];
            let name = handler
                .captures_iter(after)
                .find_map(|c| {
                    (1..=3).find_map(|i| c.get(i)).map(|x| x.as_str().to_string()).filter(|n| {
                        !matches!(
                            n.as_str(),
                            "if" | "for"
                                | "while"
                                | "switch"
                                | "catch"
                                | "return"
                                | "new"
                                | "RequestParam"
                                | "PathVariable"
                                | "RequestBody"
                        )
                    })
                })
                .unwrap_or_default();
            endpoints.push(json!({ "method": method, "path": join_paths(&prefix, &first_string(args)), "handler": name, "file": rel, "line": line_of(&text, start) }));
        }
        for m in stereo.captures_iter(&text) {
            let at = m.get(0).map_or(0, |x| x.start());
            if let Some(c) = class_decl.captures(&text[at..]) {
                beans.push(json!({ "name": c[2].to_string(), "kind": m[1].to_string(), "file": rel, "line": line_of(&text, at) }));
                if &m[1] == "SpringBootApplication" {
                    mains
                        .push(json!({ "class": fq(&c[2]), "file": rel, "line": line_of(&text, at), "kind": "spring" }));
                }
            }
        }
        for c in bean.captures_iter(&text) {
            if let Some(n) = c.get(1).or(c.get(2)) {
                beans.push(json!({ "name": n.as_str(), "kind": "Bean", "file": rel, "line": line_of(&text, c.get(0).map_or(0, |x| x.start())) }));
            }
        }
        if !kotlin && let Some(m) = java_main.find(&text) {
            let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if !mains.iter().any(|x| x["class"] == fq(&stem).as_str()) {
                mains.push(
                    json!({ "class": fq(&stem), "file": rel, "line": line_of(&text, m.start()), "kind": "java" }),
                );
            }
        }
        if kotlin
            && let Some(m) = kotlin_main.find(&text)
            && let Some(cls) = kotlin_main_class(&f)
        {
            mains.push(json!({ "class": cls, "file": rel, "line": line_of(&text, m.start()), "kind": "kotlin" }));
        }
    }
    (endpoints, beans, mains)
}

pub fn main_classes(root: &Path) -> Vec<String> {
    spring_and_mains(root).2.iter().filter_map(|m| m["class"].as_str().map(String::from)).collect()
}

pub fn project(root: &Path) -> Value {
    let maven = root.join("pom.xml").is_file();
    let gradle = ["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"]
        .iter()
        .any(|f| root.join(f).is_file());
    let mut out = json!({ "tool": if maven { "maven" } else if gradle { "gradle" } else { "none" }, "modules": [], "dependencies": [], "plugins": [], "profiles": [] });
    if maven {
        maven_model(root, root, "", &mut out, 0);
        out["phases"] =
            json!(["clean", "validate", "compile", "test", "package", "verify", "install", "site", "deploy"]);
    } else if gradle {
        gradle_model(root, &mut out);
        out["phases"] =
            json!(["clean", "classes", "test", "check", "build", "assemble", "jar", "dependencies", "tasks"]);
    }
    let (endpoints, beans, mains) = spring_and_mains(root);
    let plugins: Vec<String> =
        out["plugins"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect();
    let deps = out["dependencies"].to_string();
    out["spring"] = json!(
        deps.contains("spring-boot")
            || deps.contains("org.springframework")
            || plugins.iter().any(|p| p.contains("springframework"))
    );
    out["endpoints"] = json!(endpoints);
    out["beans"] = json!(beans);
    out["mains"] = json!(mains);
    out
}

fn safe_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c))
}

pub fn command(root: &Path, task: &str, profiles: &[String], module: &str, offline: bool) -> Result<String, String> {
    let q = super::toolsets::quote;
    if !safe_name(task)
        || profiles.iter().any(|p| !safe_name(p))
        || (!module.is_empty() && !safe_name(module))
        || module.contains("..")
    {
        return Err("invalid task, profile or module name".into());
    }
    if root.join("pom.xml").is_file() {
        let mvn = if root.join("mvnw").exists() { if cfg!(windows) { "mvnw.cmd" } else { "./mvnw" } } else { "mvn" };
        let mut cmd = mvn.to_string();
        if offline {
            cmd.push_str(" -o");
        }
        if !profiles.is_empty() {
            cmd.push_str(&format!(" -P {}", q(&profiles.join(","))));
        }
        if !module.is_empty() {
            cmd.push_str(&format!(" -pl {} -am", q(module)));
        }
        return Ok(format!("{cmd} {}", task.split(' ').map(q).collect::<Vec<_>>().join(" ")));
    }
    let gw =
        if root.join("gradlew").exists() { if cfg!(windows) { "gradlew.bat" } else { "./gradlew" } } else { "gradle" };
    let task = if module.is_empty() {
        task.to_string()
    } else {
        format!(":{}:{task}", module.trim_matches('/').replace('/', ":"))
    };
    Ok(format!("{gw}{} {}", if offline { " --offline" } else { "" }, q(&task)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kotlin_main() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-kt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("app.kt");
        std::fs::write(&f, "package com.example.demo\n\nfun main() {}\n").unwrap();
        assert_eq!(kotlin_main_class(&f).as_deref(), Some("com.example.demo.AppKt"));
        std::fs::write(&f, "@file:JvmName(\"Launcher\")\npackage a.b\nfun main() {}\n").unwrap();
        assert_eq!(kotlin_main_class(&f).as_deref(), Some("a.b.Launcher"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn maven_and_spring_model() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-mvn-{}", std::process::id()));
        let web = dir.join("web/src/main/java/demo/web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(dir.join("pom.xml"), "<project><groupId>demo</groupId><artifactId>parent</artifactId><version>1.0</version><packaging>pom</packaging><properties><boot.version>3.3.0</boot.version></properties><modules><module>web</module></modules><profiles><profile><id>prod</id></profile></profiles></project>").unwrap();
        std::fs::write(dir.join("web/pom.xml"), "<project><parent><groupId>demo</groupId><artifactId>parent</artifactId><version>1.0</version></parent><artifactId>web</artifactId><properties><boot.version>3.3.0</boot.version></properties><dependencies><dependency><groupId>org.springframework.boot</groupId><artifactId>spring-boot-starter-web</artifactId><version>${boot.version}</version></dependency><dependency><groupId>org.junit.jupiter</groupId><artifactId>junit-jupiter</artifactId><scope>test</scope></dependency></dependencies><build><plugins><plugin><artifactId>spring-boot-maven-plugin</artifactId></plugin></plugins></build></project>").unwrap();
        std::fs::write(web.join("Api.java"), "package demo.web;\n\n@RestController\n@RequestMapping(\"/api\")\npublic class Api {\n    @GetMapping(\"/users/{id}\")\n    public User get(@PathVariable long id) { return null; }\n\n    @PostMapping(value = \"/users\")\n    public User create(@RequestBody User u) { return u; }\n\n    @Bean\n    public Clock clock() { return null; }\n}\n").unwrap();
        std::fs::write(web.join("App.java"), "package demo.web;\n@SpringBootApplication\npublic class App {\n    public static void main(String[] args) {}\n}\n").unwrap();
        let p = project(&dir);
        assert_eq!(p["tool"], "maven");
        assert_eq!(p["modules"].as_array().unwrap().len(), 2);
        assert_eq!(p["modules"][1]["group"], "demo");
        assert_eq!(p["profiles"][0], "prod");
        let deps = p["dependencies"].as_array().unwrap();
        assert!(
            deps.iter()
                .any(|d| d["artifact"] == "spring-boot-starter-web" && d["version"] == "3.3.0" && d["module"] == "web")
        );
        assert!(deps.iter().any(|d| d["artifact"] == "junit-jupiter" && d["scope"] == "test"));
        assert_eq!(p["spring"], true);
        let eps = p["endpoints"].as_array().unwrap();
        assert!(
            eps.iter().any(|e| e["method"] == "GET"
                && e["path"] == "/api/users/{id}"
                && e["handler"] == "get"
                && e["line"] == 6),
            "{eps:?}"
        );
        assert!(
            eps.iter().any(|e| e["method"] == "POST" && e["path"] == "/api/users" && e["handler"] == "create"),
            "{eps:?}"
        );
        let beans = p["beans"].as_array().unwrap();
        assert!(beans.iter().any(|b| b["name"] == "Api" && b["kind"] == "RestController"));
        assert!(beans.iter().any(|b| b["name"] == "clock" && b["kind"] == "Bean"));
        let mains = p["mains"].as_array().unwrap();
        assert_eq!(mains.len(), 1, "{mains:?}");
        assert_eq!(mains[0]["class"], "demo.web.App");
        assert_eq!(
            command(&dir, "package", &["prod".into()], "web", false).unwrap(),
            "mvn -P prod -pl web -am package"
        );
        assert!(command(&dir, "package; rm -rf /", &[], "", false).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn gradle_model_parses() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-gradle-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("core")).unwrap();
        std::fs::write(dir.join("settings.gradle.kts"), "rootProject.name = \"shop\"\ninclude(\":core\")\n").unwrap();
        std::fs::write(
            dir.join("build.gradle.kts"),
            "plugins {\n    id(\"org.springframework.boot\") version \"3.3.0\"\n    kotlin(\"jvm\")\n}\n",
        )
        .unwrap();
        std::fs::write(dir.join("core/build.gradle.kts"), "dependencies {\n    implementation(\"com.google.guava:guava:33.0.0-jre\")\n    testImplementation(\"org.junit.jupiter:junit-jupiter\")\n}\n").unwrap();
        let p = project(&dir);
        assert_eq!(p["tool"], "gradle");
        assert_eq!(p["modules"][0]["name"], "shop");
        assert!(
            p["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["artifact"] == "guava" && d["version"] == "33.0.0-jre" && d["module"] == "core")
        );
        assert!(p["plugins"].as_array().unwrap().iter().any(|x| x == "org.springframework.boot"));
        assert_eq!(p["spring"], true);
        assert_eq!(command(&dir, "test", &[], "core", true).unwrap(), "gradle --offline :core:test");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn main_selection() {
        let mains = vec![
            json!({ "mainClass": "a.A", "filePath": "/p/A.java", "projectName": "p" }),
            json!({ "mainClass": "b.B", "filePath": "/p/B.java", "projectName": "p" }),
        ];
        let mut cfg: LaunchConfig = serde_json::from_value(json!({})).unwrap();
        assert_eq!(pick_main(&mains, &cfg).unwrap()["mainClass"], "a.A");
        cfg.program = "/p/B.java".into();
        assert_eq!(pick_main(&mains, &cfg).unwrap()["mainClass"], "b.B");
        cfg.program = "/p/C.java".into();
        assert!(pick_main(&mains, &cfg).is_err());
        cfg.program.clear();
        cfg.module = "b.B".into();
        assert_eq!(pick_main(&mains, &cfg).unwrap()["mainClass"], "b.B");
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::sync::{Arc, Mutex, mpsc};

    #[test]
    #[ignore]
    fn live_java_debug() {
        if crate::which::which("jdtls").is_err() || crate::lsp::java_debug_bundles().is_empty() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("cascade-ide-java-{}", std::process::id()));
        let src = dir.join("src/main/java/demo");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(dir.join("pom.xml"), "<project xmlns=\"http://maven.apache.org/POM/4.0.0\"><modelVersion>4.0.0</modelVersion><groupId>demo</groupId><artifactId>demo</artifactId><version>1</version><properties><maven.compiler.release>17</maven.compiler.release></properties></project>").unwrap();
        let file = src.join("App.java");
        std::fs::write(&file, "package demo;\n\npublic class App {\n    public static void main(String[] args) {\n        int total = 0;\n        for (int i = 0; i < 3; i++) {\n            total += i;\n        }\n        System.out.println(\"total=\" + total);\n    }\n}\n").unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let srv = crate::lsp::server_wait(&dir, "java", Duration::from_secs(120)).unwrap();
        srv.sync(&file, "java", &text);
        let cfg = LaunchConfig { program: file.to_string_lossy().into_owned(), ..Default::default() };
        let j = java_debug(&dir, &cfg).unwrap();
        assert_eq!(j.main_class, "demo.App");
        let (tx, rx) = mpsc::channel::<Value>();
        let tx = Mutex::new(tx);
        let s = crate::features::dap::connect(
            j.port,
            Arc::new(move |m: Value| {
                let _ = tx.lock().unwrap().send(m);
            }),
            || {},
        )
        .unwrap();
        let t = Duration::from_secs(30);
        s.request("initialize", json!({ "clientID": "cascade-ide", "adapterID": "java", "pathFormat": "path", "linesStartAt1": true, "columnsStartAt1": true }), t).unwrap();
        let s2 = s.clone();
        let args = j.args.clone();
        let launch = std::thread::spawn(move || s2.request("launch", args, Duration::from_secs(120)));
        let wait = |name: &str| loop {
            let m = rx.recv_timeout(Duration::from_secs(90)).unwrap_or_else(|_| panic!("no {name} event"));
            if m["event"] == name {
                return m;
            }
        };
        wait("initialized");
        let bp = s
            .request("setBreakpoints", json!({ "source": { "path": file }, "breakpoints": [{ "line": 7 }] }), t)
            .unwrap();
        assert_eq!(bp["breakpoints"][0]["verified"], true, "{bp}");
        s.request("configurationDone", json!({}), t).unwrap();
        launch.join().unwrap().unwrap();
        let stopped = wait("stopped");
        let thread = stopped["body"]["threadId"].clone();
        let st = s.request("stackTrace", json!({ "threadId": thread }), t).unwrap();
        assert_eq!(st["stackFrames"][0]["line"], 7, "{st}");
        let scopes = s.request("scopes", json!({ "frameId": st["stackFrames"][0]["id"] }), t).unwrap();
        let vars = s
            .request("variables", json!({ "variablesReference": scopes["scopes"][0]["variablesReference"] }), t)
            .unwrap();
        assert!(vars["variables"].as_array().unwrap().iter().any(|v| v["name"] == "total"), "{vars}");
        let _ = s.request("disconnect", json!({ "terminateDebuggee": true }), t);
        drop(srv);
        crate::lsp::restart_all();
        std::fs::remove_dir_all(&dir).ok();
    }
}

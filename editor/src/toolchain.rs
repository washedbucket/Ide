//! Build systems: detection, the commands for build, run, test and release, and the parallel and cached build
//! settings that make them fast.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Build,
    Run,
    Test,
    Release,
    ExportExecutable,
    ExportLibrary,
    Clean,
    Rebuild,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Build => "Build",
            Action::Run => "Run",
            Action::Test => "Test",
            Action::Release => "Release build",
            Action::ExportExecutable => "Export executable",
            Action::ExportLibrary => "Export library (dll/so/dylib)",
            Action::Clean => "Clean",
            Action::Rebuild => "Rebuild",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BuildSystem {
    pub name: &'static str,
    root: PathBuf,
}

const MARKERS: &[(&str, &str)] = &[
    ("Cargo.toml", "Cargo"),
    ("build.gradle.kts", "Gradle"),
    ("build.gradle", "Gradle"),
    ("pom.xml", "Maven"),
    ("package.json", "npm"),
    ("go.mod", "Go"),
    ("CMakeLists.txt", "CMake"),
    ("meson.build", "Meson"),
    ("build.ninja", "Ninja"),
    ("build.xml", "Ant"),
    ("build.zig", "Zig"),
    ("Package.swift", "SwiftPM"),
    ("pubspec.yaml", "Dart"),
    ("mix.exs", "Mix"),
    ("build.sbt", "sbt"),
    ("pyproject.toml", "Python"),
    ("requirements.txt", "Python"),
    ("Makefile", "Make"),
];

pub fn detect(root: &Path) -> Option<BuildSystem> {
    for (marker, name) in MARKERS {
        if root.join(marker).exists() {
            return Some(BuildSystem { name, root: root.to_path_buf() });
        }
    }

    let dotnet = std::fs::read_dir(root).ok()?.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_string();
        n.ends_with(".csproj") || n.ends_with(".fsproj") || n.ends_with(".sln")
    });
    dotnet.then(|| BuildSystem { name: ".NET", root: root.to_path_buf() })
}

fn jobs() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

impl BuildSystem {
    fn gradle(&self) -> &'static str {
        if self.root.join(if cfg!(windows) { "gradlew.bat" } else { "gradlew" }).exists() {
            if cfg!(windows) { "gradlew.bat" } else { "./gradlew" }
        } else {
            "gradle"
        }
    }

    fn cmake_configure(&self, dir: &str, flags: &str) -> String {
        if self.root.join(dir).join("CMakeCache.txt").exists() {
            return String::new();
        }
        let generator = if crate::which::which("ninja").is_ok() { "-G Ninja " } else { "" };
        format!("cmake -S . -B {dir} {generator}{flags} {} && ", ccache_flag())
    }

    fn js_pm(&self) -> &'static str {
        if self.root.join("pnpm-lock.yaml").exists() {
            "pnpm"
        } else if self.root.join("yarn.lock").exists() {
            "yarn"
        } else if self.root.join("bun.lockb").exists() || self.root.join("bun.lock").exists() {
            "bun"
        } else {
            "npm"
        }
    }

    fn py_run(&self) -> &'static str {
        if self.root.join("uv.lock").exists() {
            "uv run "
        } else if self.root.join("poetry.lock").exists() {
            "poetry run "
        } else if self.root.join("pdm.lock").exists() {
            "pdm run "
        } else {
            ""
        }
    }

    pub fn command(&self, action: Action, target: &str) -> Option<String> {
        if action == Action::Rebuild {
            let clean = self.command(Action::Clean, target)?;
            let build = self.command(Action::Build, target)?;
            return Some(format!("{clean} && {build}"));
        }
        let cmd = self.command_inner(action, target)?;
        let pm = self.js_pm();
        let cmd = if self.name == "npm" && pm != "npm" {
            cmd.replace("npm run ", &format!("{pm} run "))
                .replace("npm start", &format!("{pm} start"))
                .replace("npm test", &format!("{pm} test"))
                .replace("npm pack", &format!("{pm} pack"))
        } else {
            cmd
        };
        let py = self.py_run();
        Some(if self.name == "Python" && !py.is_empty() {
            cmd.replace("python3 ", &format!("{py}python "))
        } else {
            cmd
        })
    }

    fn command_inner(&self, action: Action, target: &str) -> Option<String> {
        use Action::*;
        let j = jobs();

        let target: String =
            target.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')).collect();
        let target_flag = |flag: &str| {
            if target.is_empty() {
                String::new()
            } else if flag.ends_with('=') {
                format!(" {flag}{target}")
            } else {
                format!(" {flag} {target}")
            }
        };
        let cmd = match (self.name, action) {
            ("Cargo", Build) => format!("cargo build{}", target_flag("--target")),
            ("Cargo", Run) => "cargo run".into(),
            ("Cargo", Test) => "cargo test".into(),
            ("Cargo", Release | ExportExecutable) => {
                format!("cargo build --release{}", target_flag("--target"))
            }
            ("Cargo", ExportLibrary) => {
                format!("cargo rustc --lib --release --crate-type cdylib{}", target_flag("--target"))
            }
            ("Cargo", Clean) => "cargo clean".into(),

            ("Gradle", a) => {
                let task = match a {
                    Build => "build",
                    Run => "run",
                    Test => "test",
                    Release => "assemble",
                    ExportExecutable => "installDist",
                    ExportLibrary => "jar",
                    Clean => "clean",
                    Rebuild => "clean build",
                };
                format!("{} {task} --parallel --build-cache --configuration-cache", self.gradle())
            }

            ("Maven", Build) => format!("mvn -T {j} compile"),
            ("Maven", Run) => {
                let pom = std::fs::read_to_string(self.root.join("pom.xml")).unwrap_or_default();
                match crate::features::jvm::main_classes(&self.root).first() {
                    Some(main) if !pom.contains("<mainClass>") => format!(
                        "mvn -T {j} compile exec:java -Dexec.mainClass={}",
                        crate::features::toolsets::quote(main)
                    ),
                    _ => format!("mvn -T {j} compile exec:java"),
                }
            }
            ("Maven", Test) => format!("mvn -T {j} test"),
            ("Maven", Release | ExportExecutable | ExportLibrary) => {
                format!("mvn -T {j} package -DskipTests")
            }
            ("Maven", Clean) => "mvn clean".into(),

            ("npm", Build | Release) => "npm run build".into(),
            ("npm", Run) => "npm start".into(),
            ("npm", Test) => "npm test".into(),
            ("npm", ExportExecutable) => "npx --yes @yao-pkg/pkg . --out-path dist".into(),
            ("npm", ExportLibrary) => "npm pack".into(),
            ("npm", Clean) => "rm -rf dist build".into(),

            ("Go", Build) => "go build ./...".into(),
            ("Go", Run) => "go run .".into(),
            ("Go", Test) => "go test ./...".into(),
            ("Go", Release | ExportExecutable) => "go build -trimpath -ldflags='-s -w' -o dist/ .".into(),
            ("Go", ExportLibrary) => {
                format!("go build -buildmode=c-shared -o dist/lib{}", crate::languages::shared_lib_ext())
            }
            ("Go", Clean) => "go clean".into(),

            ("CMake", Build) => format!(
                "{}cmake --build build -j {j}",
                self.cmake_configure("build", "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON")
            ),
            ("CMake", Run) => format!("cmake --build build -j {j} && ctest --test-dir build -N"),
            ("CMake", Test) => {
                format!("cmake --build build -j {j} && ctest --test-dir build -j {j}")
            }
            ("CMake", Release | ExportExecutable) => format!(
                "{}cmake --build build-release -j {j}",
                self.cmake_configure("build-release", "-DCMAKE_BUILD_TYPE=Release")
            ),
            ("CMake", ExportLibrary) => format!(
                "{}cmake --build build-shared -j {j}",
                self.cmake_configure("build-shared", "-DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON")
            ),
            ("CMake", Clean) => "rm -rf build build-release build-shared".into(),

            ("Make", Clean) => "make clean".into(),
            ("Make", Test) => format!("make -j{j} test"),
            ("Make", _) => format!("make -j{j}"),

            (".NET", Build) => "dotnet build".into(),
            (".NET", Run) => "dotnet run".into(),
            (".NET", Test) => "dotnet test".into(),
            (".NET", Release | ExportLibrary) => "dotnet build -c Release".into(),
            (".NET", ExportExecutable) => {
                format!("dotnet publish -c Release --self-contained -p:PublishSingleFile=true{}", target_flag("-r"))
            }
            (".NET", Clean) => "dotnet clean".into(),

            ("Zig", Run) => "zig build run".into(),
            ("Zig", Test) => "zig build test".into(),
            ("Zig", Release | ExportExecutable | ExportLibrary) => {
                format!("zig build -Doptimize=ReleaseFast{}", target_flag("-Dtarget="))
            }
            ("Zig", _) => "zig build".into(),

            ("SwiftPM", Run) => "swift run".into(),
            ("SwiftPM", Test) => "swift test".into(),
            ("SwiftPM", Release | ExportExecutable | ExportLibrary) => "swift build -c release".into(),
            ("SwiftPM", _) => "swift build".into(),

            ("Dart", Run) => "dart run".into(),
            ("Dart", Test) => "dart test".into(),
            ("Dart", ExportExecutable) => "dart compile exe bin/main.dart -o dist/app".into(),
            ("Dart", _) => "dart analyze".into(),

            ("Mix", Run) => "mix run".into(),
            ("Mix", Test) => "mix test".into(),
            ("Mix", ExportExecutable | Release) => "MIX_ENV=prod mix release".into(),
            ("Mix", _) => "mix compile".into(),

            ("sbt", Run) => "sbt run".into(),
            ("sbt", Test) => "sbt test".into(),
            ("sbt", Release | ExportExecutable | ExportLibrary) => "sbt package".into(),
            ("sbt", _) => "sbt compile".into(),

            ("Python", Build) => "python3 -m compileall -q .".into(),
            ("Python", Run) => "python3 -m main || python3 main.py".into(),
            ("Python", Test) => "python3 -m pytest -q -n auto || python3 -m pytest -q".into(),
            ("Python", Release | ExportLibrary) => "python3 -m build".into(),
            ("Python", ExportExecutable) => "python3 -m PyInstaller --onefile main.py".into(),
            ("Python", Clean) => "rm -rf build dist __pycache__".into(),

            ("Meson", Build | Run) => {
                "meson setup builddir --reconfigure >/dev/null 2>&1 || meson setup builddir; meson compile -C builddir"
                    .into()
            }
            ("Meson", Test) => "meson test -C builddir".into(),
            ("Meson", Release | ExportExecutable | ExportLibrary) => {
                "meson setup builddir-release --buildtype=release; meson compile -C builddir-release".into()
            }
            ("Meson", Clean) => "meson compile -C builddir --clean".into(),

            ("Ninja", Clean) => "ninja -t clean".into(),
            ("Ninja", _) => format!("ninja -j{j}"),

            ("Ant", Test) => "ant test".into(),
            ("Ant", Clean) => "ant clean".into(),
            ("Ant", Run) => "ant run".into(),
            ("Ant", _) => "ant".into(),
            _ => return None,
        };
        Some(cmd)
    }
}

fn ccache_flag() -> &'static str {
    if crate::which::which("ccache").is_ok() {
        "-DCMAKE_C_COMPILER_LAUNCHER=ccache -DCMAKE_CXX_COMPILER_LAUNCHER=ccache"
    } else {
        ""
    }
}

fn has_cargo_config(dir: &Path) -> bool {
    dir.ancestors().any(|d| d.join(".cargo/config.toml").exists() || d.join(".cargo/config").exists())
}

pub fn fast_build_env(cwd: &Path) -> Vec<(String, String)> {
    let j = jobs().to_string();
    let mut env: Vec<(String, String)> = vec![
        ("CARGO_INCREMENTAL".into(), "1".into()),
        ("CMAKE_BUILD_PARALLEL_LEVEL".into(), j.clone()),
        ("MAKEFLAGS".into(), format!("-j{j}")),
        ("GRADLE_OPTS".into(), "-Dorg.gradle.daemon=true -Dorg.gradle.parallel=true -Dorg.gradle.caching=true".into()),
    ];
    if crate::which::which("sccache").is_ok() {
        env.push(("RUSTC_WRAPPER".into(), "sccache".into()));
    }
    let user_rustflags = ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"].iter().any(|k| std::env::var_os(k).is_some());
    if cfg!(target_os = "linux") && !user_rustflags && !has_cargo_config(cwd) {
        if crate::which::which("mold").is_ok() {
            env.push(("RUSTFLAGS".into(), "-C link-arg=-fuse-ld=mold".into()));
        } else if crate::which::which("ld.lld").is_ok() {
            env.push(("RUSTFLAGS".into(), "-C link-arg=-fuse-ld=lld".into()));
        }
    }
    env.retain(|(k, _)| std::env::var_os(k).is_none());
    env
}

pub fn speed_report() -> String {
    let check = |tool: &str| {
        if crate::which::which(tool).is_ok() { "on" } else { "not installed" }
    };
    format!(
        "parallel jobs: {} | sccache: {} | ccache: {} | mold: {} | ninja: {}",
        jobs(),
        check("sccache"),
        check("ccache"),
        check("mold"),
        check("ninja")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_cargo_and_builds_cdylib() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        let bs = detect(&dir).unwrap();
        assert_eq!(bs.name, "Cargo");
        let cmd = bs.command(Action::ExportLibrary, "x86_64-pc-windows-gnu").unwrap();
        assert!(cmd.contains("cdylib") && cmd.contains("--target x86_64-pc-windows-gnu"));
        std::fs::remove_dir_all(&dir).ok();
    }
}

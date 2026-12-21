//! Version control views: blame, log and changed files, read from git.

use serde::Serialize;
use std::path::{Path, PathBuf};

pub fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = ::git::cli::run(root, args.iter().map(|a| a.to_string()).collect(), &[]);
    if !out.success() {
        let err = out.error();
        return Err(if err.is_empty() { format!("git {} failed", args.first().unwrap_or(&"")) } else { err });
    }
    Ok(out.text())
}

pub fn rel(root: &Path, path: &str) -> Result<String, String> {
    let p = Path::new(path);
    let abs = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
    let r = abs.strip_prefix(root).map_err(|_| format!("{path} is outside the project"))?;
    if r.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(format!("{path} is outside the project"));
    }
    Ok(r.to_string_lossy().replace('\\', "/"))
}

pub fn check_rev(rev: &str) -> Result<&str, String> {
    let ok = !rev.is_empty()
        && rev.len() <= 200
        && !rev.starts_with('-')
        && !rev.contains("..")
        && rev.chars().all(|c| c.is_ascii_alphanumeric() || "-_./~^@{}".contains(c));
    if ok { Ok(rev) } else { Err(format!("invalid revision `{rev}`")) }
}

pub fn check_branch(name: &str) -> Result<&str, String> {
    let ok = !name.is_empty()
        && !name.starts_with('-')
        && !name.starts_with('/')
        && !name.ends_with('/')
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && name != "@"
        && name.chars().all(|c| !c.is_control() && !" ~^:?*[\\".contains(c));
    if ok { Ok(name) } else { Err(format!("invalid branch name `{name}`")) }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BlameLine {
    pub hash: String,
    pub author: String,
    pub time: i64,
    pub summary: String,
}

pub fn parse_blame(porcelain: &str) -> Vec<BlameLine> {
    let mut info: std::collections::HashMap<String, BlameLine> = std::collections::HashMap::new();
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for l in porcelain.lines() {
        if let Some(content) = l.strip_prefix('\t') {
            let _ = content;
            if let Some(h) = current.take() {
                out.push(info.get(&h).cloned().unwrap_or(BlameLine {
                    hash: h,
                    author: String::new(),
                    time: 0,
                    summary: String::new(),
                }));
            }
            continue;
        }
        let mut parts = l.splitn(2, ' ');
        let first = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("");
        if first.len() == 40 && first.chars().all(|c| c.is_ascii_hexdigit()) {
            current = Some(first.to_string());
            info.entry(first.to_string()).or_insert_with(|| BlameLine {
                hash: first.to_string(),
                author: String::new(),
                time: 0,
                summary: String::new(),
            });
            continue;
        }
        let Some(h) = &current else { continue };
        let e = info.get_mut(h).unwrap();
        match first {
            "author" => e.author = rest.to_string(),
            "author-time" => e.time = rest.parse().unwrap_or(0),
            "summary" => e.summary = rest.to_string(),
            _ => {}
        }
    }
    for b in &mut out {
        if b.hash.chars().all(|c| c == '0') {
            b.author = "Not committed yet".into();
            b.summary.clear();
        }
    }
    out
}

pub fn blame(root: &Path, path: &str, text: Option<&str>) -> Result<Vec<BlameLine>, String> {
    let r = rel(root, path)?;
    if let Some(t) = text {
        let args = ["blame", "--porcelain", "--contents", "-", "--", &r].iter().map(|a| a.to_string()).collect();
        let out = ::git::cli::run(root, args, t.as_bytes());
        if !out.success() {
            return Err(out.error());
        }
        return Ok(parse_blame(&out.text()));
    }
    Ok(parse_blame(&git(root, &["blame", "--porcelain", "--", &r])?))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub subject: String,
    pub refs: Vec<String>,
    pub path: Option<String>,
}

const LOG_FORMAT: &str = "--format=%x1e%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%D";

pub fn parse_log(out: &str) -> Vec<Commit> {
    out.split('\x1e')
        .filter(|r| !r.trim().is_empty())
        .filter_map(|rec| {
            let mut lines = rec.splitn(2, '\n');
            let head = lines.next()?;
            let tail = lines.next().unwrap_or("");
            let f: Vec<&str> = head.split('\x1f').collect();
            if f.len() < 8 {
                return None;
            }
            let path = tail
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .map(|l| l.rsplit('\t').next().unwrap_or(l).to_string());
            Some(Commit {
                hash: f[0].into(),
                short: f[1].into(),
                parents: f[2].split_whitespace().map(String::from).collect(),
                author: f[3].into(),
                email: f[4].into(),
                time: f[5].parse().unwrap_or(0),
                subject: f[6].into(),
                refs: f[7].split(", ").filter(|s| !s.is_empty()).map(String::from).collect(),
                path,
            })
        })
        .collect()
}

pub fn log(
    root: &Path,
    path: Option<&str>,
    rev: Option<&str>,
    limit: usize,
    skip: usize,
    query: Option<&str>,
) -> Result<Vec<Commit>, String> {
    let limit = format!("-n{}", limit.clamp(1, 2000));
    let skip = format!("--skip={skip}");
    let mut args = vec!["log", LOG_FORMAT, &limit, &skip];
    let grep;
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        grep = format!("--grep={q}");
        args.extend(["-i", "--fixed-strings", &grep]);
    }
    let rev = rev.map(check_rev).transpose()?;
    match rev {
        Some(r) => args.push(r),
        None if path.is_none() => args.push("--all"),
        None => {}
    }
    let r;
    if let Some(p) = path {
        r = rel(root, p)?;
        args.extend(["--follow", "--name-status", "--", &r]);
    }
    let out = git(root, &args)?;
    let mut commits = parse_log(&out);
    if path.is_none() {
        for c in &mut commits {
            c.path = None;
        }
    }
    Ok(commits)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Changed {
    pub status: String,
    pub path: String,
    pub old_path: Option<String>,
}

pub fn parse_name_status(out: &str) -> Vec<Changed> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let st = f.next()?.trim();
            if st.is_empty() {
                return None;
            }
            let a = f.next()?.to_string();
            let b = f.next().map(String::from);
            let status = st.chars().next()?.to_string();
            Some(match b {
                Some(new) => Changed { status, path: new, old_path: Some(a) },
                None => Changed { status, path: a, old_path: None },
            })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct CommitDetails {
    pub commit: Commit,
    pub body: String,
    pub files: Vec<Changed>,
}

pub fn show(root: &Path, rev: &str) -> Result<CommitDetails, String> {
    let rev = check_rev(rev)?;
    let head = git(root, &["log", "-n1", LOG_FORMAT, rev])?;
    let commit = parse_log(&head).into_iter().next().ok_or("commit not found")?;
    let body = git(root, &["log", "-n1", "--format=%b", rev])?.trim().to_string();
    let files = if commit.parents.is_empty() {
        git(root, &["show", "--format=", "--name-status", "--root", rev])?
    } else {
        git(root, &["diff", "--name-status", "-M", &format!("{rev}^1"), rev])?
    };
    Ok(CommitDetails { commit, body, files: parse_name_status(&files) })
}

pub fn file_at(root: &Path, rev: &str, path: &str) -> Result<String, String> {
    let rev = check_rev(rev)?;
    let r = rel(root, path)?;
    git(root, &["show", &format!("{rev}:{r}")])
}

pub fn diff(root: &Path, rev: &str, path: Option<&str>) -> Result<String, String> {
    let rev = check_rev(rev)?;
    let r = path.map(|p| rel(root, p)).transpose()?;
    let mut args = vec!["show", "--format=", "--patch", "-M", rev];
    if let Some(r) = &r {
        args.extend(["--", r.as_str()]);
    }
    git(root, &args)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub hash: String,
    pub subject: String,
    pub time: i64,
}

pub fn parse_branches(out: &str) -> Vec<Branch> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\x1f').collect();
            if f.len() < 7 || f[0].ends_with("/HEAD") {
                return None;
            }
            let (remote, name) = match f[0].strip_prefix("refs/heads/") {
                Some(n) => (false, n),
                None => (true, f[0].strip_prefix("refs/remotes/")?),
            };
            let track = f[3];
            let num = |key: &str| {
                track
                    .split(['[', ']', ','])
                    .map(str::trim)
                    .find_map(|p| p.strip_prefix(key))
                    .and_then(|n| n.trim().parse().ok())
                    .unwrap_or(0)
            };
            Some(Branch {
                name: name.into(),
                remote,
                current: f[1] == "*",
                upstream: (!f[2].is_empty()).then(|| f[2].to_string()),
                ahead: num("ahead "),
                behind: num("behind "),
                hash: f[4].into(),
                subject: f[5].into(),
                time: f[6].parse().unwrap_or(0),
            })
        })
        .collect()
}

pub fn branches(root: &Path) -> Result<Vec<Branch>, String> {
    let out = git(
        root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%1f%(HEAD)%1f%(upstream:short)%1f%(upstream:track)%1f%(objectname:short)%1f%(contents:subject)%1f%(committerdate:unix)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    Ok(parse_branches(&out))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Stash {
    pub index: usize,
    pub name: String,
    pub message: String,
    pub time: i64,
}

pub fn stashes(root: &Path) -> Result<Vec<Stash>, String> {
    let out = git(root, &["stash", "list", "--format=%gd%x1f%gs%x1f%at"])?;
    Ok(out
        .lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let f: Vec<&str> = l.split('\x1f').collect();
            (f.len() >= 3).then(|| Stash {
                index: i,
                name: f[0].into(),
                message: f[1].into(),
                time: f[2].parse().unwrap_or(0),
            })
        })
        .collect())
}

pub fn stash_files(root: &Path, index: usize) -> Result<Vec<Changed>, String> {
    let s = format!("stash@{{{index}}}");
    let mut files = parse_name_status(&git(root, &["stash", "show", "--name-status", &s])?);
    if let Ok(untracked) = git(root, &["show", "--name-only", "--format=", &format!("{s}^3")]) {
        files.extend(untracked.lines().filter(|l| !l.is_empty()).map(|p| Changed {
            status: "?".into(),
            path: p.into(),
            old_path: None,
        }));
    }
    Ok(files)
}

#[derive(Debug, Clone, Serialize)]
pub struct Conflict {
    pub path: String,
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
}

pub fn conflicts(root: &Path) -> Result<Vec<String>, String> {
    let out = git(root, &["diff", "--name-only", "--diff-filter=U", "-z"])?;
    Ok(out.split('\0').filter(|s| !s.is_empty()).map(|s| root.join(s).to_string_lossy().into_owned()).collect())
}

pub fn conflict_versions(root: &Path, path: &str) -> Result<Conflict, String> {
    let r = rel(root, path)?;
    let stage = |n: u8| git(root, &["show", &format!(":{n}:{r}")]).ok();
    Ok(Conflict { path: path.into(), base: stage(1), ours: stage(2), theirs: stage(3) })
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RepoState {
    pub operation: Option<String>,
    pub head: String,
    pub detached: bool,
}

pub fn repo_state(root: &Path) -> Result<RepoState, String> {
    let dir = PathBuf::from(git(root, &["rev-parse", "--git-dir"])?.trim());
    let dir = if dir.is_absolute() { dir } else { root.join(dir) };
    let operation = [
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("BISECT_LOG", "bisect"),
    ]
    .iter()
    .find(|(f, _)| dir.join(f).exists())
    .map(|(_, n)| n.to_string());
    let head = git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default().trim().to_string();
    Ok(RepoState { detached: head == "HEAD", head, operation })
}

pub fn command(root: &Path, op: &str, args: &serde_json::Value) -> Result<String, String> {
    let q = super::toolsets::quote;
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
    let b = |k: &str| args.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    let rev = |k: &str| s(k).ok_or(format!("missing {k}")).and_then(|r| check_rev(r).map(str::to_string));
    let branch = |k: &str| s(k).ok_or(format!("missing {k}")).and_then(|r| check_branch(r).map(str::to_string));
    let path = |k: &str| s(k).ok_or(format!("missing {k}")).and_then(|p| rel(root, p));
    let stash = || {
        args.get("index")
            .and_then(|v| v.as_u64())
            .map(|i| format!("stash@{{{i}}}"))
            .ok_or("missing stash index".to_string())
    };
    Ok(match op {
        "stash" => {
            let mut c = String::from("git stash push");
            if b("untracked") {
                c.push_str(" --include-untracked");
            }
            if b("keepIndex") {
                c.push_str(" --keep-index");
            }
            if let Some(m) = s("message") {
                c.push_str(&format!(" -m {}", q(m)));
            }
            if let Some(files) = args.get("paths").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                c.push_str(" --");
                for f in files.iter().filter_map(|v| v.as_str()) {
                    c.push_str(&format!(" {}", q(&rel(root, f)?)));
                }
            }
            c
        }
        "stashPop" => format!("git stash pop --index {}", stash()?),
        "stashApply" => format!("git stash apply --index {}", stash()?),
        "stashDrop" => format!("git stash drop {}", stash()?),
        "stashBranch" => format!("git stash branch {} {}", q(&branch("branch")?), stash()?),
        "cherryPick" => format!("git cherry-pick {}{}", if b("noCommit") { "--no-commit " } else { "" }, rev("rev")?),
        "revert" => format!("git revert --no-edit {}", rev("rev")?),
        "reset" => {
            let mode = match s("mode").unwrap_or("mixed") {
                m @ ("soft" | "mixed" | "hard" | "keep") => m,
                m => return Err(format!("unknown reset mode {m}")),
            };
            format!("git reset --{mode} {}", rev("rev")?)
        }
        "checkout" => {
            let target = s("branch").ok_or("missing branch")?;
            match target.split_once('/') {
                Some((remote, local)) if b("remote") => format!(
                    "git switch --track -c {} {}/{}",
                    q(check_branch(local)?),
                    q(check_branch(remote)?),
                    q(check_branch(local)?)
                ),
                _ => format!("git switch {}", q(check_branch(target)?)),
            }
        }
        "checkoutRev" => format!("git switch --detach {}", rev("rev")?),
        "createBranch" => {
            let from = s("from").map(check_rev).transpose()?;
            format!("git switch -c {}{}", q(&branch("branch")?), from.map(|f| format!(" {f}")).unwrap_or_default())
        }
        "renameBranch" => format!("git branch -m {} {}", q(&branch("branch")?), q(&branch("to")?)),
        "deleteBranch" => format!("git branch {} {}", if b("force") { "-D" } else { "-d" }, q(&branch("branch")?)),
        "deleteRemoteBranch" => {
            let full = branch("branch")?;
            let (remote, name) = full.split_once('/').ok_or("expected remote/branch")?;
            format!("git push {} --delete {}", q(remote), q(name))
        }
        "merge" => format!("git merge {}{}", if b("noFf") { "--no-ff " } else { "" }, q(&branch("branch")?)),
        "rebase" => format!("git rebase {}", q(&branch("branch")?)),
        "tag" => format!(
            "git tag {}{}{}",
            s("message").map(|m| format!("-a -m {} ", q(m))).unwrap_or_default(),
            q(&branch("name")?),
            s("rev").map(check_rev).transpose()?.map(|r| format!(" {r}")).unwrap_or_default()
        ),
        "amend" => match s("message") {
            Some(m) => format!("git commit --amend -m {}", q(m)),
            None => "git commit --amend --no-edit".into(),
        },
        "abort" | "continue" | "skip" => {
            let st = repo_state(root)?;
            let what = st.operation.ok_or("no merge, rebase, cherry-pick or revert is in progress")?;
            if op == "skip" && what == "merge" {
                return Err("a merge cannot be skipped".into());
            }
            if op == "continue" && what == "merge" {
                "git -c core.editor=true merge --continue".into()
            } else {
                format!("git -c core.editor=true {what} --{op}")
            }
        }
        "rollbackFile" => format!("git checkout {} -- {}", rev("rev")?, q(&path("path")?)),
        "acceptOurs" => {
            let p = path("path")?;
            format!("git checkout --ours -- {0} && git add -- {0}", q(&p))
        }
        "acceptTheirs" => {
            let p = path("path")?;
            format!("git checkout --theirs -- {0} && git add -- {0}", q(&p))
        }
        "markResolved" => format!("git add -- {}", q(&path("path")?)),
        "pushForce" => "git push --force-with-lease".into(),
        "pushUpstream" => format!("git push -u origin {}", q(&branch("branch")?)),
        _ => return Err(format!("unknown git operation {op}")),
    })
}

pub fn destructive(op: &str, args: &serde_json::Value) -> bool {
    match op {
        "reset" => matches!(args.get("mode").and_then(|v| v.as_str()), Some("hard")),
        "stashDrop" | "deleteBranch" | "deleteRemoteBranch" | "rollbackFile" | "pushForce" | "abort" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cascade-ide-vcs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |a: &[&str]| {
            assert!(::git::cli::run(&dir, a.iter().map(|x| x.to_string()).collect(), &[]).success(), "{a:?}")
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "t@t"]);
        run(&["config", "user.name", "Tess"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("a.txt"), "one\n2\nthree\n").unwrap();
        run(&["commit", "-q", "-am", "second"]);
        run(&["mv", "a.txt", "b.txt"]);
        run(&["commit", "-q", "-m", "rename"]);
        run(&["branch", "feature"]);
        dir
    }

    #[test]
    fn reads_history_blame_and_branches() {
        let root = repo();
        let b = root.join("b.txt").to_string_lossy().into_owned();
        let hist = log(&root, Some(&b), None, 50, 0, None).unwrap();
        assert_eq!(hist.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), vec!["rename", "second", "first"]);
        assert_eq!(hist[2].path.as_deref(), Some("a.txt"));
        assert_eq!(hist[0].path.as_deref(), Some("b.txt"));
        let all = log(&root, None, None, 50, 0, Some("SEC")).unwrap();
        assert_eq!(all.len(), 1);
        let bl = blame(&root, &b, None).unwrap();
        assert_eq!(bl.iter().map(|l| l.summary.as_str()).collect::<Vec<_>>(), vec!["first", "second", "second"]);
        assert_eq!(bl[0].author, "Tess");
        let live = blame(&root, &b, Some("one\n2\nthree\nnew\n")).unwrap();
        assert_eq!(live.len(), 4);
        assert_eq!(live[3].author, "Not committed yet");
        let d = show(&root, &hist[0].hash).unwrap();
        assert_eq!(d.files, vec![Changed { status: "R".into(), path: "b.txt".into(), old_path: Some("a.txt".into()) }]);
        assert_eq!(file_at(&root, &hist[2].hash, &root.join("a.txt").to_string_lossy()).unwrap(), "one\ntwo\n");
        let br = branches(&root).unwrap();
        assert!(br.iter().any(|b| b.name == "main" && b.current));
        assert!(br.iter().any(|b| b.name == "feature" && !b.current));
        std::fs::write(root.join("b.txt"), "changed\n").unwrap();
        ::git::cli::run(&root, ["stash", "push", "-m", "wip"].map(String::from).to_vec(), &[]);
        let st = stashes(&root).unwrap();
        assert_eq!((st.len(), st[0].name.as_str()), (1, "stash@{0}"));
        assert!(st[0].message.ends_with("wip"));
        assert_eq!(stash_files(&root, 0).unwrap()[0].path, "b.txt");
        assert!(repo_state(&root).unwrap().operation.is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn builds_safe_commands() {
        let root = Path::new("/p");
        assert_eq!(
            command(root, "stash", &json!({"message": "wip it", "untracked": true})).unwrap().replace('"', "'"),
            "git stash push --include-untracked -m 'wip it'"
        );
        assert_eq!(command(root, "stashPop", &json!({"index": 2})).unwrap(), "git stash pop --index stash@{2}");
        assert_eq!(command(root, "cherryPick", &json!({"rev": "abc123"})).unwrap(), "git cherry-pick abc123");
        assert!(command(root, "cherryPick", &json!({"rev": "abc; rm -rf /"})).is_err());
        assert!(command(root, "cherryPick", &json!({"rev": "--exec=x"})).is_err());
        assert_eq!(
            command(root, "checkout", &json!({"branch": "origin/feat", "remote": true})).unwrap(),
            "git switch --track -c feat origin/feat"
        );
        assert!(command(root, "createBranch", &json!({"branch": "bad name"})).is_err());
        assert_eq!(
            command(root, "rollbackFile", &json!({"rev": "HEAD~1", "path": "/p/src/a.rs"})).unwrap(),
            "git checkout HEAD~1 -- src/a.rs"
        );
        assert!(command(root, "rollbackFile", &json!({"rev": "HEAD", "path": "/etc/passwd"})).is_err());
        assert!(command(root, "rollbackFile", &json!({"rev": "HEAD", "path": "/p/../etc/passwd"})).is_err());
        assert!(command(root, "reset", &json!({"rev": "HEAD", "mode": "x"})).is_err());
        assert!(destructive("reset", &json!({"mode": "hard"})));
        assert!(!destructive("reset", &json!({"mode": "soft"})));
    }

    #[test]
    fn parses_branch_tracking() {
        let out = "refs/heads/main\x1f*\x1forigin/main\x1f[ahead 2, behind 1]\x1fabc\x1fmsg\x1f10\nrefs/remotes/origin/HEAD\x1f \x1f\x1f\x1fabc\x1fmsg\x1f10\nrefs/remotes/origin/main\x1f \x1f\x1f\x1fdef\x1fm2\x1f9\n";
        let b = parse_branches(out);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].ahead, b[0].behind, b[0].current), (2, 1, true));
        assert!(b[1].remote);
    }
}

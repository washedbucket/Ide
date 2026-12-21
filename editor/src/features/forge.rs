//! Code hosting integrations (GitHub, GitLab and others): the remote of a repository, its pull requests and issues,
//! through each host's API with the user's token.

use extras::encoding::base64 as b64;
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    GitHub,
    GitLab,
    Gitea,
    Bitbucket,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Remote {
    pub kind: Kind,
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub api: String,
    pub web: String,
}

fn kind_for(host: &str, hint: Option<&str>) -> Kind {
    match hint {
        Some("github") => return Kind::GitHub,
        Some("gitlab") => return Kind::GitLab,
        Some("gitea" | "forgejo" | "codeberg") => return Kind::Gitea,
        Some("bitbucket") => return Kind::Bitbucket,
        _ => {}
    }
    let h = host.to_ascii_lowercase();
    if h == "github.com" || h.contains("github") {
        Kind::GitHub
    } else if h == "bitbucket.org" {
        Kind::Bitbucket
    } else if h == "codeberg.org" || h.contains("gitea") || h.contains("forgejo") {
        Kind::Gitea
    } else {
        Kind::GitLab
    }
}

pub fn parse_remote(url: &str, hint: impl Fn(&str) -> Option<String>) -> Option<Remote> {
    let url = url.trim();
    let (host, path) = if let Some(rest) = url.strip_prefix("git@").or_else(|| url.strip_prefix("ssh://git@")) {
        let (h, p) = rest.split_once([':', '/'])?;
        let h = h.split(':').next().unwrap_or(h);
        (h.to_string(), p.to_string())
    } else {
        let rest = url.split_once("://")?.1;
        let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
        let (h, p) = rest.split_once('/')?;
        (h.split(':').next().unwrap_or(h).to_string(), p.to_string())
    };
    let path = path.trim_end_matches('/').trim_end_matches(".git").trim_start_matches('/');
    let path = path
        .strip_prefix(|c: char| c.is_ascii_digit())
        .map_or(path, |p| p.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches('/'));
    let (owner, repo) = path.rsplit_once('/')?;
    if owner.is_empty() || repo.is_empty() || host.is_empty() {
        return None;
    }
    let kind = kind_for(&host, hint(&host).as_deref());
    let web = format!("https://{host}/{owner}/{repo}");
    let api = match kind {
        Kind::GitHub if host == "github.com" => "https://api.github.com".to_string(),
        Kind::GitHub => format!("https://{host}/api/v3"),
        Kind::GitLab => format!("https://{host}/api/v4"),
        Kind::Gitea => format!("https://{host}/api/v1"),
        Kind::Bitbucket => "https://api.bitbucket.org/2.0".to_string(),
    };
    Some(Remote { kind, host, owner: owner.to_string(), repo: repo.to_string(), api, web })
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let o = ::git::cli::run(root, args.iter().map(|a| a.to_string()).collect(), &[]);
    if o.success() { Ok(o.text().trim().to_string()) } else { Err(o.error()) }
}

fn hint_for(host: &str) -> Option<String> {
    super::credentials::list().into_iter().find(|e| e.name == format!("forge:{host}")).map(|e| e.kind)
}

pub fn remote(root: &Path) -> Result<Remote, String> {
    let remotes = git(root, &["remote"])?;
    let name = ["origin", "upstream"]
        .into_iter()
        .find(|n| remotes.lines().any(|l| l == *n))
        .map(str::to_string)
        .or_else(|| remotes.lines().next().map(str::to_string))
        .ok_or("this repository has no remote")?;
    let url = git(root, &["remote", "get-url", &name])?;
    parse_remote(&url, hint_for).ok_or_else(|| format!("unrecognised remote URL {url}"))
}

pub fn current_branch(root: &Path) -> Result<String, String> {
    git(root, &["rev-parse", "--abbrev-ref", "HEAD"])
}

fn token(r: &Remote) -> Option<String> {
    if let Some(t) = super::credentials::get(&format!("forge:{}", r.host)) {
        return Some(t);
    }
    let vars: &[&str] = match r.kind {
        Kind::GitHub => &["GITHUB_TOKEN", "GH_TOKEN"],
        Kind::GitLab => &["GITLAB_TOKEN", "GL_TOKEN"],
        Kind::Gitea => &["GITEA_TOKEN", "FORGEJO_TOKEN"],
        Kind::Bitbucket => &["BITBUCKET_TOKEN"],
    };
    vars.iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub struct Client {
    pub r: Remote,
    token: Option<String>,
    agent: crate::net::Agent,
}

impl Client {
    pub fn new(r: Remote) -> Self {
        let token = token(&r);
        Client { r, token, agent: crate::net::Agent::new(Duration::from_secs(30), 5, "Cascade IDE") }
    }

    fn base(&self) -> String {
        match self.r.kind {
            Kind::GitHub | Kind::Gitea => format!("{}/repos/{}/{}", self.r.api, self.r.owner, self.r.repo),
            Kind::GitLab => format!("{}/projects/{}", self.r.api, enc(&format!("{}/{}", self.r.owner, self.r.repo))),
            Kind::Bitbucket => format!("{}/repositories/{}/{}", self.r.api, self.r.owner, self.r.repo),
        }
    }

    pub fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        let url = if path.starts_with("http") {
            path.to_string()
        } else if path.starts_with('/') && !path.starts_with("/repos") && !path.starts_with("/projects") {
            format!("{}{path}", self.r.api)
        } else {
            format!("{}{path}", self.base())
        };
        if !url.starts_with(&self.r.api) {
            return Err("refusing to send the token to another host".into());
        }
        let mut b = crate::net::http::Request::builder().method(method).uri(url.as_str()).header(
            "Accept",
            if self.r.kind == Kind::GitHub { "application/vnd.github+json" } else { "application/json" },
        );
        if self.r.kind == Kind::GitHub {
            b = b.header("X-GitHub-Api-Version", "2022-11-28");
        }
        if let Some(t) = &self.token {
            b = match self.r.kind {
                Kind::GitHub => b.header("Authorization", format!("Bearer {t}")),
                Kind::GitLab => b.header("PRIVATE-TOKEN", t.as_str()),
                Kind::Gitea => b.header("Authorization", format!("token {t}")),
                Kind::Bitbucket if t.contains(':') => b.header("Authorization", format!("Basic {}", b64(t.as_bytes()))),
                Kind::Bitbucket => b.header("Authorization", format!("Bearer {t}")),
            };
        }
        let result = match body {
            Some(v) => self
                .agent
                .run(b.header("Content-Type", "application/json").body(v.to_string()).map_err(|e| e.to_string())?),
            None => self.agent.run(b.body(()).map_err(|e| e.to_string())?),
        };
        let mut resp = result.map_err(|e| format!("{}: {e}", self.r.host))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().with_config().limit(20 * 1024 * 1024).read_to_string().unwrap_or_default();
        let v: Value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        if status >= 400 {
            let msg = v["message"]
                .as_str()
                .or(v["error"]["message"].as_str())
                .or(v["error"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| v.to_string());
            let hint = if (status == 401 || status == 403 || status == 404) && self.token.is_none() {
                " — add a token with Git: Sign In to Hosting Service"
            } else {
                ""
            };
            return Err(format!("{} {status}: {msg}{hint}", self.r.host));
        }
        Ok(v)
    }
}

#[derive(Serialize, Debug, Default)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub author: String,
    pub source: String,
    pub target: String,
    pub url: String,
    pub draft: bool,
    pub body: String,
    pub updated: String,
}

#[derive(Serialize, Debug, Default)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub author: String,
    pub labels: Vec<String>,
    pub url: String,
    pub body: String,
    pub comments: u64,
    pub updated: String,
}

#[derive(Serialize, Debug)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub created: String,
}

#[derive(Serialize, Debug)]
pub struct Check {
    pub name: String,
    pub status: String,
    pub url: String,
}

#[derive(Serialize, Debug)]
pub struct FileStat {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Serialize, Debug)]
pub struct Run {
    pub id: u64,
    pub name: String,
    pub branch: String,
    pub status: String,
    pub url: String,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn norm_state(st: &str) -> String {
    match st.to_ascii_lowercase().as_str() {
        "opened" | "open" => "open".into(),
        "merged" => "merged".into(),
        "declined" | "superseded" => "closed".into(),
        other => other.into(),
    }
}

fn pull_from(k: Kind, v: &Value) -> Pull {
    match k {
        Kind::GitHub | Kind::Gitea => Pull {
            number: v["number"].as_u64().unwrap_or(0),
            title: s(&v["title"]),
            state: if v["merged"].as_bool() == Some(true) || !v["merged_at"].is_null() && v["merged_at"].is_string() {
                "merged".into()
            } else {
                norm_state(&s(&v["state"]))
            },
            author: s(&v["user"]["login"]),
            source: s(&v["head"]["ref"]),
            target: s(&v["base"]["ref"]),
            url: s(&v["html_url"]),
            draft: v["draft"].as_bool().unwrap_or(false),
            body: s(&v["body"]),
            updated: s(&v["updated_at"]),
        },
        Kind::GitLab => Pull {
            number: v["iid"].as_u64().unwrap_or(0),
            title: s(&v["title"]),
            state: norm_state(&s(&v["state"])),
            author: s(&v["author"]["username"]),
            source: s(&v["source_branch"]),
            target: s(&v["target_branch"]),
            url: s(&v["web_url"]),
            draft: v["draft"].as_bool().or(v["work_in_progress"].as_bool()).unwrap_or(false),
            body: s(&v["description"]),
            updated: s(&v["updated_at"]),
        },
        Kind::Bitbucket => Pull {
            number: v["id"].as_u64().unwrap_or(0),
            title: s(&v["title"]),
            state: norm_state(&s(&v["state"])),
            author: s(&v["author"]["display_name"]),
            source: s(&v["source"]["branch"]["name"]),
            target: s(&v["destination"]["branch"]["name"]),
            url: s(&v["links"]["html"]["href"]),
            draft: v["draft"].as_bool().unwrap_or(false),
            body: s(&v["description"]),
            updated: s(&v["updated_on"]),
        },
    }
}

fn issue_from(k: Kind, v: &Value) -> Issue {
    match k {
        Kind::GitHub | Kind::Gitea => Issue {
            number: v["number"].as_u64().unwrap_or(0),
            title: s(&v["title"]),
            state: norm_state(&s(&v["state"])),
            author: s(&v["user"]["login"]),
            labels: v["labels"].as_array().into_iter().flatten().map(|l| s(&l["name"])).collect(),
            url: s(&v["html_url"]),
            body: s(&v["body"]),
            comments: v["comments"].as_u64().unwrap_or(0),
            updated: s(&v["updated_at"]),
        },
        Kind::GitLab => Issue {
            number: v["iid"].as_u64().unwrap_or(0),
            title: s(&v["title"]),
            state: norm_state(&s(&v["state"])),
            author: s(&v["author"]["username"]),
            labels: v["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l.as_str().map(str::to_string))
                .collect(),
            url: s(&v["web_url"]),
            body: s(&v["description"]),
            comments: v["user_notes_count"].as_u64().unwrap_or(0),
            updated: s(&v["updated_at"]),
        },
        Kind::Bitbucket => Issue {
            number: v["id"].as_u64().unwrap_or(0),
            title: s(&v["title"]),
            state: norm_state(&s(&v["state"])),
            author: s(&v["reporter"]["display_name"]),
            labels: vec![s(&v["kind"])],
            url: s(&v["links"]["html"]["href"]),
            body: s(&v["content"]["raw"]),
            comments: 0,
            updated: s(&v["updated_on"]),
        },
    }
}

fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().or_else(|| v["values"].as_array().cloned()).unwrap_or_default()
}

impl Client {
    pub fn pulls(&self, state: &str) -> Result<Vec<Pull>, String> {
        let k = self.r.kind;
        let st = match (k, state) {
            (Kind::GitLab, "open") => "opened",
            (Kind::Bitbucket, "open") => "OPEN",
            (Kind::Bitbucket, "merged") => "MERGED",
            (Kind::Bitbucket, _) => "DECLINED",
            (Kind::GitLab, "all") => "all",
            (_, "closed") => "closed",
            (_, "all") => "all",
            (_, "merged") => "merged",
            _ => "open",
        };
        let path = match k {
            Kind::GitHub | Kind::Gitea => {
                format!("/pulls?state={}&per_page=50&limit=50", if st == "merged" { "closed" } else { st })
            }
            Kind::GitLab => format!("/merge_requests?state={st}&per_page=50"),
            Kind::Bitbucket => format!("/pullrequests?state={st}&pagelen=50"),
        };
        let mut out: Vec<Pull> = arr(&self.call("GET", &path, None)?).iter().map(|v| pull_from(k, v)).collect();
        if state == "merged" {
            out.retain(|p| p.state == "merged");
        }
        Ok(out)
    }

    pub fn pull(&self, n: u64) -> Result<(Pull, Vec<Comment>, Vec<FileStat>), String> {
        let k = self.r.kind;
        let (p, c, f) = match k {
            Kind::GitHub | Kind::Gitea => {
                (format!("/pulls/{n}"), format!("/issues/{n}/comments"), format!("/pulls/{n}/files"))
            }
            Kind::GitLab => (
                format!("/merge_requests/{n}"),
                format!("/merge_requests/{n}/notes?sort=asc&per_page=100"),
                format!("/merge_requests/{n}/diffs?per_page=100"),
            ),
            Kind::Bitbucket => (
                format!("/pullrequests/{n}"),
                format!("/pullrequests/{n}/comments?pagelen=100"),
                format!("/pullrequests/{n}/diffstat"),
            ),
        };
        let pull = pull_from(k, &self.call("GET", &p, None)?);
        let comments = self.comments_from(&self.call("GET", &c, None).unwrap_or(Value::Null));
        let files = arr(&self.call("GET", &f, None).unwrap_or(Value::Null))
            .iter()
            .map(|v| match k {
                Kind::GitHub | Kind::Gitea => FileStat {
                    path: s(&v["filename"]),
                    additions: v["additions"].as_u64().unwrap_or(0),
                    deletions: v["deletions"].as_u64().unwrap_or(0),
                },
                Kind::GitLab => {
                    let d = s(&v["diff"]);
                    FileStat {
                        path: s(&v["new_path"]),
                        additions: d.lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).count() as u64,
                        deletions: d.lines().filter(|l| l.starts_with('-') && !l.starts_with("---")).count() as u64,
                    }
                }
                Kind::Bitbucket => FileStat {
                    path: s(&v["new"]["path"])
                        .chars()
                        .chain(if v["new"].is_null() { s(&v["old"]["path"]) } else { String::new() }.chars())
                        .collect(),
                    additions: v["lines_added"].as_u64().unwrap_or(0),
                    deletions: v["lines_removed"].as_u64().unwrap_or(0),
                },
            })
            .collect();
        Ok((pull, comments, files))
    }

    fn comments_from(&self, v: &Value) -> Vec<Comment> {
        arr(v)
            .iter()
            .filter(|c| c["system"].as_bool() != Some(true))
            .map(|c| match self.r.kind {
                Kind::GitHub | Kind::Gitea => {
                    Comment { author: s(&c["user"]["login"]), body: s(&c["body"]), created: s(&c["created_at"]) }
                }
                Kind::GitLab => {
                    Comment { author: s(&c["author"]["username"]), body: s(&c["body"]), created: s(&c["created_at"]) }
                }
                Kind::Bitbucket => Comment {
                    author: s(&c["user"]["display_name"]),
                    body: s(&c["content"]["raw"]),
                    created: s(&c["created_on"]),
                },
            })
            .collect()
    }

    pub fn create_pull(
        &self,
        title: &str,
        body: &str,
        source: &str,
        target: &str,
        draft: bool,
    ) -> Result<Pull, String> {
        let k = self.r.kind;
        let v = match k {
            Kind::GitHub => self.call("POST", "/pulls", Some(json!({ "title": title, "body": body, "head": source, "base": target, "draft": draft })))?,
            Kind::Gitea => self.call("POST", "/pulls", Some(json!({ "title": if draft { format!("WIP: {title}") } else { title.to_string() }, "body": body, "head": source, "base": target })))?,
            Kind::GitLab => self.call("POST", "/merge_requests", Some(json!({ "title": if draft { format!("Draft: {title}") } else { title.to_string() }, "description": body, "source_branch": source, "target_branch": target, "remove_source_branch": false })))?,
            Kind::Bitbucket => self.call("POST", "/pullrequests", Some(json!({ "title": title, "description": body, "source": { "branch": { "name": source } }, "destination": { "branch": { "name": target } }, "draft": draft })))?,
        };
        Ok(pull_from(k, &v))
    }

    pub fn merge_pull(&self, n: u64, method: &str) -> Result<(), String> {
        let m = if matches!(method, "merge" | "squash" | "rebase") { method } else { "merge" };
        match self.r.kind {
            Kind::GitHub => self.call("PUT", &format!("/pulls/{n}/merge"), Some(json!({ "merge_method": m })))?,
            Kind::Gitea => self.call("POST", &format!("/pulls/{n}/merge"), Some(json!({ "Do": m })))?,
            Kind::GitLab => self.call("PUT", &format!("/merge_requests/{n}/merge"), Some(json!({ "squash": m == "squash" })))?,
            Kind::Bitbucket => self.call("POST", &format!("/pullrequests/{n}/merge"), Some(json!({ "merge_strategy": match m { "squash" => "squash", "rebase" => "fast_forward", _ => "merge_commit" } })))?,
        };
        Ok(())
    }

    pub fn approve(&self, n: u64) -> Result<(), String> {
        match self.r.kind {
            Kind::GitHub => self.call("POST", &format!("/pulls/{n}/reviews"), Some(json!({ "event": "APPROVE" })))?,
            Kind::Gitea => self.call("POST", &format!("/pulls/{n}/reviews"), Some(json!({ "event": "APPROVED" })))?,
            Kind::GitLab => self.call("POST", &format!("/merge_requests/{n}/approve"), Some(json!({})))?,
            Kind::Bitbucket => self.call("POST", &format!("/pullrequests/{n}/approve"), None)?,
        };
        Ok(())
    }

    pub fn comment(&self, n: u64, pull: bool, body: &str) -> Result<(), String> {
        match self.r.kind {
            Kind::GitHub | Kind::Gitea => {
                self.call("POST", &format!("/issues/{n}/comments"), Some(json!({ "body": body })))?
            }
            Kind::GitLab => self.call(
                "POST",
                &format!("/{}/{n}/notes", if pull { "merge_requests" } else { "issues" }),
                Some(json!({ "body": body })),
            )?,
            Kind::Bitbucket => self.call(
                "POST",
                &format!("/{}/{n}/comments", if pull { "pullrequests" } else { "issues" }),
                Some(json!({ "content": { "raw": body } })),
            )?,
        };
        Ok(())
    }

    pub fn issues(&self, state: &str) -> Result<Vec<Issue>, String> {
        let k = self.r.kind;
        let path = match k {
            Kind::GitHub => {
                format!("/issues?state={}&per_page=50", if matches!(state, "closed" | "all") { state } else { "open" })
            }
            Kind::Gitea => format!(
                "/issues?type=issues&state={}&limit=50",
                if matches!(state, "closed" | "all") { state } else { "open" }
            ),
            Kind::GitLab => format!(
                "/issues?state={}&per_page=50",
                match state {
                    "closed" => "closed",
                    "all" => "all",
                    _ => "opened",
                }
            ),
            Kind::Bitbucket => "/issues?pagelen=50".to_string(),
        };
        let v = self.call("GET", &path, None)?;
        Ok(arr(&v).iter().filter(|i| i["pull_request"].is_null()).map(|i| issue_from(k, i)).collect())
    }

    pub fn issue(&self, n: u64) -> Result<(Issue, Vec<Comment>), String> {
        let k = self.r.kind;
        let (p, c) = match k {
            Kind::GitHub | Kind::Gitea => (format!("/issues/{n}"), format!("/issues/{n}/comments")),
            Kind::GitLab => (format!("/issues/{n}"), format!("/issues/{n}/notes?sort=asc&per_page=100")),
            Kind::Bitbucket => (format!("/issues/{n}"), format!("/issues/{n}/comments")),
        };
        let issue = issue_from(k, &self.call("GET", &p, None)?);
        let comments = self.comments_from(&self.call("GET", &c, None).unwrap_or(Value::Null));
        Ok((issue, comments))
    }

    pub fn create_issue(&self, title: &str, body: &str, labels: &[String]) -> Result<Issue, String> {
        let k = self.r.kind;
        let v = match k {
            Kind::GitHub => {
                self.call("POST", "/issues", Some(json!({ "title": title, "body": body, "labels": labels })))?
            }
            Kind::Gitea => self.call("POST", "/issues", Some(json!({ "title": title, "body": body })))?,
            Kind::GitLab => self.call(
                "POST",
                "/issues",
                Some(json!({ "title": title, "description": body, "labels": labels.join(",") })),
            )?,
            Kind::Bitbucket => {
                self.call("POST", "/issues", Some(json!({ "title": title, "content": { "raw": body } })))?
            }
        };
        Ok(issue_from(k, &v))
    }

    pub fn set_issue_state(&self, n: u64, open: bool) -> Result<(), String> {
        match self.r.kind {
            Kind::GitHub | Kind::Gitea => self.call(
                "PATCH",
                &format!("/issues/{n}"),
                Some(json!({ "state": if open { "open" } else { "closed" } })),
            )?,
            Kind::GitLab => self.call(
                "PUT",
                &format!("/issues/{n}"),
                Some(json!({ "state_event": if open { "reopen" } else { "close" } })),
            )?,
            Kind::Bitbucket => self.call(
                "PUT",
                &format!("/issues/{n}"),
                Some(json!({ "state": if open { "open" } else { "resolved" } })),
            )?,
        };
        Ok(())
    }

    pub fn checks(&self, sha: &str) -> Result<Vec<Check>, String> {
        let mut out = Vec::new();
        match self.r.kind {
            Kind::GitHub => {
                if let Ok(v) = self.call("GET", &format!("/commits/{sha}/check-runs?per_page=100"), None) {
                    for c in v["check_runs"].as_array().into_iter().flatten() {
                        let st = if s(&c["status"]) == "completed" { s(&c["conclusion"]) } else { s(&c["status"]) };
                        out.push(Check { name: s(&c["name"]), status: st, url: s(&c["html_url"]) });
                    }
                }
                let v = self.call("GET", &format!("/commits/{sha}/status"), None)?;
                for c in v["statuses"].as_array().into_iter().flatten() {
                    out.push(Check { name: s(&c["context"]), status: s(&c["state"]), url: s(&c["target_url"]) });
                }
            }
            Kind::Gitea => {
                let v = self.call("GET", &format!("/commits/{sha}/status"), None)?;
                for c in v["statuses"].as_array().into_iter().flatten() {
                    out.push(Check { name: s(&c["context"]), status: s(&c["status"]), url: s(&c["target_url"]) });
                }
            }
            Kind::GitLab => {
                for c in arr(&self.call("GET", &format!("/repository/commits/{sha}/statuses"), None)?) {
                    out.push(Check { name: s(&c["name"]), status: s(&c["status"]), url: s(&c["target_url"]) });
                }
            }
            Kind::Bitbucket => {
                for c in arr(&self.call("GET", &format!("/commit/{sha}/statuses"), None)?) {
                    out.push(Check { name: s(&c["name"]), status: s(&c["state"]).to_lowercase(), url: s(&c["url"]) });
                }
            }
        }
        Ok(out)
    }

    pub fn runs(&self, branch: &str) -> Result<Vec<Run>, String> {
        let b = enc(branch);
        Ok(match self.r.kind {
            Kind::GitHub => self.call("GET", &format!("/actions/runs?branch={b}&per_page=20"), None)?["workflow_runs"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| Run {
                    id: r["id"].as_u64().unwrap_or(0),
                    name: s(&r["name"]),
                    branch: s(&r["head_branch"]),
                    status: if s(&r["status"]) == "completed" { s(&r["conclusion"]) } else { s(&r["status"]) },
                    url: s(&r["html_url"]),
                })
                .collect(),
            Kind::GitLab => arr(&self.call("GET", &format!("/pipelines?ref={b}&per_page=20"), None)?)
                .iter()
                .map(|r| Run {
                    id: r["id"].as_u64().unwrap_or(0),
                    name: format!("pipeline #{}", r["id"]),
                    branch: s(&r["ref"]),
                    status: s(&r["status"]),
                    url: s(&r["web_url"]),
                })
                .collect(),
            Kind::Gitea => self
                .call("GET", "/actions/tasks?limit=20", None)
                .map(|v| {
                    v["workflow_runs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|r| s(&r["head_branch"]) == branch)
                        .map(|r| Run {
                            id: r["id"].as_u64().unwrap_or(0),
                            name: s(&r["name"]),
                            branch: s(&r["head_branch"]),
                            status: s(&r["status"]),
                            url: s(&r["url"]),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Kind::Bitbucket => arr(&self.call("GET", "/pipelines/?sort=-created_on&pagelen=20", None)?)
                .iter()
                .filter(|r| s(&r["target"]["ref_name"]) == branch)
                .map(|r| Run {
                    id: r["build_number"].as_u64().unwrap_or(0),
                    name: format!("pipeline #{}", r["build_number"]),
                    branch: s(&r["target"]["ref_name"]),
                    status: s(&r["state"]["result"]["name"])
                        .to_lowercase()
                        .chars()
                        .chain(s(&r["state"]["name"]).to_lowercase().chars().filter(|_| r["state"]["result"].is_null()))
                        .collect(),
                    url: format!("{}/pipelines/results/{}", self.r.web, r["build_number"]),
                })
                .collect(),
        })
    }

    pub fn rerun(&self, id: u64) -> Result<(), String> {
        match self.r.kind {
            Kind::GitHub => self.call("POST", &format!("/actions/runs/{id}/rerun-failed-jobs"), None)?,
            Kind::GitLab => self.call("POST", &format!("/pipelines/{id}/retry"), None)?,
            _ => return Err("re-running pipelines is not supported for this host".into()),
        };
        Ok(())
    }

    pub fn snippet(&self, filename: &str, content: &str, description: &str, public: bool) -> Result<String, String> {
        let v = match self.r.kind {
            Kind::GitHub => self.call("POST", "/gists", Some(json!({ "description": description, "public": public, "files": { filename: { "content": content } } })))?,
            Kind::GitLab => self.call("POST", "/snippets", Some(json!({ "title": if description.is_empty() { filename } else { description }, "visibility": if public { "public" } else { "private" }, "files": [{ "file_path": filename, "content": content }] })))?,
            Kind::Bitbucket => return Err("create Bitbucket snippets on the website".into()),
            Kind::Gitea => return Err("Gitea has no snippets".into()),
        };
        Ok(v["html_url"].as_str().or(v["web_url"].as_str()).unwrap_or("").to_string())
    }

    pub fn fetch_ref(&self, n: u64) -> Result<String, String> {
        Ok(match self.r.kind {
            Kind::GitHub | Kind::Gitea => format!("pull/{n}/head"),
            Kind::GitLab => format!("merge-requests/{n}/head"),
            Kind::Bitbucket => self.pull(n)?.0.source,
        })
    }

    pub fn default_branch(&self) -> Result<String, String> {
        let v = self.call("GET", "", None)?;
        Ok(v["default_branch"].as_str().or(v["mainbranch"]["name"].as_str()).unwrap_or("main").to_string())
    }
}

pub fn web_link(r: &Remote, rev: &str, path: &str, line: Option<u32>, end: Option<u32>) -> String {
    let path = path.trim_start_matches('/');
    let (l, e) = (line.unwrap_or(0), end.unwrap_or(0));
    match r.kind {
        Kind::GitHub => format!(
            "{}/blob/{rev}/{path}{}",
            r.web,
            if l > 0 { if e > l { format!("#L{l}-L{e}") } else { format!("#L{l}") } } else { String::new() }
        ),
        Kind::GitLab => format!(
            "{}/-/blob/{rev}/{path}{}",
            r.web,
            if l > 0 { if e > l { format!("#L{l}-{e}") } else { format!("#L{l}") } } else { String::new() }
        ),
        Kind::Gitea => format!(
            "{}/src/commit/{rev}/{path}{}",
            r.web,
            if l > 0 { if e > l { format!("#L{l}-L{e}") } else { format!("#L{l}") } } else { String::new() }
        ),
        Kind::Bitbucket => format!(
            "{}/src/{rev}/{path}{}",
            r.web,
            if l > 0 { if e > l { format!("#lines-{l}:{e}") } else { format!("#lines-{l}") } } else { String::new() }
        ),
    }
}

pub fn valid_clone_url(url: &str) -> bool {
    let u = url.trim();
    !u.starts_with('-')
        && !u.contains(char::is_whitespace)
        && (u.starts_with("https://") || u.starts_with("ssh://") || u.starts_with("git@") && u.contains(':'))
        && !u.contains("::")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_remotes() {
        let r = parse_remote("git@github.com:washedbucket/Ide.git", |_| None).unwrap();
        assert_eq!(
            (r.kind, r.owner.as_str(), r.repo.as_str(), r.api.as_str()),
            (Kind::GitHub, "washedbucket", "Ide", "https://api.github.com")
        );
        let r = parse_remote("https://gitlab.com/group/sub/proj.git", |_| None).unwrap();
        assert_eq!((r.kind, r.owner.as_str(), r.repo.as_str()), (Kind::GitLab, "group/sub", "proj"));
        let r = parse_remote("https://user:tok@codeberg.org/me/x", |_| None).unwrap();
        assert_eq!(
            (r.kind, r.host.as_str(), r.web.as_str()),
            (Kind::Gitea, "codeberg.org", "https://codeberg.org/me/x")
        );
        let r = parse_remote("ssh://git@git.corp.local:2222/team/app.git", |_| Some("gitea".into())).unwrap();
        assert_eq!((r.kind, r.owner.as_str(), r.api.as_str()), (Kind::Gitea, "team", "https://git.corp.local/api/v1"));
        let r = parse_remote("git@bitbucket.org:ws/repo.git", |_| None).unwrap();
        assert_eq!(
            web_link(&r, "abc", "src/a.rs", Some(3), Some(5)),
            "https://bitbucket.org/ws/repo/src/abc/src/a.rs#lines-3:5"
        );
        assert_eq!(b64(b"user:pw"), "dXNlcjpwdw==");
        assert!(!valid_clone_url("--upload-pack=x"));
        assert!(valid_clone_url("git@github.com:a/b.git"));
    }

    #[test]
    fn token_never_leaves_api_host() {
        let c = Client::new(parse_remote("https://github.com/a/b", |_| None).unwrap());
        assert!(c.call("GET", "https://evil.example/x", None).unwrap_err().contains("refusing"));
    }
}

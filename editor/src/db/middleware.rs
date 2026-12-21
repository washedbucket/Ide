//! Clients for infrastructure services browsed like databases: RabbitMQ, Consul, etcd, Nacos and the like, over their
//! HTTP APIs.

use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Endpoint {
    pub kind: String,
    pub url: String,
    pub user: String,
    pub password: String,
    pub vhost: String,
    pub namespace: String,
}

fn agent() -> crate::net::Agent {
    crate::net::Agent::new(Duration::from_secs(60), 3, "Cascade IDE")
}

/// Standard base64 with padding, from the shared encoder.
pub use extras::encoding::base64 as b64e;

pub fn b64d(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    out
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

fn http(method: &str, url: &str, headers: &[(&str, String)], body: Option<String>) -> Result<Value, String> {
    let mut b = crate::net::http::Request::builder().method(method).uri(url).header("Accept", "application/json");
    for (k, v) in headers {
        b = b.header(*k, v.as_str());
    }
    let a = agent();
    let res = match body {
        Some(s) => a.run(b.header("Content-Type", "application/json").body(s).map_err(|e| e.to_string())?),
        None => a.run(b.body(()).map_err(|e| e.to_string())?),
    };
    let mut r = res.map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let text = r.body_mut().with_config().limit(64 * 1024 * 1024).read_to_string().unwrap_or_default();
    if status >= 400 {
        return Err(format!("HTTP {status}: {}", text.chars().take(1000).collect::<String>()));
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

fn basic(e: &Endpoint) -> Vec<(&'static str, String)> {
    if e.user.is_empty() {
        Vec::new()
    } else {
        vec![("Authorization", format!("Basic {}", b64e(format!("{}:{}", e.user, e.password).as_bytes())))]
    }
}

fn base(e: &Endpoint, default_port: u16) -> Result<String, String> {
    let u = e.url.trim().trim_end_matches('/');
    if u.is_empty() {
        return Err("enter the server address".into());
    }
    let u = if u.contains("://") {
        u.to_string()
    } else if u.contains(':') {
        format!("http://{u}")
    } else {
        format!("http://{u}:{default_port}")
    };
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return Err("use an http:// or https:// address".into());
    }
    Ok(u)
}

fn rabbit(e: &Endpoint, action: &str, a: &Value) -> Result<Value, String> {
    let b = format!("{}/api", base(e, 15672)?);
    let h = basic(e);
    let vh = enc(if e.vhost.is_empty() { "/" } else { &e.vhost });
    let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
    match action {
        "overview" => http("GET", &format!("{b}/overview"), &h, None),
        "list" => {
            let q = http("GET", &format!("{b}/queues/{vh}"), &h, None)?;
            Ok(json!(q.as_array().into_iter().flatten().map(|x| json!({ "name": x["name"], "detail": format!("{} messages · {} consumers · {}", x["messages"].as_u64().unwrap_or(0), x["consumers"].as_u64().unwrap_or(0), x["state"].as_str().unwrap_or("")) })).collect::<Vec<_>>()))
        }
        "exchanges" => http("GET", &format!("{b}/exchanges/{vh}"), &h, None),
        "read" => {
            let msgs = http("POST", &format!("{b}/queues/{vh}/{}/get", enc(&s("name"))), &h, Some(json!({ "count": a["count"].as_u64().unwrap_or(20), "ackmode": "ack_requeue_true", "encoding": "auto", "truncate": 50000 }).to_string()))?;
            Ok(json!(msgs.as_array().into_iter().flatten().map(|m| json!({ "key": m["routing_key"], "value": m["payload"], "meta": { "exchange": m["exchange"], "redelivered": m["redelivered"], "properties": m["properties"] } })).collect::<Vec<_>>()))
        }
        "write" => {
            let ex = s("exchange");
            let r = http("POST", &format!("{b}/exchanges/{vh}/{}/publish", enc(if ex.is_empty() { "amq.default" } else { &ex })), &h, Some(json!({ "properties": {}, "routing_key": s("name"), "payload": s("value"), "payload_encoding": "string" }).to_string()))?;
            Ok(json!({ "routed": r["routed"] }))
        }
        "purge" => http("DELETE", &format!("{b}/queues/{vh}/{}/contents", enc(&s("name"))), &h, None),
        _ => Err(format!("unknown action {action}")),
    }
}

fn consul(e: &Endpoint, action: &str, a: &Value) -> Result<Value, String> {
    let b = format!("{}/v1", base(e, 8500)?);
    let h: Vec<(&str, String)> =
        if e.password.is_empty() { Vec::new() } else { vec![("X-Consul-Token", e.password.clone())] };
    let key = a["name"].as_str().unwrap_or("").trim_start_matches('/').to_string();
    let path = key.split('/').map(enc).collect::<Vec<_>>().join("/");
    match action {
        "list" => {
            let v = http("GET", &format!("{b}/kv/{path}?keys"), &h, None)
                .or_else(|e| if e.starts_with("HTTP 404") { Ok(json!([])) } else { Err(e) })?;
            Ok(json!(
                v.as_array().into_iter().flatten().map(|k| json!({ "name": k, "detail": "" })).collect::<Vec<_>>()
            ))
        }
        "read" => {
            let v = http("GET", &format!("{b}/kv/{path}"), &h, None)?;
            Ok(json!(v.as_array().into_iter().flatten().map(|x| json!({ "key": x["Key"], "value": String::from_utf8_lossy(&b64d(x["Value"].as_str().unwrap_or(""))), "meta": { "modify_index": x["ModifyIndex"], "flags": x["Flags"] } })).collect::<Vec<_>>()))
        }
        "write" => {
            let mut b2 = crate::net::http::Request::builder().method("PUT").uri(format!("{b}/kv/{path}").as_str());
            for (k, v) in &h {
                b2 = b2.header(*k, v.as_str());
            }
            let r = agent()
                .run(b2.body(a["value"].as_str().unwrap_or("").to_string()).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "ok": r.status().is_success() }))
        }
        "delete" => http("DELETE", &format!("{b}/kv/{path}"), &h, None),
        "services" => {
            let v = http("GET", &format!("{b}/catalog/services"), &h, None)?;
            let mut out = Vec::new();
            for (name, tags) in v.as_object().into_iter().flatten() {
                let health = http("GET", &format!("{b}/health/checks/{}", enc(name)), &h, None).unwrap_or(json!([]));
                let states: Vec<String> = health
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["Status"].as_str().map(str::to_string))
                    .collect();
                out.push(json!({ "name": name, "detail": format!("{} · {}", tags, if states.is_empty() { "no checks".into() } else { states.join(", ") }) }));
            }
            Ok(json!(out))
        }
        _ => Err(format!("unknown action {action}")),
    }
}

fn etcd(e: &Endpoint, action: &str, a: &Value) -> Result<Value, String> {
    let b = base(e, 2379)?;
    let mut h: Vec<(&str, String)> = Vec::new();
    if !e.user.is_empty() {
        let t = http(
            "POST",
            &format!("{b}/v3/auth/authenticate"),
            &[],
            Some(json!({ "name": e.user, "password": e.password }).to_string()),
        )?;
        h.push(("Authorization", t["token"].as_str().unwrap_or("").to_string()));
    }
    let key = a["name"].as_str().unwrap_or("");
    let prefix_end = |k: &str| -> String {
        let mut v = k.as_bytes().to_vec();
        while let Some(last) = v.pop() {
            if last < 0xff {
                v.push(last + 1);
                return b64e(&v);
            }
        }
        b64e(&[0])
    };
    match action {
        "list" => {
            let v = http("POST", &format!("{b}/v3/kv/range"), &h, Some(json!({ "key": b64e(if key.is_empty() { b"\0" } else { key.as_bytes() }), "range_end": if key.is_empty() { b64e(&[0]) } else { prefix_end(key) }, "keys_only": true, "limit": 1000 }).to_string()))?;
            Ok(json!(v["kvs"].as_array().into_iter().flatten().map(|k| json!({ "name": String::from_utf8_lossy(&b64d(k["key"].as_str().unwrap_or(""))), "detail": format!("rev {}", k["mod_revision"].as_str().unwrap_or("")) })).collect::<Vec<_>>()))
        }
        "read" => {
            let v = http(
                "POST",
                &format!("{b}/v3/kv/range"),
                &h,
                Some(json!({ "key": b64e(key.as_bytes()) }).to_string()),
            )?;
            Ok(json!(v["kvs"].as_array().into_iter().flatten().map(|k| json!({ "key": String::from_utf8_lossy(&b64d(k["key"].as_str().unwrap_or(""))), "value": String::from_utf8_lossy(&b64d(k["value"].as_str().unwrap_or(""))), "meta": { "version": k["version"], "lease": k["lease"] } })).collect::<Vec<_>>()))
        }
        "write" => http(
            "POST",
            &format!("{b}/v3/kv/put"),
            &h,
            Some(
                json!({ "key": b64e(key.as_bytes()), "value": b64e(a["value"].as_str().unwrap_or("").as_bytes()) })
                    .to_string(),
            ),
        ),
        "delete" => http(
            "POST",
            &format!("{b}/v3/kv/deleterange"),
            &h,
            Some(json!({ "key": b64e(key.as_bytes()) }).to_string()),
        ),
        "services" => http("POST", &format!("{b}/v3/maintenance/status"), &h, Some("{}".into())),
        _ => Err(format!("unknown action {action}")),
    }
}

fn nacos(e: &Endpoint, action: &str, a: &Value) -> Result<Value, String> {
    let b = format!("{}/nacos", base(e, 8848)?);
    let mut token = String::new();
    if !e.user.is_empty() {
        let mut req = crate::net::http::Request::builder().method("POST").uri(format!("{b}/v1/auth/login").as_str());
        req = req.header("Content-Type", "application/x-www-form-urlencoded");
        let mut r = agent()
            .run(
                req.body(format!("username={}&password={}", enc(&e.user), enc(&e.password)))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap_or_default()).unwrap_or(Value::Null);
        token = v["accessToken"].as_str().unwrap_or("").to_string();
    }
    let tk = if token.is_empty() { String::new() } else { format!("&accessToken={}", enc(&token)) };
    let ns = if e.namespace.is_empty() { String::new() } else { format!("&tenant={}", enc(&e.namespace)) };
    let name = a["name"].as_str().unwrap_or("");
    let (data_id, group) = name.split_once('@').map_or((name, "DEFAULT_GROUP"), |(d, g)| (d, g));
    match action {
        "list" => {
            let v = http(
                "GET",
                &format!("{b}/v1/cs/configs?search=blur&dataId=&group=&pageNo=1&pageSize=200{ns}{tk}"),
                &[],
                None,
            )?;
            Ok(json!(v["pageItems"].as_array().into_iter().flatten().map(|c| json!({ "name": format!("{}@{}", c["dataId"].as_str().unwrap_or(""), c["group"].as_str().unwrap_or("")), "detail": c["type"] })).collect::<Vec<_>>()))
        }
        "read" => {
            let v = http(
                "GET",
                &format!("{b}/v1/cs/configs?dataId={}&group={}{ns}{tk}", enc(data_id), enc(group)),
                &[],
                None,
            )?;
            Ok(
                json!([{ "key": name, "value": v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()), "meta": {} }]),
            )
        }
        "write" => {
            let req = crate::net::http::Request::builder()
                .method("POST")
                .uri(format!("{b}/v1/cs/configs?{}", tk.trim_start_matches('&')).as_str())
                .header("Content-Type", "application/x-www-form-urlencoded");
            let body = format!(
                "dataId={}&group={}&content={}{}",
                enc(data_id),
                enc(group),
                enc(a["value"].as_str().unwrap_or("")),
                ns
            );
            let r = agent().run(req.body(body).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": r.status().is_success() }))
        }
        "delete" => http(
            "DELETE",
            &format!("{b}/v1/cs/configs?dataId={}&group={}{ns}{tk}", enc(data_id), enc(group)),
            &[],
            None,
        ),
        "services" => {
            let v = http(
                "GET",
                &format!(
                    "{b}/v1/ns/service/list?pageNo=1&pageSize=200{}{tk}",
                    if e.namespace.is_empty() { String::new() } else { format!("&namespaceId={}", enc(&e.namespace)) }
                ),
                &[],
                None,
            )?;
            Ok(json!(
                v["doms"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|d| json!({ "name": d, "detail": "" }))
                    .collect::<Vec<_>>()
            ))
        }
        _ => Err(format!("unknown action {action}")),
    }
}

fn kcat(e: &Endpoint, args: &[String], input: Option<&str>) -> Result<String, String> {
    let bin = crate::which::which("kcat")
        .or_else(|_| crate::which::which("kafkacat"))
        .map_err(|_| "install kcat to browse Kafka")?;
    let dir = crate::settings::config_dir().join("tmp");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let cfg = dir.join(format!("kcat-{}-{}.conf", std::process::id(), Instant::now().elapsed().as_nanos()));
    let mut conf = format!("bootstrap.servers={}\n", e.url.trim());
    if !e.user.is_empty() {
        conf.push_str(&format!(
            "security.protocol=SASL_SSL\nsasl.mechanisms=PLAIN\nsasl.username={}\nsasl.password={}\n",
            e.user, e.password
        ));
    }
    {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&cfg)
                .map_err(|e| e.to_string())?;
            f.write_all(conf.as_bytes()).map_err(|e| e.to_string())?;
        }
        #[cfg(not(unix))]
        std::fs::write(&cfg, &conf).map_err(|e| e.to_string())?;
    }
    let mut child = Command::new(bin)
        .arg("-F")
        .arg(&cfg)
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string());
    if let Ok(c) = child.as_mut()
        && let (Some(text), Some(mut w)) = (input, c.stdin.take())
    {
        let _ = w.write_all(text.as_bytes());
    }
    let out = child.and_then(|c| c.wait_with_output().map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&cfg);
    let o = out?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr)
            .lines()
            .filter(|l| !l.contains("Reading configuration"))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

fn valid_topic(t: &str) -> Result<&str, String> {
    if !t.is_empty() && t.len() < 250 && t.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        Ok(t)
    } else {
        Err(format!("invalid topic {t}"))
    }
}

fn kafka(e: &Endpoint, action: &str, a: &Value) -> Result<Value, String> {
    let name = a["name"].as_str().unwrap_or("");
    match action {
        "overview" | "list" => {
            let v: Value =
                serde_json::from_str(&kcat(e, &["-L".into(), "-J".into()], None)?).map_err(|e| e.to_string())?;
            if action == "overview" {
                return Ok(json!({ "brokers": v["brokers"], "topics": v["topics"].as_array().map_or(0, Vec::len) }));
            }
            Ok(json!(v["topics"].as_array().into_iter().flatten().filter(|t| !t["topic"].as_str().unwrap_or("").starts_with("__")).map(|t| json!({ "name": t["topic"], "detail": format!("{} partitions", t["partitions"].as_array().map_or(0, Vec::len)) })).collect::<Vec<_>>()))
        }
        "read" => {
            let n = a["count"].as_u64().unwrap_or(20).min(1000);
            let out = kcat(
                e,
                &[
                    "-C".into(),
                    "-t".into(),
                    valid_topic(name)?.into(),
                    "-o".into(),
                    format!("-{n}"),
                    "-e".into(),
                    "-J".into(),
                    "-c".into(),
                    n.to_string(),
                ],
                None,
            )?;
            Ok(json!(out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).map(|m| json!({ "key": m["key"], "value": m["payload"], "meta": { "partition": m["partition"], "offset": m["offset"], "ts": m["ts"] } })).collect::<Vec<_>>()))
        }
        "write" => {
            let key = a["key"].as_str().unwrap_or("");
            let value = a["value"].as_str().unwrap_or("");
            let line = if key.is_empty() { format!("{value}\n") } else { format!("{key}\t{value}\n") };
            let mut args = vec!["-P".to_string(), "-t".into(), valid_topic(name)?.into()];
            if !key.is_empty() {
                args.push("-K".into());
                args.push("\t".into());
            }
            kcat(e, &args, Some(&line))?;
            Ok(json!({ "ok": true }))
        }
        _ => Err(format!("unknown action {action}")),
    }
}

fn mqtt_str(s: &str) -> Vec<u8> {
    let mut v = (s.len() as u16).to_be_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v
}

fn mqtt_packet(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    let mut len = body.len();
    loop {
        let mut b = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            b |= 0x80;
        }
        out.push(b);
        if len == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

fn mqtt_read(s: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut h = [0u8; 1];
    s.read_exact(&mut h)?;
    let (mut len, mut mul) = (0usize, 1usize);
    loop {
        let mut b = [0u8; 1];
        s.read_exact(&mut b)?;
        len += (b[0] & 0x7f) as usize * mul;
        mul *= 128;
        if b[0] & 0x80 == 0 || mul > 128 * 128 * 128 {
            break;
        }
    }
    let mut body = vec![0u8; len.min(16 * 1024 * 1024)];
    s.read_exact(&mut body)?;
    Ok((h[0], body))
}

fn mqtt_connect(e: &Endpoint) -> Result<TcpStream, String> {
    let addr = e.url.trim().trim_start_matches("mqtt://").trim_start_matches("tcp://");
    let addr = if addr.contains(':') { addr.to_string() } else { format!("{addr}:1883") };
    let mut s = TcpStream::connect(&addr).map_err(|err| format!("{addr}: {err}"))?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let mut flags = 0x02u8;
    let mut payload = mqtt_str(&format!("cascade-ide-{}", std::process::id()));
    if !e.user.is_empty() {
        flags |= 0x80;
        payload.extend(mqtt_str(&e.user));
        if !e.password.is_empty() {
            flags |= 0x40;
            payload.extend(mqtt_str(&e.password));
        }
    }
    let mut body = mqtt_str("MQTT");
    body.extend_from_slice(&[4, flags, 0, 60]);
    body.extend(payload);
    s.write_all(&mqtt_packet(0x10, &body)).map_err(|e| e.to_string())?;
    let (k, b) = mqtt_read(&mut s).map_err(|e| format!("no CONNACK: {e}"))?;
    if k >> 4 != 2 || b.get(1).copied().unwrap_or(1) != 0 {
        return Err(format!("the broker refused the connection (code {})", b.get(1).copied().unwrap_or(255)));
    }
    Ok(s)
}

fn mqtt(e: &Endpoint, action: &str, a: &Value) -> Result<Value, String> {
    let topic = a["name"].as_str().unwrap_or("#");
    if topic.is_empty() || topic.len() > 1000 {
        return Err("enter a topic".into());
    }
    let mut s = mqtt_connect(e)?;
    match action {
        "read" | "list" => {
            let mut body = 1u16.to_be_bytes().to_vec();
            body.extend(mqtt_str(if action == "list" { "#" } else { topic }));
            body.push(0);
            s.write_all(&mqtt_packet(0x82, &body)).map_err(|e| e.to_string())?;
            let secs = a["seconds"].as_u64().unwrap_or(3).clamp(1, 60);
            let max = a["count"].as_u64().unwrap_or(100) as usize;
            let end = Instant::now() + Duration::from_secs(secs);
            s.set_read_timeout(Some(Duration::from_millis(300))).ok();
            let mut msgs: Vec<Value> = Vec::new();
            while Instant::now() < end && msgs.len() < max {
                match mqtt_read(&mut s) {
                    Ok((k, b)) if k >> 4 == 3 && b.len() >= 2 => {
                        let tl = u16::from_be_bytes([b[0], b[1]]) as usize;
                        let t = String::from_utf8_lossy(&b[2..2 + tl.min(b.len() - 2)]).into_owned();
                        let qos = (k >> 1) & 3;
                        let start = 2 + tl + if qos > 0 { 2 } else { 0 };
                        let payload = String::from_utf8_lossy(b.get(start..).unwrap_or(&[])).into_owned();
                        msgs.push(
                            json!({ "key": t, "value": payload, "meta": { "retained": k & 1 == 1, "qos": qos } }),
                        );
                    }
                    Ok(_) => {}
                    Err(err) if matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    }
                    Err(err) => return Err(err.to_string()),
                }
            }
            let _ = s.write_all(&[0xe0, 0]);
            if action == "list" {
                let mut topics: Vec<String> =
                    msgs.iter().filter_map(|m| m["key"].as_str().map(str::to_string)).collect();
                topics.sort();
                topics.dedup();
                return Ok(json!(topics.into_iter().map(|t| json!({ "name": t, "detail": "" })).collect::<Vec<_>>()));
            }
            Ok(json!(msgs))
        }
        "write" => {
            if topic.contains(['#', '+']) {
                return Err("publish to a concrete topic, not a wildcard".into());
            }
            let mut body = mqtt_str(topic);
            body.extend_from_slice(a["value"].as_str().unwrap_or("").as_bytes());
            let retain = u8::from(a["retain"].as_bool().unwrap_or(false));
            s.write_all(&mqtt_packet(0x30 | retain, &body)).map_err(|e| e.to_string())?;
            let _ = s.write_all(&[0xe0, 0]);
            Ok(json!({ "ok": true }))
        }
        _ => Err(format!("unknown action {action}")),
    }
}

struct Zk {
    s: TcpStream,
    xid: i32,
}

fn zk_str(out: &mut Vec<u8>, v: &str) {
    out.extend_from_slice(&(v.len() as i32).to_be_bytes());
    out.extend_from_slice(v.as_bytes());
}

fn zk_buf(out: &mut Vec<u8>, v: Option<&[u8]>) {
    match v {
        Some(b) => {
            out.extend_from_slice(&(b.len() as i32).to_be_bytes());
            out.extend_from_slice(b);
        }
        None => out.extend_from_slice(&(-1i32).to_be_bytes()),
    }
}

struct Reader<'a>(&'a [u8], usize);

impl Reader<'_> {
    fn i32(&mut self) -> Result<i32, String> {
        let b = self.0.get(self.1..self.1 + 4).ok_or("short reply")?;
        self.1 += 4;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i64(&mut self) -> Result<i64, String> {
        let b = self.0.get(self.1..self.1 + 8).ok_or("short reply")?;
        self.1 += 8;
        Ok(i64::from_be_bytes(b.try_into().map_err(|_| "short reply")?))
    }
    fn buf(&mut self) -> Result<Option<Vec<u8>>, String> {
        let n = self.i32()?;
        if n < 0 {
            return Ok(None);
        }
        let b = self.0.get(self.1..self.1 + n as usize).ok_or("short reply")?.to_vec();
        self.1 += n as usize;
        Ok(Some(b))
    }
    fn string(&mut self) -> Result<String, String> {
        Ok(String::from_utf8_lossy(&self.buf()?.unwrap_or_default()).into_owned())
    }
    fn stat(&mut self) -> Result<Value, String> {
        let czxid = self.i64()?;
        let mzxid = self.i64()?;
        let ctime = self.i64()?;
        let mtime = self.i64()?;
        let version = self.i32()?;
        let cversion = self.i32()?;
        let _aversion = self.i32()?;
        let owner = self.i64()?;
        let len = self.i32()?;
        let children = self.i32()?;
        let _pzxid = self.i64()?;
        Ok(
            json!({ "czxid": czxid, "mzxid": mzxid, "ctime": ctime, "mtime": mtime, "version": version, "cversion": cversion, "ephemeral": owner != 0, "dataLength": len, "children": children }),
        )
    }
}

fn zk_error(code: i32) -> String {
    match code {
        -101 => "the node does not exist".into(),
        -102 => "authentication required or not authorised".into(),
        -103 => "version mismatch".into(),
        -108 => "the node has children".into(),
        -110 => "the node already exists".into(),
        -115 => "authentication failed".into(),
        other => format!("ZooKeeper error {other}"),
    }
}

impl Zk {
    fn connect(e: &Endpoint) -> Result<Zk, String> {
        let addr = e.url.trim().trim_start_matches("zk://");
        let first = addr.split(',').next().unwrap_or(addr).split('/').next().unwrap_or("");
        let addr = if first.contains(':') { first.to_string() } else { format!("{first}:2181") };
        let s = TcpStream::connect(&addr).map_err(|err| format!("{addr}: {err}"))?;
        s.set_read_timeout(Some(Duration::from_secs(10))).ok();
        let mut body = Vec::new();
        body.extend_from_slice(&0i32.to_be_bytes());
        body.extend_from_slice(&0i64.to_be_bytes());
        body.extend_from_slice(&30000i32.to_be_bytes());
        body.extend_from_slice(&0i64.to_be_bytes());
        zk_buf(&mut body, Some(&[0u8; 16]));
        body.push(0);
        let mut zk = Zk { s, xid: 0 };
        zk.send_raw(&body)?;
        let r = zk.recv_raw()?;
        let mut rd = Reader(&r, 0);
        let _proto = rd.i32()?;
        let timeout = rd.i32()?;
        if timeout <= 0 {
            return Err("ZooKeeper refused the session".into());
        }
        if !e.user.is_empty() {
            let mut a = Vec::new();
            a.extend_from_slice(&(-4i32).to_be_bytes());
            a.extend_from_slice(&100i32.to_be_bytes());
            a.extend_from_slice(&0i32.to_be_bytes());
            zk_str(&mut a, "digest");
            zk_buf(&mut a, Some(format!("{}:{}", e.user, e.password).as_bytes()));
            zk.send_raw(&a)?;
            let r = zk.recv_raw()?;
            let mut rd = Reader(&r, 0);
            let _ = rd.i32()?;
            let _ = rd.i64()?;
            let err = rd.i32()?;
            if err != 0 {
                return Err(zk_error(err));
            }
        }
        Ok(zk)
    }

    fn send_raw(&mut self, body: &[u8]) -> Result<(), String> {
        let mut out = (body.len() as i32).to_be_bytes().to_vec();
        out.extend_from_slice(body);
        self.s.write_all(&out).map_err(|e| e.to_string())
    }

    fn recv_raw(&mut self) -> Result<Vec<u8>, String> {
        let mut len = [0u8; 4];
        self.s.read_exact(&mut len).map_err(|e| e.to_string())?;
        let n = i32::from_be_bytes(len).clamp(0, 64 * 1024 * 1024) as usize;
        let mut b = vec![0u8; n];
        self.s.read_exact(&mut b).map_err(|e| e.to_string())?;
        Ok(b)
    }

    fn call(&mut self, op: i32, body: &[u8]) -> Result<Vec<u8>, String> {
        self.xid += 1;
        let mut req = self.xid.to_be_bytes().to_vec();
        req.extend_from_slice(&op.to_be_bytes());
        req.extend_from_slice(body);
        self.send_raw(&req)?;
        loop {
            let r = self.recv_raw()?;
            let mut rd = Reader(&r, 0);
            let xid = rd.i32()?;
            let _zxid = rd.i64()?;
            let err = rd.i32()?;
            if xid != self.xid {
                continue;
            }
            if err != 0 {
                return Err(zk_error(err));
            }
            return Ok(r[16..].to_vec());
        }
    }

    fn children(&mut self, path: &str) -> Result<(Vec<String>, Value), String> {
        let mut b = Vec::new();
        zk_str(&mut b, path);
        b.push(0);
        let r = self.call(12, &b)?;
        let mut rd = Reader(&r, 0);
        let n = rd.i32()?.max(0);
        let mut out = Vec::new();
        for _ in 0..n {
            out.push(rd.string()?);
        }
        out.sort();
        Ok((out, rd.stat()?))
    }

    fn get(&mut self, path: &str) -> Result<(Option<Vec<u8>>, Value), String> {
        let mut b = Vec::new();
        zk_str(&mut b, path);
        b.push(0);
        let r = self.call(4, &b)?;
        let mut rd = Reader(&r, 0);
        let data = rd.buf()?;
        Ok((data, rd.stat()?))
    }

    fn set_or_create(&mut self, path: &str, data: &[u8]) -> Result<&'static str, String> {
        let mut b = Vec::new();
        zk_str(&mut b, path);
        zk_buf(&mut b, Some(data));
        b.extend_from_slice(&(-1i32).to_be_bytes());
        match self.call(5, &b) {
            Ok(_) => Ok("updated"),
            Err(e) if e.contains("does not exist") => {
                let mut c = Vec::new();
                zk_str(&mut c, path);
                zk_buf(&mut c, Some(data));
                c.extend_from_slice(&1i32.to_be_bytes());
                c.extend_from_slice(&31i32.to_be_bytes());
                zk_str(&mut c, "world");
                zk_str(&mut c, "anyone");
                c.extend_from_slice(&0i32.to_be_bytes());
                self.call(1, &c).map(|_| "created")
            }
            Err(e) => Err(e),
        }
    }

    fn delete(&mut self, path: &str) -> Result<(), String> {
        let mut b = Vec::new();
        zk_str(&mut b, path);
        b.extend_from_slice(&(-1i32).to_be_bytes());
        self.call(2, &b).map(|_| ())
    }
}

impl Drop for Zk {
    fn drop(&mut self) {
        let mut req = (self.xid + 1).to_be_bytes().to_vec();
        req.extend_from_slice(&(-11i32).to_be_bytes());
        let _ = self.send_raw(&req);
    }
}

fn zk_path(a: &Value) -> Result<String, String> {
    let p = a["name"].as_str().unwrap_or("/");
    let p = if p.is_empty() { "/" } else { p };
    let p = if p.starts_with('/') { p.to_string() } else { format!("/{p}") };
    if p.len() > 1 && p.ends_with('/') || p.contains("//") || p.split('/').any(|s| s == "." || s == "..") {
        return Err(format!("invalid ZooKeeper path {p}"));
    }
    Ok(p)
}

fn zookeeper(e: &Endpoint, action: &str, a: &Value) -> Result<Value, String> {
    let path = zk_path(a)?;
    let mut zk = Zk::connect(e)?;
    match action {
        "list" => {
            let (kids, _) = zk.children(&path)?;
            let base = if path == "/" { String::new() } else { path.clone() };
            let mut out = Vec::new();
            for k in kids.iter().take(500) {
                let full = format!("{base}/{k}");
                let detail = zk
                    .get(&full)
                    .map(|(_, st)| {
                        format!(
                            "{} bytes · {} children{}",
                            st["dataLength"],
                            st["children"],
                            if st["ephemeral"] == true { " · ephemeral" } else { "" }
                        )
                    })
                    .unwrap_or_default();
                out.push(json!({ "name": full, "detail": detail }));
            }
            Ok(json!(out))
        }
        "read" => {
            let (data, stat) = zk.get(&path)?;
            Ok(json!([{ "key": path, "value": data.map(|d| String::from_utf8_lossy(&d).into_owned()), "meta": stat }]))
        }
        "write" => Ok(json!({ "result": zk.set_or_create(&path, a["value"].as_str().unwrap_or("").as_bytes())? })),
        "delete" => zk.delete(&path).map(|_| json!({ "ok": true })),
        "overview" => {
            let (kids, stat) = zk.children("/")?;
            Ok(json!({ "root": kids, "stat": stat }))
        }
        _ => Err(format!("unknown action {action}")),
    }
}

pub fn call(e: &Endpoint, action: &str, args: &Value) -> Result<Value, String> {
    match e.kind.as_str() {
        "rabbitmq" => rabbit(e, action, args),
        "consul" => consul(e, action, args),
        "etcd" => etcd(e, action, args),
        "nacos" => nacos(e, action, args),
        "kafka" => kafka(e, action, args),
        "mqtt" => mqtt(e, action, args),
        "zookeeper" => zookeeper(e, action, args),
        other => Err(format!("unsupported service {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_packets() {
        assert_eq!(b64e(b"hello"), "aGVsbG8=");
        assert_eq!(b64d("aGVsbG8="), b"hello");
        assert_eq!(mqtt_packet(0x30, &[0; 200])[1..3], [0xc8, 0x01]);
        assert!(valid_topic("orders.v1").is_ok() && valid_topic("a b").is_err());
        assert!(base(&Endpoint { url: "ftp://x".into(), ..Default::default() }, 1).is_err());
        assert_eq!(
            base(&Endpoint { url: "localhost".into(), ..Default::default() }, 8500).unwrap(),
            "http://localhost:8500"
        );
    }

    #[test]
    fn mqtt_roundtrip_against_fake_broker() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let (k, _) = mqtt_read(&mut s).unwrap();
            assert_eq!(k, 0x10);
            s.write_all(&[0x20, 2, 0, 0]).unwrap();
            let (k, _) = mqtt_read(&mut s).unwrap();
            assert_eq!(k, 0x82);
            s.write_all(&[0x90, 3, 0, 1, 0]).unwrap();
            let mut body = mqtt_str("a/b");
            body.extend_from_slice(b"hi");
            s.write_all(&mqtt_packet(0x31, &body)).unwrap();
            std::thread::sleep(Duration::from_millis(1500));
        });
        let e = Endpoint { kind: "mqtt".into(), url: format!("127.0.0.1:{port}"), ..Default::default() };
        let v = call(&e, "read", &json!({ "name": "a/#", "seconds": 1 })).unwrap();
        assert_eq!(v[0]["key"], "a/b");
        assert_eq!(v[0]["value"], "hi");
        assert_eq!(v[0]["meta"]["retained"], true);
    }

    #[test]
    fn zookeeper_against_fake_server() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let read = |s: &mut TcpStream| -> Vec<u8> {
                let mut len = [0u8; 4];
                s.read_exact(&mut len).unwrap();
                let mut b = vec![0u8; i32::from_be_bytes(len) as usize];
                s.read_exact(&mut b).unwrap();
                b
            };
            let send = |s: &mut TcpStream, body: Vec<u8>| {
                let mut out = (body.len() as i32).to_be_bytes().to_vec();
                out.extend(body);
                s.write_all(&out).unwrap();
            };
            let stat = || [0u8; 68].to_vec();
            read(&mut s);
            let mut c = 0i32.to_be_bytes().to_vec();
            c.extend(30000i32.to_be_bytes());
            c.extend(7i64.to_be_bytes());
            c.extend(16i32.to_be_bytes());
            c.extend([0u8; 16]);
            send(&mut s, c);
            loop {
                let r = read(&mut s);
                let xid = i32::from_be_bytes([r[0], r[1], r[2], r[3]]);
                let op = i32::from_be_bytes([r[4], r[5], r[6], r[7]]);
                let mut h = xid.to_be_bytes().to_vec();
                h.extend(1i64.to_be_bytes());
                match op {
                    12 => {
                        h.extend(0i32.to_be_bytes());
                        h.extend(1i32.to_be_bytes());
                        zk_str(&mut h, "app");
                        h.extend(stat());
                    }
                    4 => {
                        h.extend(0i32.to_be_bytes());
                        zk_buf(&mut h, Some(b"v1"));
                        h.extend(stat());
                    }
                    -11 => return,
                    _ => h.extend((-101i32).to_be_bytes()),
                }
                send(&mut s, h);
            }
        });
        let e = Endpoint { kind: "zookeeper".into(), url: format!("127.0.0.1:{port}"), ..Default::default() };
        let v = call(&e, "list", &json!({ "name": "/" })).unwrap();
        assert_eq!(v[0]["name"], "/app");
        assert!(zk_path(&json!({ "name": "/a/../b" })).is_err());
    }
}

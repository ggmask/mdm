use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

pub const CLI_USAGE: &str = "\
MDM Command Line (enable in Settings -> Advanced -> Automation)

  add <url>... [--folder <dir>] [--name <file>] [--later] [--json]
  list [--status all|active|finished|failed|paused|queued|trash] [--search <q>] [--limit <n>] [--json]
  get <id> [--json]
  wait <id> [--timeout <secs>] [--json]
  pause <id>... | --all [--json]
  resume <id>... | --all [--json]
  remove <id>... [--json]
  stats [--json]
  queues [--json]
  queue start|stop <general|video|torrent> [--json]
  limit <mb_per_sec|off> [--json]
  --mcp                  Run as a pure-Rust stdio MCP server for AI agents
";

pub fn read_ipc_endpoint(data_dir: &Path) -> Result<(u16, String), String> {
    let p = data_dir.join("ipc.json");
    let raw = std::fs::read_to_string(&p)
        .map_err(|_| "MDM is not running with IPC enabled. Start MDM and enable Settings -> Advanced -> Automation.".to_string())?;
    let v: Value = serde_json::from_str(&raw).map_err(|e| format!("Corrupt ipc.json: {e}"))?;
    let port = v
        .get("port")
        .and_then(Value::as_u64)
        .ok_or("Missing port in ipc.json")? as u16;
    let token = v
        .get("token")
        .and_then(Value::as_str)
        .ok_or("Missing token in ipc.json")?
        .to_string();
    Ok((port, token))
}

pub fn call_control(data_dir: &Path, payload: &Value) -> Result<Value, String> {
    let (port, token) = read_ipc_endpoint(data_dir)?;
    let addr = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect(&addr)
        .map_err(|e| format!("Failed connecting to MDM IPC ({addr}): {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let body = serde_json::to_string(payload).map_err(|e| e.to_string())?;
    let req = format!(
        "POST /v1/control HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&resp);
    let (_, body_text) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| "Malformed HTTP reply from MDM IPC.".to_string())?;
    let parsed: Value =
        serde_json::from_str(body_text).map_err(|e| format!("Invalid IPC JSON: {e}"))?;
    if let Some(err) = parsed.get("error").and_then(Value::as_str) {
        return Err(err.to_string());
    }
    Ok(parsed)
}

pub fn run_cli(command: &str, args: &[String], data_dir: &Path) -> i32 {
    let as_json = args.iter().any(|a| a == "--json");
    let res = match command {
        "add" => {
            let mut urls = Vec::new();
            let mut folder = None;
            let mut name = None;
            let mut later = false;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--folder" if i + 1 < args.len() => {
                        folder = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--name" if i + 1 < args.len() => {
                        name = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--later" => {
                        later = true;
                        i += 1;
                    }
                    "--json" => {
                        i += 1;
                    }
                    u if !u.starts_with('-') => {
                        urls.push(u.to_string());
                        i += 1;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            call_control(
                data_dir,
                &json!({
                    "cmd": "add",
                    "urls": urls,
                    "folder": folder,
                    "file_name": name,
                    "start": if later { "later" } else { "now" },
                }),
            )
        }
        "list" => {
            let mut status = "all".to_string();
            let mut search = String::new();
            let mut limit = 50_u64;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--status" if i + 1 < args.len() => {
                        status = args[i + 1].clone();
                        i += 2;
                    }
                    "--search" if i + 1 < args.len() => {
                        search = args[i + 1].clone();
                        i += 2;
                    }
                    "--limit" if i + 1 < args.len() => {
                        limit = args[i + 1].parse().unwrap_or(50);
                        i += 2;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            call_control(
                data_dir,
                &json!({"cmd": "list", "status": status, "search": search, "limit": limit}),
            )
        }
        "get" => {
            let id = args.first().map(String::as_str).unwrap_or("");
            call_control(data_dir, &json!({"cmd": "get", "id": id}))
        }
        "wait" => {
            let id = args.first().map(String::as_str).unwrap_or("");
            let timeout = args
                .windows(2)
                .find(|w| w[0] == "--timeout")
                .and_then(|w| w[1].parse::<u64>().ok())
                .unwrap_or(120)
                .min(1800);
            let start = std::time::Instant::now();
            loop {
                match call_control(data_dir, &json!({"cmd": "get", "id": id})) {
                    Ok(v) => {
                        let st = v.get("status").and_then(Value::as_str).unwrap_or("");
                        if matches!(st, "completed" | "failed" | "cancelled" | "paused") {
                            break Ok(v);
                        }
                    }
                    Err(e) => break Err(e),
                }
                if start.elapsed().as_secs() >= timeout {
                    break Err("Timed out waiting for download.".into());
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        "pause" | "resume" => {
            let all = args.iter().any(|a| a == "--all");
            let ids: Vec<String> = args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .cloned()
                .collect();
            call_control(data_dir, &json!({"cmd": command, "ids": ids, "all": all}))
        }
        "remove" => {
            let ids: Vec<String> = args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .cloned()
                .collect();
            call_control(data_dir, &json!({"cmd": "remove", "ids": ids}))
        }
        "stats" => call_control(data_dir, &json!({"cmd": "stats"})),
        "queues" => call_control(data_dir, &json!({"cmd": "queues"})),
        "queue" => {
            let sub = args.first().map(String::as_str).unwrap_or("");
            let q = args.get(1).map(String::as_str).unwrap_or("general");
            let cmd = if sub == "stop" {
                "queue_stop"
            } else {
                "queue_start"
            };
            call_control(data_dir, &json!({"cmd": cmd, "queue": q}))
        }
        "limit" => {
            let val = args.first().map(String::as_str).unwrap_or("0");
            let mbps = if val.eq_ignore_ascii_case("off") {
                0.0
            } else {
                val.parse::<f64>().unwrap_or(0.0)
            };
            call_control(
                data_dir,
                &json!({"cmd": "limit", "megabytes_per_second": mbps}),
            )
        }
        _ => {
            println!("{CLI_USAGE}");
            return 0;
        }
    };

    match res {
        Ok(v) => {
            if as_json {
                println!("{}", serde_json::to_string(&v).unwrap_or_default());
            } else {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

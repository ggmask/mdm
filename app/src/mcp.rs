use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::cli::call_control;

const VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const WAIT_MAX: u64 = 1800;

/// Pure-Rust stdio JSON-RPC MCP server for AI agents (`mdm --mcp`).
/// Exposes 13 tools controlling a running MDM instance via its authenticated `127.0.0.1` IPC API.
pub fn run_mcp_server(data_dir: PathBuf) -> i32 {
    let out = Arc::new(Mutex::new(io::stdout()));
    let stdin = io::stdin();
    let mut handles: Vec<std::thread::JoinHandle<()>> = Vec::new();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                send(
                    &out,
                    &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}}),
                );
                continue;
            }
        };
        let dd = data_dir.clone();
        let out_c = out.clone();
        handles.retain(|h| !h.is_finished());
        handles.push(std::thread::spawn(move || {
            if let Some(reply) = handle_message(&dd, msg) {
                send(&out_c, &reply);
            }
        }));
    }

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while handles.iter().any(|h| !h.is_finished()) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    0
}

fn send(out: &Mutex<io::Stdout>, msg: &Value) {
    let mut guard = out.lock().unwrap_or_else(|e| e.into_inner());
    let _ = writeln!(guard, "{msg}");
    let _ = guard.flush();
}

fn handle_message(data_dir: &Path, msg: Value) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    let result = match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "mdm", "title": "Mask Download Manager", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "MDM is a pure-Rust native download manager. Use add_download, list_downloads, wait_for_download, and queue/limit tools to manage downloads."
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tool_definitions()}),
        "resources/list" => json!({"resources": []}),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match dispatch_tool(data_dir, name, &args) {
                Some(Ok(v)) => json!({
                    "content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}],
                    "structuredContent": v,
                    "isError": false,
                }),
                Some(Err(e)) => json!({
                    "content": [{"type": "text", "text": e}],
                    "isError": true,
                }),
                None => {
                    return Some(
                        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": format!("unknown tool: {name}")}}),
                    );
                }
            }
        }
        _ => {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {method}")}}),
            );
        }
    };

    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn dispatch_tool(data_dir: &Path, name: &str, args: &Value) -> Option<Result<Value, String>> {
    let res = match name {
        "add_download" => call_control(
            data_dir,
            &json!({
                "cmd": "add",
                "urls": args.get("urls").cloned().unwrap_or_else(|| json!([])),
                "folder": args.get("folder"),
                "file_name": args.get("file_name"),
                "start": args.get("start"),
            }),
        ),
        "list_downloads" => call_control(
            data_dir,
            &json!({
                "cmd": "list",
                "status": args.get("status"),
                "search": args.get("search"),
                "limit": args.get("limit"),
            }),
        ),
        "get_download" => call_control(data_dir, &json!({"cmd": "get", "id": args.get("id")})),
        "wait_for_download" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let timeout = args
                .get("timeout_seconds")
                .and_then(Value::as_u64)
                .unwrap_or(120)
                .min(WAIT_MAX);
            let started = std::time::Instant::now();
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
                if started.elapsed().as_secs() >= timeout {
                    break Err(format!(
                        "Timed out after {timeout}s waiting for download {id}."
                    ));
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        "pause_downloads" => call_control(
            data_dir,
            &json!({"cmd": "pause", "ids": args.get("ids"), "all": args.get("all")}),
        ),
        "resume_downloads" => call_control(
            data_dir,
            &json!({"cmd": "resume", "ids": args.get("ids"), "all": args.get("all")}),
        ),
        "remove_downloads" => {
            call_control(data_dir, &json!({"cmd": "remove", "ids": args.get("ids")}))
        }
        "get_statistics" => call_control(data_dir, &json!({"cmd": "stats"})),
        "list_queues" => call_control(data_dir, &json!({"cmd": "queues"})),
        "start_queue" => call_control(
            data_dir,
            &json!({"cmd": "queue_start", "queue": args.get("queue")}),
        ),
        "stop_queue" => call_control(
            data_dir,
            &json!({"cmd": "queue_stop", "queue": args.get("queue")}),
        ),
        "set_speed_limit" => call_control(
            data_dir,
            &json!({"cmd": "limit", "megabytes_per_second": args.get("megabytes_per_second")}),
        ),
        "show_mdm" => Ok(
            json!({"ok": true, "message": "MDM desktop window is managed by the running process."}),
        ),
        _ => return None,
    };
    Some(res)
}

fn tool(name: &str, title: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": {"type": "object", "properties": props, "required": required, "additionalProperties": false},
    })
}

fn tool_definitions() -> Vec<Value> {
    vec![
        tool(
            "add_download",
            "Download with MDM",
            "Add HTTP/HTTPS/FTP/magnet downloads to MDM.",
            json!({
                "urls": {"type": "array", "items": {"type": "string"}, "minItems": 1},
                "folder": {"type": "string"},
                "file_name": {"type": "string"},
                "start": {"type": "string", "enum": ["now", "later"]},
            }),
            &["urls"],
        ),
        tool(
            "list_downloads",
            "List downloads",
            "List downloads in MDM.",
            json!({
                "status": {"type": "string", "enum": ["all", "active", "finished", "failed", "paused", "queued", "trash"]},
                "search": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 500},
            }),
            &[],
        ),
        tool(
            "get_download",
            "Get a download",
            "Get status and metadata for one download.",
            json!({"id": {"type": "string"}}),
            &["id"],
        ),
        tool(
            "wait_for_download",
            "Wait for a download",
            "Wait until a download finishes, fails, or pauses.",
            json!({
                "id": {"type": "string"},
                "timeout_seconds": {"type": "integer", "minimum": 1, "maximum": WAIT_MAX},
            }),
            &["id"],
        ),
        tool(
            "pause_downloads",
            "Pause downloads",
            "Pause specific downloads or all active ones.",
            json!({
                "ids": {"type": "array", "items": {"type": "string"}},
                "all": {"type": "boolean"},
            }),
            &[],
        ),
        tool(
            "resume_downloads",
            "Resume downloads",
            "Resume paused/queued downloads or all.",
            json!({
                "ids": {"type": "array", "items": {"type": "string"}},
                "all": {"type": "boolean"},
            }),
            &[],
        ),
        tool(
            "remove_downloads",
            "Remove downloads",
            "Remove downloads from MDM's list.",
            json!({
                "ids": {"type": "array", "items": {"type": "string"}},
            }),
            &["ids"],
        ),
        tool(
            "get_statistics",
            "Download statistics",
            "Get persistent download totals, daily history, top hosts, and categories.",
            json!({}),
            &[],
        ),
        tool(
            "list_queues",
            "List queues",
            "Show MDM queue states and limits.",
            json!({}),
            &[],
        ),
        tool(
            "start_queue",
            "Start a queue",
            "Start a download queue.",
            json!({"queue": {"type": "string"}}),
            &[],
        ),
        tool(
            "stop_queue",
            "Stop a queue",
            "Pause a download queue.",
            json!({"queue": {"type": "string"}}),
            &[],
        ),
        tool(
            "set_speed_limit",
            "Set speed limit",
            "Set global download speed limit in MB/s (0 = unlimited).",
            json!({
                "megabytes_per_second": {"type": "number", "minimum": 0},
            }),
            &["megabytes_per_second"],
        ),
        tool(
            "show_mdm",
            "Show MDM",
            "Check/request focus for the running MDM window.",
            json!({}),
            &[],
        ),
    ]
}

//! An MCP (Model Context Protocol) server for DCS missions: lets an LLM
//! client (Claude Code, Claude Desktop, ...) open a mission repository, read
//! it and edit it with the dcsm editor's operations ([`dcs_api`]).
//!
//! [`Server::handle`] answers one JSON-RPC message, whatever the transport;
//! [`serve_stdio`] runs it over stdin and stdout (one JSON message a line),
//! as `dcsm mcp` does.

mod tools;

use std::io::{BufRead, Write};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use dcs_api::AppState;
use serde_json::{Value, json};

pub use tools::Tool;

/// Protocol versions this server speaks, newest first.
const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// What the client's model is told about the server.
pub const INSTRUCTIONS: &str = "\
Edits DCS World missions kept as dcsm repositories (a folder of Lua files \
in git, one file per group) or .miz files, with the operations of the dcsm \
mission editor.

Workflow: open_mission (a repository folder or a .miz), look around \
(mission_summary, get_group, airbases, unit_types, list_triggers, \
get_settings, list_scripts), edit, then save. Edits stay in memory until \
save; every edit can be undone (undo/redo). A mission opened from a .miz \
must be saved to a folder (save with `to`), which becomes its repository. \
build_miz writes a .miz for DCS; git_commit records the saved state.

Positions are map metres: `east` and `north` (DCS z and x) on the mission's \
map. Tools that take a position also take `lat`/`lon` in degrees instead, \
where the map's coordinate conversion was exported (convert_coordinates \
tells). Headings are degrees clockwise from north; altitudes metres; speeds \
metres per second. Groups are named by their name or their repository file \
(`groups/<side>/<country>/<category>/<name>.lua`). Units and waypoints are \
counted from 0; waypoint 0 is where the group starts.

Unit types are DCS type names (e.g. `F-16C_50`, `SA-11 Buk LN 9A310M1`): \
find them with unit_types. A country only fields the types DCS gives it.";

pub struct Server {
    state: Arc<AppState>,
    tools: Vec<Tool>,
}

impl Server {
    pub fn new(state: Arc<AppState>) -> Server {
        Server {
            state,
            tools: tools::all(),
        }
    }

    pub fn tools(&self) -> &[Tool] {
        &self.tools
    }

    /// The answer to one JSON-RPC message; `None` for notifications.
    pub fn handle(&self, msg: &Value) -> Option<Value> {
        // Responses to requests of ours: we send none.
        let method = msg.get("method").and_then(Value::as_str)?;
        let id = msg.get("id")?.clone();
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = match method {
            "initialize" => Ok(initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({
                "tools": self.tools.iter().map(Tool::describe).collect::<Vec<_>>()
            })),
            "tools/call" => self.call(&params),
            "resources/list" => Ok(json!({ "resources": [] })),
            "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
            "prompts/list" => Ok(json!({ "prompts": [] })),
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        Some(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": message }
            }),
        })
    }

    /// Runs a tool. Its failures are results with `isError` (for the model
    /// to read), not protocol errors.
    fn call(&self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or((-32602, "tools/call without a tool name".to_owned()))?;
        let tool = self
            .tools
            .iter()
            .find(|t| t.name == name)
            .ok_or_else(|| (-32602, format!("unknown tool {name}")))?;
        let args = params
            .get("arguments")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let out = std::panic::catch_unwind(AssertUnwindSafe(|| {
            (tool.run)(&self.state, &tools::Args(&args))
        }));
        let (text, is_error) = match out {
            Ok(Ok(v)) => (tools::text(v), false),
            Ok(Err(e)) => (e, true),
            Err(_) => (format!("{name} failed (internal error)"), true),
        };
        Ok(json!({
            "content": [{ "type": "text", "text": text }],
            "isError": is_error
        }))
    }
}

fn initialize(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = asked
        .filter(|v| PROTOCOL_VERSIONS.contains(v))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "dcsm",
            "title": "dcsm: DCS mission editor",
            "version": env!("CARGO_PKG_VERSION")
        },
        "instructions": INSTRUCTIONS
    })
}

/// Serves MCP over stdin and stdout until stdin closes. Nothing else may
/// write to stdout meanwhile.
pub fn serve_stdio(server: &Server) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let r: Vec<Value> = batch.iter().filter_map(|m| server.handle(m)).collect();
                (!r.is_empty()).then_some(Value::Array(r))
            }
            Ok(msg) => server.handle(&msg),
            Err(e) => Some(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": format!("parse error: {e}") }
            })),
        };
        if let Some(r) = reply {
            serde_json::to_writer(&mut out, &r)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server::new(Arc::new(AppState::new(None)))
    }

    #[test]
    fn protocol() {
        let s = server();
        let init = s
            .handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-03-26", "capabilities": {} } }))
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(
            init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("east")
        );
        // Notifications get no answer.
        assert!(
            s.handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .is_none()
        );
        let list = s
            .handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
            .unwrap();
        assert!(list["result"]["tools"].as_array().unwrap().len() > 40);
        let unknown = s
            .handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "nope" }))
            .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
        // A tool's failure is a result for the model to read.
        let call = s
            .handle(
                &json!({ "jsonrpc": "2.0", "id": "x", "method": "tools/call",
                "params": { "name": "mission_summary", "arguments": {} } }),
            )
            .unwrap();
        assert_eq!(call["id"], "x");
        assert_eq!(call["result"]["isError"], true);
        assert!(
            call["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("no mission is open")
        );
    }
}

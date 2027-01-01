//! An MCP (Model Context Protocol) server for DCS missions: lets an LLM
//! client (Claude Code, Claude Desktop, ...) open a mission repository, read
//! it and edit it with the dcsm editor's operations ([`dcs_api`]).
//!
//! [`Server::handle`] answers one JSON-RPC message, whatever the transport;
//! [`serve_stdio`] runs it over stdin and stdout (one JSON message a line),
//! as `dcsm mcp` does; [`serve_http`] over HTTP on this computer, as the
//! editor does (its open mission is the server's: edits show on its map).

mod drawings;
mod tools;
mod zones;

use std::io::{BufRead, Write};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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

Workflow: open_mission (a repository folder or a .miz) or new_mission, look around \
(mission_summary, get_group, airbases, unit_types, list_drawings, list_zones, list_triggers, \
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
find them with unit_types. A country only fields the types DCS gives it. \
New aircraft carry no weapons: loadout_options and set_loadout. \
Channel presets of player aircraft: radio_channels, set_radio_channels. Attacks: set_attack, with a \
main task that allows them (attack_options, set_group). Convoys: road_route to plan, \
then waypoints with action On Road (waypoint 0 last: the vehicles line up towards waypoint 1).";

/// Instead of the workflow above, when the server runs inside the editor.
pub const LIVE_INSTRUCTIONS: &str = "\
LIVE MODE: this server runs inside the dcsm mission editor, on the mission \
the user has open there; the user watches your edits appear on its map. \
Work on that mission: start with mission_summary. Do not call open_mission \
or new_mission unless the user asks you to work on a different or a new \
mission: they replace the mission in the user's editor.";

/// Told the name of each tool that changed the mission.
type OnEdit = Box<dyn Fn(&str) + Send + Sync>;

pub struct Server {
    state: Arc<AppState>,
    tools: Vec<Tool>,
    /// Called after a tool that changes the mission succeeded, with its name.
    on_edit: Option<OnEdit>,
    /// Runs inside the editor, on the mission the user has open.
    live: bool,
    /// Requests over HTTP are refused.
    paused: AtomicBool,
}

impl Server {
    pub fn new(state: Arc<AppState>) -> Server {
        Server {
            state,
            tools: tools::all(),
            on_edit: None,
            paused: AtomicBool::new(false),
            live: false,
        }
    }

    /// For the server inside the editor: tells the model to work on the
    /// mission open there, and `open_mission` only switches it on request.
    pub fn live(mut self) -> Server {
        self.live = true;
        self.tools = tools::live(self.tools);
        self
    }

    /// Calls `f` with the tool's name after each successful edit.
    pub fn on_edit(mut self, f: impl Fn(&str) + Send + Sync + 'static) -> Server {
        self.on_edit = Some(Box::new(f));
        self
    }

    /// Refuses all requests over HTTP, or answers them again. The port stays
    /// open: clients keep connections, and would wait for an answer forever.
    pub fn pause(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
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
            "initialize" => Ok(initialize(&params, self.live)),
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
        if matches!(out, Ok(Ok(_)))
            && tool.edits
            && let Some(f) = &self.on_edit
        {
            f(name);
        }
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

fn initialize(params: &Value, live: bool) -> Value {
    let instructions = if live {
        format!("{LIVE_INSTRUCTIONS}\n\n{INSTRUCTIONS}")
    } else {
        INSTRUCTIONS.to_owned()
    };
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
        "instructions": instructions
    })
}

/// Serves MCP over HTTP at `addr` (the Streamable HTTP transport, answers
/// as plain JSON) until the process ends. Only for this computer: requests
/// from web pages of other origins are refused.
pub fn serve_http(server: Arc<Server>, addr: &str) -> std::io::Result<()> {
    let http = tiny_http::Server::http(addr).map_err(std::io::Error::other)?;
    for request in http.incoming_requests() {
        let server = server.clone();
        std::thread::spawn(move || answer_http(&server, request));
    }
    Ok(())
}

fn answer_http(server: &Server, mut request: tiny_http::Request) {
    use tiny_http::{Header, Method, Response};
    let header =
        |name: &str, value: &str| Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap();
    let origin = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Origin"))
        .map(|h| h.value.as_str().to_owned());
    // DNS rebinding: a web page must not reach the server.
    let local = |o: &str| {
        ["http://127.0.0.1", "http://localhost", "http://[::1]"]
            .iter()
            .any(|p| o == *p || o.starts_with(&format!("{p}:")))
    };
    let path = request.url().split('?').next().unwrap_or("").to_owned();
    let reply = if origin.as_deref().is_some_and(|o| !local(o)) {
        Response::from_string("forbidden origin").with_status_code(403)
    } else if server.paused.load(Ordering::Relaxed) {
        Response::from_string(
            "MCP is switched off in the dcsm editor: the user can switch it on in the status bar",
        )
        .with_status_code(503)
    } else if path != "/mcp" && path != "/" {
        Response::from_string("not found: the MCP endpoint is /mcp").with_status_code(404)
    } else if *request.method() != Method::Post {
        Response::from_string("POST JSON-RPC messages to this endpoint")
            .with_status_code(405)
            .with_header(header("Allow", "POST"))
    } else {
        let mut body = String::new();
        if std::io::Read::read_to_string(request.as_reader(), &mut body).is_err() {
            Response::from_string("unreadable body").with_status_code(400)
        } else {
            let out = match serde_json::from_str::<Value>(&body) {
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
            match out {
                // Notifications and responses: accepted, nothing to say.
                None => Response::from_string("").with_status_code(202),
                Some(v) => Response::from_string(v.to_string())
                    .with_header(header("Content-Type", "application/json")),
            }
        }
    };
    let _ = request.respond(reply);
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
    fn call(s: &Server, name: &str, args: Value) -> (bool, String) {
        let r = s
            .handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": args } }))
            .unwrap();
        let text = r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        (r["result"]["isError"] != true, text)
    }

    /// A .miz with one group, in a fresh folder.
    fn miz(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("dcs-mcp-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = dcs_miz::Miz::new();
        m.set_entry("theatre", b"Caucasus".to_vec());
        let mission = r#"mission = { coalition = { blue = { name = "blue", country = { [1] = {
            id = 2, name = "USA", vehicle = { group = { [1] = { groupId = 1, name = "Alpha",
            x = 100, y = 100, units = { [1] = { unitId = 1, name = "Alpha-1",
            type = "M-1 Abrams", x = 100, y = 100, heading = 0, skill = "Average" } },
            route = { spans = { [1] = { [1] = { x = 100, y = 100 }, [2] = { x = 100, y = 100 } } }, points = { [1] = { x = 100, y = 100, type = "Turning Point",
            action = "Off Road" } } } } } } } } } } }"#;
        m.set_lua("mission", &dcs_lua::parse_chunk(mission).unwrap());
        let path = dir.join("m.miz");
        m.save(&path).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn waypoint_options() {
        let s = server();
        assert!(call(&s, "open_mission", json!({ "path": miz("options") })).0);
        let (ok, list) = call(&s, "waypoint_options", json!({ "category": "vehicle" }));
        assert!(ok && list.contains("ALARM_STATE") && !list.contains("FLARE_USING"));
        let set = |args: Value| {
            let mut a = json!({ "group": "Alpha", "index": 0, "option": "ROE" });
            a.as_object_mut()
                .unwrap()
                .extend(args.as_object().unwrap().clone());
            call(&s, "set_waypoint_option", a)
        };
        // Numbers may come as text.
        for v in [json!(4), json!("4")] {
            let (ok, text) = set(json!({ "value": v }));
            assert!(ok, "{text}");
            let (_, group) = call(&s, "get_group", json!({ "group": "Alpha" }));
            assert!(group.contains("Weapon hold"), "{group}");
        }
        let (ok, text) = set(json!({ "value": 1 }));
        assert!(!ok && text.contains("4 (Weapon hold)"), "{text}");
        assert!(!set(json!({})).0, "neither value nor remove");
        assert!(set(json!({ "remove": true })).0);
        let (_, group) = call(&s, "get_group", json!({ "group": "Alpha" }));
        assert!(!group.contains("Weapon hold"), "{group}");
    }

    #[test]
    fn attacks() {
        let mission = r#"mission = { theatre = "Caucasus", coalition = {
            blue = { country = { { id = 2, name = "USA", plane = { group = { { name = "Strike",
              groupId = 1, x = 0, y = 0, task = "CAP",
              units = { { name = "S1", unitId = 1, type = "X-Test", x = 0, y = 0 } },
              route = { points = { { x = 0, y = 0, alt = 6000, speed = 200, type = "Turning Point",
                action = "Turning Point" } } } } } } } } },
            red = { country = { { id = 0, name = "Russia", vehicle = { group = { { name = "Tanks",
              groupId = 7, x = 9, y = 9,
              units = { { name = "K1", unitId = 8, type = "T-72B", x = 9, y = 9 } },
              route = { points = { { x = 9, y = 9, alt = 0, speed = 0, type = "Turning Point",
                action = "Off Road" } } } } } } } } } } }"#;
        let top = std::env::temp_dir().join(format!("dcsm-mcp-attack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(top.join("cache")).unwrap();
        let mut m = dcs_miz::Miz::new();
        m.set_lua("mission", &dcs_lua::parse_chunk(mission).unwrap());
        let path = top.join("m.miz");
        m.save(&path).unwrap();
        let s = Server::new(Arc::new(AppState::new(Some(top.join("cache")))));
        assert!(call(&s, "open_mission", json!({ "path": path })).0);
        let attack = |args: Value| {
            let mut a = json!({ "group": "Strike", "index": 0 });
            let more = args.as_object().unwrap().clone();
            a.as_object_mut().unwrap().extend(more);
            call(&s, "set_attack", a)
        };

        let on_tanks = json!({ "kind": "attack_group", "target_group": "Tanks" });
        let (ok, text) = attack(on_tanks.clone());
        assert!(!ok && text.contains("CAS"), "{text}");
        let task = json!({ "group": "Strike", "task": "CAS" });
        assert!(call(&s, "set_group", task).0);
        let own = json!({ "kind": "attack_unit", "target_unit": "S1" });
        assert!(!attack(own).0, "its own side");
        let (ok, text) = attack(on_tanks);
        assert!(ok, "{text}");
        // After the task DCS adds for CAS. What is not given stays.
        let (ok, text) = attack(json!({ "entry": 1, "weapon": "bombs", "passes": 2 }));
        assert!(ok, "{text}");
        let (ok, text) = attack(json!({ "entry": 1, "direction": 90 }));
        assert!(ok, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        let a = &v["group"]["route"][0]["attacks"][0];
        assert_eq!(
            (&a["target_group"], &a["weapon"], &a["passes"]),
            (&json!(7), &json!("bombs"), &json!(2)),
            "{a}"
        );
        assert!(!attack(json!({ "entry": 0, "remove": true })).0);
        assert!(attack(json!({ "entry": 1, "remove": true })).0);
        let zone = json!({ "kind": "engage_in_zone", "east": 5, "north": 5, "targets": ["Tanks"] });
        assert!(attack(zone).0);
        let guns = json!({ "group": "Tanks", "index": 0, "kind": "fire_at_point", "east": 1,
                           "north": 2, "rounds": 5 });
        assert!(call(&s, "set_attack", guns).0);
        let (ok, text) = call(&s, "attack_options", json!({ "group": "Tanks" }));
        assert!(
            ok && text.contains("fire_at_point") && !text.contains("bombing"),
            "{text}"
        );
        // Waypoint types are for aircraft; a landing needs a last waypoint.
        let way = |group: &str, more: Value| {
            let mut a = json!({ "group": group, "index": 0 });
            let more = more.as_object().unwrap().clone();
            a.as_object_mut().unwrap().extend(more);
            call(&s, "set_waypoint", a)
        };
        let (ok, text) = way("Strike", json!({ "type": "fly_over", "speed": 150 }));
        assert!(ok && text.contains("Fly Over Point"), "{text}");
        assert!(!way("Tanks", json!({ "type": "fly_over" })).0);
        assert!(!way("Strike", json!({ "airbase": "Batumi" })).0);
        assert!(!way("Strike", json!({ "type": "landing" })).0);
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn http_can_be_paused() {
        use std::io::{Read, Write};
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let addr = format!("127.0.0.1:{port}");
        let server = Arc::new(Server::new(Arc::new(AppState::new(None))));
        let (s, at) = (server.clone(), addr.clone());
        std::thread::spawn(move || serve_http(s, &at));
        let mut c = (0..100)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                std::net::TcpStream::connect(&addr).ok()
            })
            .unwrap();
        c.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        // One connection throughout, as clients keep theirs.
        let mut ping = || {
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
            write!(
                c,
                "POST /mcp HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            let mut buf = [0; 2000];
            let n = c.read(&mut buf).unwrap();
            String::from_utf8_lossy(&buf[..n])[9..12].to_owned()
        };
        assert_eq!(ping(), "200");
        server.pause(true);
        assert_eq!(ping(), "503");
        server.pause(false);
        assert_eq!(ping(), "200");
    }

    #[test]
    fn radio_channels() {
        let top = std::env::temp_dir().join(format!("dcsm-mcp-radio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(top.join("cache")).unwrap();
        let mut m = dcs_miz::Miz::new();
        // No DCS file knows this type: only the mission's channels count.
        let mission = r#"mission = { theatre = "Caucasus", coalition = { blue = { country = { {
            id = 2, name = "USA", plane = { group = { { name = "Pair", groupId = 1, x = 0, y = 0,
              frequency = 251, modulation = 0,
              units = {
                { name = "P1", unitId = 1, type = "X-Test", x = 0, y = 0, skill = "Client",
                  Radio = { { channels = { 251, 252 }, modulations = { 0, 0 }, channelsNames = {} } } },
                { name = "P2", unitId = 2, type = "X-Test", x = 0, y = 0, skill = "Client" },
                { name = "P3", unitId = 3, type = "X-Test", x = 0, y = 0, skill = "High" } },
              route = { points = { { x = 0, y = 0, alt = 6000, speed = 200, type = "Turning Point",
                action = "Turning Point" } } } } } } } } } } }"#;
        m.set_lua("mission", &dcs_lua::parse_chunk(mission).unwrap());
        let path = top.join("m.miz");
        m.save(&path).unwrap();
        let s = Server::new(Arc::new(AppState::new(Some(top.join("cache")))));
        assert!(call(&s, "open_mission", json!({ "path": path })).0);
        let get = |unit: usize| {
            let (ok, text) = call(
                &s,
                "radio_channels",
                json!({ "group": "Pair", "unit": unit }),
            );
            assert!(ok, "{text}");
            serde_json::from_str::<Value>(&text).unwrap()
        };
        let set = |v: Value| {
            let mut a = json!({ "group": "Pair" });
            a.as_object_mut()
                .unwrap()
                .extend(v.as_object().unwrap().clone());
            call(&s, "set_radio_channels", a)
        };
        let v = get(0);
        assert_eq!((&v["known"], &v["set"]), (&json!(false), &json!(true)));
        assert_eq!(get(1)["set"], json!(false));
        // Without `unit`: all players, not the AI.
        let change = json!({ "channels": [{ "radio": 0, "channel": 1, "frequency": 260.5 }] });
        let (ok, text) = set(change);
        assert!(ok, "{text}");
        for unit in 0..2 {
            let v = get(unit);
            assert_eq!(v["radios"][0]["channels"][1]["frequency"], json!(260.5));
            assert_eq!(v["set"], json!(true));
        }
        assert!(!call(&s, "radio_channels", json!({ "group": "Pair", "unit": 2 })).0);
        assert!(!set(json!({})).0);
        assert!(!set(json!({ "channels": [{ "radio": 1, "channel": 0, "frequency": 260 }] })).0);
        assert!(set(json!({ "unit": 1, "reset": true })).0);
        assert_eq!(get(1)["set"], json!(false));
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn orbits_and_loadouts() {
        let top = std::env::temp_dir().join(format!("dcsm-mcp-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(top.join("cache")).unwrap();
        std::fs::write(
            top.join("cache/weapons.lua"),
            r#"weapons = { types = { ["X-Test"] = { data = { empty = 9000, max = 9100, fuel = 3000 },
                 pylons = { { number = 1, stores = { { id = "{A}" }, { id = "{B}" } } } } } },
               stores = { ["{A}"] = { name = "AIM-1", weight = 90 }, ["{B}"] = { name = "Bomb", weight = 500 } } }"#,
        )
        .unwrap();
        let mut m = dcs_miz::Miz::new();
        let mission = r#"mission = { theatre = "Caucasus", coalition = { blue = { country = { {
            id = 2, name = "USA", plane = { group = { { name = "Tanker", groupId = 1, x = 0, y = 0,
              units = { { name = "T1", unitId = 1, type = "X-Test", x = 0, y = 0, skill = "High",
                payload = { fuel = 1000, chaff = 0, flare = 0, gun = 0, pylons = {} } } },
              route = { points = { { x = 0, y = 0, alt = 6000, speed = 200, type = "Turning Point",
                action = "Turning Point" } } } } } } } } } } }"#;
        m.set_lua("mission", &dcs_lua::parse_chunk(mission).unwrap());
        let path = top.join("m.miz");
        m.save(&path).unwrap();
        let s = Server::new(Arc::new(AppState::new(Some(top.join("cache")))));
        assert!(call(&s, "open_mission", json!({ "path": path })).0);

        let orbit = |args: Value| {
            let mut a = json!({ "group": "Tanker", "index": 0 });
            let more = args.as_object().unwrap().clone();
            a.as_object_mut().unwrap().extend(more);
            call(&s, "set_orbit", a)
        };
        let (ok, text) = orbit(json!({ "pattern": "Race-Track" }));
        assert!(!ok && text.contains("next waypoint"), "{text}");
        assert!(orbit(json!({ "pattern": "Anchored", "hot_leg": 90, "duration": 600 })).0);
        // What is not given stays.
        let (ok, text) = orbit(json!({ "altitude": 5000, "duration": 0 }));
        assert!(ok, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        let o = &v["group"]["route"][0]["orbit"];
        assert_eq!(
            (&o["pattern"], &o["altitude"]),
            (&json!("Anchored"), &json!(5000))
        );
        assert!(
            o["duration"].is_null() && o["flown_speed"] == json!(200),
            "{o}"
        );
        assert!(orbit(json!({ "remove": true })).0);
        assert!(!orbit(json!({ "remove": true })).0);

        let (ok, text) = call(
            &s,
            "loadout_options",
            json!({ "type": "X-Test", "search": "aim" }),
        );
        assert!(
            ok && text.contains("AIM-1") && !text.contains("Bomb"),
            "{text}"
        );
        let set = |v: Value| call(&s, "set_loadout", json!({ "group": "Tanker", "pylons": v }));
        let (ok, text) = set(json!({ "1": "aim-1" }));
        assert!(ok, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v["group"]["units"][0]["payload"]["pylons"]["1"],
            json!("{A}")
        );
        assert_eq!(v["weight"]["total"], json!(10_090));
        assert!(!set(json!({ "1": "AIM-9" })).0);
        assert!(!set(json!({ "2": "{A}" })).0);
        let (ok, text) = set(json!({ "1": null }));
        assert!(ok && !text.contains("{A}"), "{text}");
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn trigger_zones() {
        let top = std::env::temp_dir().join(format!("dcsm-mcp-zone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let theatre = top.join("cache/Caucasus");
        std::fs::create_dir_all(&theatre).unwrap();
        std::fs::write(
            theatre.join("airbases.lua"),
            "airbases = { { id = 5, category = 0, name = \"A\", x = 1, y = 0, z = 2 } }\n",
        )
        .unwrap();
        let s = Server::new(Arc::new(AppState::new(Some(top.join("cache")))));
        let (ok, text) = call(
            &s,
            "new_mission",
            json!({ "name": "Z", "folder": top, "map": "Caucasus" }),
        );
        assert!(ok, "{text}");
        let run = |tool: &str, args: Value| {
            let (ok, text) = call(&s, tool, args);
            assert!(ok, "{tool}: {text}");
            serde_json::from_str::<Value>(&text).unwrap()
        };
        let v = run(
            "add_zones",
            json!({ "zones": [
                { "name": "LZ", "east": 10, "north": 20, "radius": 500, "color": "#ff000040", "properties": { "side": "red" } },
                { "name": "ADIZ", "points": [{ "east": 0, "north": 0 }, { "east": 100, "north": 0 },
                                             { "east": 100, "north": 100 }, { "east": 0, "north": 100 }] },
            ] }),
        );
        assert_eq!(v["zones"][0]["color"], "#ff000040");
        assert_eq!(v["zones"][1]["east"], 50);
        run(
            "update_zone",
            json!({ "zone": "ADIZ", "name": "Border", "east": 150, "north": 50 }),
        );
        let z = run("list_zones", json!({ "name": "Border" }));
        assert_eq!(z["points"][0], json!({ "east": 100, "north": 0 }));
        for (tool, args, why) in [
            (
                "add_zones",
                json!({ "zones": [{ "radius": 5 }] }),
                "position",
            ),
            (
                "update_zone",
                json!({ "zone": "LZ", "unit": "X" }),
                "no unit",
            ),
            ("delete_zones", json!({ "names": ["ADIZ"] }), "no zone ADIZ"),
        ] {
            let (ok, text) = call(&s, tool, args);
            assert!(!ok && text.contains(why), "{text}");
        }
        // Not while a trigger uses it.
        let id = z["id"].clone();
        run(
            "add_trigger",
            json!({ "rule": { "comment": "Violated", "predicate": "triggerOnce", "eventlist": "",
                "rules": [{ "predicate": "c_part_of_coalition_in_zone", "coalitionlist": "blue", "unitType": "AIRPLANE", "zone": id }],
                "actions": [] } }),
        );
        let z = run("list_zones", json!({ "name": "Border" }));
        assert_eq!(z["triggers"], json!(["Violated"]));
        let (ok, text) = call(&s, "delete_zones", json!({ "names": ["Border"] }));
        assert!(!ok && text.contains("Violated"), "{text}");
        run("delete_zones", json!({ "names": ["LZ"] }));
        run("undo", json!({}));
        assert_eq!(
            run("list_zones", json!({}))["zones"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn roads_and_convoys() {
        use dcs_terrain::features::{Line, LineKind};
        let top = std::env::temp_dir().join(format!("dcsm-mcp-roads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        // North along x = 0..9000 at z (east) 50, then a turn east.
        let road = Line {
            kind: LineKind::Road,
            minor: false,
            points: vec![(0.0, 50.0), (9000.0, 50.0), (9000.0, 4050.0)],
        };
        dcs_terrain::cache::Cache::new(&top)
            .store_lines("Caucasus", &[road])
            .unwrap();
        let s = Server::new(Arc::new(AppState::new(Some(top.clone()))));
        let m = miz("roads");
        assert!(call(&s, "open_mission", json!({ "path": m })).0);
        let run = |tool: &str, args: Value| {
            let (ok, text) = call(&s, tool, args);
            assert!(ok, "{tool}: {text}");
            serde_json::from_str::<Value>(&text).unwrap()
        };
        let v = run("nearest_road", json!({ "east": 100, "north": 100 }));
        assert_eq!(v["east"], 50);
        assert_eq!((&v["distance"], &v["heading"]), (&json!(50), &json!(0)));
        let (ok, text) = call(
            &s,
            "nearest_road",
            json!({ "east": 0, "north": 0, "kind": "railway" }),
        );
        assert!(!ok, "{text}");
        let v = run(
            "roads_near",
            json!({ "east": 50, "north": 1000, "radius": 500 }),
        );
        assert_eq!(v["lines"][0]["length"], 1000);
        let v = run(
            "road_route",
            json!({ "from": { "east": 100, "north": 1000 }, "to": { "east": 1050, "north": 9000 } }),
        );
        assert_eq!(v["length"], 9000);
        assert_eq!(v["points"], json!([[50, 1000], [50, 9000], [1050, 9000]]));
        // A convoy: both waypoints go onto the road.
        run(
            "set_waypoint",
            json!({ "group": "Alpha", "index": 0, "action": "On Road" }),
        );
        run(
            "add_waypoint",
            json!({ "group": "Alpha", "index": 1, "east": 1050, "north": 9100, "action": "On Road" }),
        );
        let g = run("get_group", json!({ "group": "Alpha" }));
        for (i, at) in [(0, [50, 100]), (1, [1050, 9000])] {
            let w = &g["route"][i];
            assert_eq!(w["action"], "On Road");
            assert_eq!([&w["east"], &w["north"]], [&json!(at[0]), &json!(at[1])]);
        }
        // More vehicles line up behind the first, facing north to waypoint 1.
        run("add_unit", json!({ "group": "Alpha" }));
        run("add_unit", json!({ "group": "Alpha" }));
        run(
            "line_up_on_road",
            json!({ "group": "Alpha", "spacing": 40 }),
        );
        let g = run("get_group", json!({ "group": "Alpha" }));
        assert_eq!(g["id"], 1);
        for (i, north) in [(0, 100), (1, 60), (2, 20)] {
            let u = &g["units"][i];
            assert_eq!((&u["east"], &u["north"]), (&json!(50), &json!(north)));
            assert_eq!(u["heading"], 0);
        }
        // From a start off road, in one step; the road ends at 0.
        run(
            "set_waypoint",
            json!({ "group": "Alpha", "index": 0, "action": "Off Road" }),
        );
        let v = run(
            "set_waypoint",
            json!({ "group": "Alpha", "index": 0, "action": "On Road", "east": 0, "north": 30 }),
        );
        assert!(
            v["warning"].as_str().unwrap().contains("last 1 vehicles"),
            "{v}"
        );
        let g = run("get_group", json!({ "group": "Alpha" }));
        assert_eq!(g["units"][1]["north"], 10);
        assert_eq!(g["units"][2]["north"], -10);
        assert_eq!(g["route"][0]["north"], 30);
        // The old path of the leg is gone, for DCS to find the one by road.
        let to = top.join("repo");
        run("save", json!({ "to": to }));
        let lua = std::fs::read_to_string(to.join("groups/blue/USA/vehicle/Alpha.lua")).unwrap();
        assert!(lua.contains("spans = {},"), "{lua}");
        let (ok, _) = call(
            &s,
            "set_waypoint",
            json!({ "group": "Alpha", "index": 1, "action": "By Road" }),
        );
        assert!(!ok);
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn draws_on_the_map() {
        let top = std::env::temp_dir().join(format!("dcsm-mcp-draw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let theatre = top.join("cache/Caucasus");
        std::fs::create_dir_all(&theatre).unwrap();
        std::fs::write(
            theatre.join("airbases.lua"),
            "airbases = { { id = 5, category = 0, name = \"A\", x = 1, y = 0, z = 2 } }\n",
        )
        .unwrap();
        let s = Server::new(Arc::new(AppState::new(Some(top.join("cache")))));
        let (ok, text) = call(
            &s,
            "new_mission",
            json!({ "name": "D", "folder": top, "map": "Caucasus" }),
        );
        assert!(ok, "{text}");
        let run = |tool: &str, args: Value| {
            let (ok, text) = call(&s, tool, args);
            assert!(ok, "{tool}: {text}");
            serde_json::from_str::<Value>(&text).unwrap()
        };
        let v = run(
            "add_drawings",
            json!({ "drawings": [
                { "kind": "polygon", "name": "Zone", "layer": "Blue", "fill": "#0000ff40",
                  "points": [{ "east": 100, "north": 200 }, { "east": 300, "north": 200 }, { "east": 300, "north": 500 }] },
                { "kind": "arrow", "east": 0, "north": 0, "length": 800, "heading": 0 },
                { "kind": "text", "text": "Base", "east": 5, "north": 6, "color": "#FF0000" },
            ] }),
        );
        assert_eq!(v["drawings"][1]["name"], "Polygon-1");
        assert_eq!(v["drawings"][2]["color"], "#ff0000ff");
        let zone = run("list_drawings", json!({ "name": "Zone" }));
        // Closed, in map metres.
        assert_eq!(zone["corners"], 4);
        assert_eq!(zone["points"][2], json!({ "east": 300, "north": 500 }));
        let arrow = run("list_drawings", json!({ "name": "Polygon-1" }));
        assert_eq!(arrow["heading"], 0);
        // To another layer, renamed and moved, in one edit.
        let v = run(
            "update_drawing",
            json!({ "drawing": "Zone", "layer": "Common", "name": "Area", "east": 0, "north": 0 }),
        );
        assert_eq!(v["drawings"].as_array().unwrap().len(), 1);
        let area = run("list_drawings", json!({ "name": "Area" }));
        assert_eq!(
            (&area["layer"], &area["points"][1]["east"]),
            (&json!("Common"), &json!(200))
        );
        for (tool, args, why) in [
            (
                "update_drawing",
                json!({ "drawing": "Area", "radius": 5 }),
                "no `radius`",
            ),
            (
                "add_drawings",
                json!({ "drawings": [{ "kind": "line" }] }),
                "needs `points`",
            ),
            (
                "add_drawings",
                json!({ "drawings": [{ "kind": "circle", "east": 0, "north": 0 }] }),
                "radius",
            ),
            (
                "delete_drawings",
                json!({ "names": ["Zone"] }),
                "no drawing Zone",
            ),
        ] {
            let (ok, text) = call(&s, tool, args);
            assert!(!ok && text.contains(why), "{text}");
        }
        run("delete_drawings", json!({ "names": ["Polygon-1", "Area"] }));
        run("undo", json!({}));
        run("undo", json!({}));
        let all = run("list_drawings", json!({}));
        assert_eq!(all["drawings"].as_array().unwrap().len(), 3);
        assert_eq!(all["drawings"][0]["layer"], "Blue");
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn maps_to_read() {
        let top = std::env::temp_dir().join(format!("dcsm-mcp-maps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        // Two installed maps without files, one of them with an overview.
        for m in ["Aland", "Bland"] {
            let dir = top.join("dcs/Mods/terrains").join(m);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("entry.lua"), format!("['id'] = \"{m}\",\n")).unwrap();
        }
        let grids = top.join("cache/Bland/grids");
        std::fs::create_dir_all(&grids).unwrap();
        std::fs::write(grids.join("overview.grid"), "damaged").unwrap();
        let state = Arc::new(AppState::new(Some(top.join("cache"))));
        let (tx, told) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        state.on_map_read(move |v| tx.lock().unwrap().send(v.running).unwrap());
        let s = Server::new(state).on_edit(|t| panic!("{t} is no edit of the mission"));
        let dcs = top.join("dcs");
        let (ok, text) = call(&s, "map_status", json!({ "dcs": dcs }));
        assert!(ok && !text.contains("last_read"), "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["maps"], json!({ "Aland": "unread", "Bland": "unread" }));

        let read = |map: &str| call(&s, "read_map", json!({ "map": map, "dcs": dcs }));
        let (ok, text) = read("Cland");
        assert!(!ok && text.contains("installed: Aland, Bland"), "{text}");
        assert!(told.try_recv().is_err(), "nothing started");
        // Fails while reading; the next one can start all the same.
        for map in ["Aland", "Bland", "Bland"] {
            let (ok, text) = read(map);
            assert!(!ok && text.contains(&format!("reading {map}")), "{text}");
            let told: Vec<bool> = told.try_iter().collect();
            let (last, steps) = told.split_last().unwrap();
            assert!(!last && !steps.is_empty() && steps.iter().all(|&s| s));
        }
        let (_, text) = call(&s, "map_status", json!({ "dcs": dcs }));
        assert!(text.contains("last_read"), "{text}");
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn makes_new_missions() {
        let top = std::env::temp_dir().join(format!("dcsm-mcp-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let map = top.join("cache").join("Test");
        std::fs::create_dir_all(&map).unwrap();
        std::fs::write(
            map.join("airbases.lua"),
            "airbases = { { id = 5, category = 0, name = \"A\", x = 1, y = 0, z = 2 } }\n",
        )
        .unwrap();
        let state = || Arc::new(AppState::new(Some(top.join("cache"))));
        let args = |name: &str| json!({ "name": name, "folder": top, "map": "Test" });
        let with = |name: &str, key: &str, value: Value| {
            let mut a = args(name);
            a[key] = value;
            a
        };
        let s = Server::new(state());
        let (ok, text) = call(&s, "new_mission", args("One"));
        assert!(ok && text.contains("Test"), "{text}");
        assert!(top.join("One").join(".git").is_dir());
        let (ok, text) = call(&s, "new_mission", args("One"));
        assert!(!ok && text.contains("exists already"), "{text}");
        let (ok, text) = call(&s, "new_mission", with("Two", "map", json!("Nowhere")));
        assert!(!ok && text.contains("maps with data: Test"), "{text}");
        let (ok, text) = call(&s, "new_mission", with("Two", "folder", json!("here")));
        assert!(!ok && text.contains("absolute"), "{text}");
        // Unsaved edits are not dropped.
        let (ok, text) = call(
            &s,
            "set_settings",
            json!({ "texts": { "sortie": "Changed" } }),
        );
        assert!(ok, "{text}");
        let (ok, text) = call(&s, "new_mission", args("Two"));
        assert!(!ok && text.contains("unsaved"), "{text}");
        assert!(!top.join("Two").exists());
        assert!(call(&s, "new_mission", with("Two", "discard", json!(true))).0);

        // In the editor, the user's mission stays unless they ask.
        let s = Server::new(state()).live();
        assert!(call(&s, "new_mission", args("Three")).0, "none open yet");
        let (ok, text) = call(&s, "new_mission", args("Four"));
        assert!(!ok && text.contains("open in the editor"), "{text}");
        assert!(!top.join("Four").exists());
        assert!(call(&s, "new_mission", with("Four", "user_asked", json!(true))).0);
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn live_server_keeps_the_users_mission() {
        let (a, b) = (miz("live-a"), miz("live-b"));
        let s = server().live();
        let init = s
            .handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }))
            .unwrap();
        assert!(
            init["result"]["instructions"]
                .as_str()
                .unwrap()
                .starts_with("LIVE MODE")
        );
        // Nothing open in the editor yet: opening is fine.
        assert!(call(&s, "open_mission", json!({ "path": a })).0);
        // The user's mission is open: switching needs the user's request.
        let (ok, text) = call(&s, "open_mission", json!({ "path": b }));
        assert!(!ok && text.contains("open in the editor"), "{text}");
        let (ok, text) = call(&s, "open_mission", json!({ "path": b, "user_asked": true }));
        assert!(ok, "{text}");
        // The standalone server opens without asking.
        let s = server();
        assert!(call(&s, "open_mission", json!({ "path": a })).0);
        assert!(call(&s, "open_mission", json!({ "path": b })).0);
    }
}

//! Minimal i3 IPC client (no extra crates): commands, workspaces, tree, events.

use serde::Deserialize;
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

const MAGIC: &[u8] = b"i3-ipc";

pub const RUN_COMMAND: u32 = 0;
pub const GET_WORKSPACES: u32 = 1;
pub const SUBSCRIBE: u32 = 2;
pub const GET_TREE: u32 = 4;
pub const GET_CONFIG: u32 = 9;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Workspace {
    pub num: i32,
    pub name: String,
    pub visible: bool,
    pub focused: bool,
    pub urgent: bool,
    pub output: String,
    /// Where windows go (the output minus docks such as the bar).
    #[serde(default)]
    pub rect: WsRect,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
pub struct WsRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub struct I3 {
    stream: UnixStream,
}

fn socket_path() -> io::Result<String> {
    if let Ok(p) = std::env::var("I3SOCK") {
        return Ok(p);
    }
    let out = std::process::Command::new("i3").arg("--get-socketpath").output()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "i3 socket not found"));
    }
    Ok(s)
}

impl I3 {
    pub fn connect() -> io::Result<I3> {
        Ok(I3 { stream: UnixStream::connect(socket_path()?)? })
    }

    fn send(&mut self, kind: u32, payload: &[u8]) -> io::Result<()> {
        let mut buf = Vec::with_capacity(14 + payload.len());
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
        buf.extend_from_slice(&kind.to_ne_bytes());
        buf.extend_from_slice(payload);
        self.stream.write_all(&buf)
    }

    /// Read one message; returns (type, json). Event types have the high bit set.
    pub fn recv(&mut self) -> io::Result<(u32, Value)> {
        let mut head = [0u8; 14];
        self.stream.read_exact(&mut head)?;
        if &head[..6] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad i3 magic"));
        }
        let len = u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize;
        let kind = u32::from_ne_bytes(head[10..14].try_into().unwrap());
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body)?;
        let v = serde_json::from_slice(&body).unwrap_or(Value::Null);
        Ok((kind, v))
    }

    fn request(&mut self, kind: u32, payload: &str) -> io::Result<Value> {
        self.send(kind, payload.as_bytes())?;
        loop {
            let (k, v) = self.recv()?;
            if k == kind {
                return Ok(v);
            }
        }
    }

    pub fn command(&mut self, cmd: &str) -> io::Result<Value> {
        self.request(RUN_COMMAND, cmd)
    }

    pub fn workspaces(&mut self) -> io::Result<Vec<Workspace>> {
        let v = self.request(GET_WORKSPACES, "")?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub fn tree(&mut self) -> io::Result<Value> {
        self.request(GET_TREE, "")
    }

    /// The config i3 is running right now (as it was last loaded or reloaded).
    pub fn config(&mut self) -> io::Result<String> {
        let v = self.request(GET_CONFIG, "")?;
        v.get("config").and_then(Value::as_str).map(str::to_string).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no config in reply"))
    }

    /// Subscribe this connection to events, e.g. `["workspace", "window"]`.
    /// Afterwards call [`I3::recv`] in a loop.
    pub fn subscribe(&mut self, events: &[&str]) -> io::Result<bool> {
        let payload = serde_json::to_string(events).unwrap();
        let v = self.request(SUBSCRIBE, &payload)?;
        Ok(v.get("success").and_then(Value::as_bool).unwrap_or(false))
    }
}

/// True if any *visible* workspace currently holds a window (tiled or floating).
pub fn visible_workspace_has_windows(tree: &Value, visible: &[String]) -> bool {
    fn find_ws<'a>(n: &'a Value, out: &mut Vec<&'a Value>) {
        if n.get("type").and_then(Value::as_str) == Some("workspace") {
            out.push(n);
            return;
        }
        for key in ["nodes", "floating_nodes"] {
            if let Some(arr) = n.get(key).and_then(Value::as_array) {
                for c in arr {
                    find_ws(c, out);
                }
            }
        }
    }
    fn has_window(n: &Value) -> bool {
        if n.get("window").map(|w| !w.is_null()).unwrap_or(false) {
            return true;
        }
        ["nodes", "floating_nodes"].iter().any(|k| {
            n.get(*k)
                .and_then(Value::as_array)
                .map(|a| a.iter().any(has_window))
                .unwrap_or(false)
        })
    }
    let mut ws = Vec::new();
    find_ws(tree, &mut ws);
    ws.into_iter()
        .filter(|w| {
            let name = w.get("name").and_then(Value::as_str).unwrap_or("");
            visible.iter().any(|v| v == name)
        })
        .any(has_window)
}

/// A window (leaf container) as shown in the bar's taskbar.
#[derive(Debug, Clone, PartialEq)]
pub struct WinInfo {
    pub id: i64,
    /// The X window id (i3's `window`).
    pub xid: u32,
    pub class: String,
    pub title: String,
    pub focused: bool,
    pub urgent: bool,
}

/// Windows (tiled + floating) on the workspace called `ws`, in tree order.
pub fn windows_on_workspace(tree: &Value, ws: &str) -> Vec<WinInfo> {
    fn find<'a>(n: &'a Value, ws: &str) -> Option<&'a Value> {
        if n.get("type").and_then(Value::as_str) == Some("workspace") && n.get("name").and_then(Value::as_str) == Some(ws) {
            return Some(n);
        }
        for key in ["nodes", "floating_nodes"] {
            for c in n.get(key).and_then(Value::as_array).into_iter().flatten() {
                if let Some(f) = find(c, ws) {
                    return Some(f);
                }
            }
        }
        None
    }
    fn collect(n: &Value, out: &mut Vec<WinInfo>) {
        if n.get("window").map(|w| !w.is_null()).unwrap_or(false) {
            let props = n.get("window_properties");
            let get = |k: &str| props.and_then(|p| p.get(k)).and_then(Value::as_str).unwrap_or("").to_string();
            out.push(WinInfo {
                id: n.get("id").and_then(Value::as_i64).unwrap_or(0),
                xid: n.get("window").and_then(Value::as_u64).unwrap_or(0) as u32,
                class: get("class"),
                title: n.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                focused: n.get("focused").and_then(Value::as_bool).unwrap_or(false),
                urgent: n.get("urgent").and_then(Value::as_bool).unwrap_or(false),
            });
        }
        for key in ["nodes", "floating_nodes"] {
            for c in n.get(key).and_then(Value::as_array).into_iter().flatten() {
                collect(c, out);
            }
        }
    }
    let mut out = vec![];
    if let Some(w) = find(tree, ws) {
        collect(w, &mut out);
    }
    out
}

/// Every window with its workspace, most recently focused first (follows i3's `focus`
/// order at each level, so the window you were just in comes second).
pub fn windows_mru(tree: &Value) -> Vec<(WinInfo, String)> {
    fn walk(n: &Value, ws: &str, out: &mut Vec<(WinInfo, String)>) {
        let ws = if n.get("type").and_then(Value::as_str) == Some("workspace") { n.get("name").and_then(Value::as_str).unwrap_or("") } else { ws };
        if ws.starts_with("__") || n.get("type").and_then(Value::as_str) == Some("dockarea") {
            return; // i3's scratchpad, and docks (the bar)
        }
        let class = n.get("window_properties").and_then(|p| p.get("class")).and_then(Value::as_str).unwrap_or("");
        // outside a workspace = a dock; the bar never counts as a window (dusk's popups aren't
        // managed by i3 at all, so they never get here; Dusk Settings is a normal window)
        if n.get("window").map(|w| !w.is_null()).unwrap_or(false) && !ws.is_empty() && class != "dusk-bar" {
            let props = n.get("window_properties");
            let get = |k: &str| props.and_then(|p| p.get(k)).and_then(Value::as_str).unwrap_or("").to_string();
            out.push((
                WinInfo {
                    id: n.get("id").and_then(Value::as_i64).unwrap_or(0),
                    xid: n.get("window").and_then(Value::as_u64).unwrap_or(0) as u32,
                    class: get("class"),
                    title: n.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                    focused: n.get("focused").and_then(Value::as_bool).unwrap_or(false),
                    urgent: n.get("urgent").and_then(Value::as_bool).unwrap_or(false),
                },
                ws.to_string(),
            ));
        }
        let kids: Vec<&Value> = ["nodes", "floating_nodes"].iter().flat_map(|k| n.get(*k).and_then(Value::as_array).into_iter().flatten()).collect();
        let order: Vec<i64> = n.get("focus").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
        let id = |c: &Value| c.get("id").and_then(Value::as_i64).unwrap_or(0);
        for f in &order {
            if let Some(c) = kids.iter().find(|c| id(c) == *f) {
                walk(c, ws, out);
            }
        }
        for c in kids.iter().filter(|c| !order.contains(&id(c))) {
            walk(c, ws, out);
        }
    }
    let mut out = vec![];
    walk(tree, "", &mut out);
    out
}

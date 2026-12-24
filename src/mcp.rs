//! MCP server over standard input and output. It works without a window: the toolbox runs here and
//! the viewer only opens when a tool needs it.
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Write},
    os::windows::io::FromRawHandle,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use windows::{
    Win32::{
        Foundation::{
            HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HWND, LPARAM, LRESULT, SetHandleInformation,
            WPARAM,
        },
        System::{
            Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle},
            LibraryLoader::GetModuleHandleW,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassExW,
            WINDOW_EX_STYLE, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSEXW, WS_POPUP,
        },
    },
    core::w,
};

use crate::tools::{self, Context, Effect, Reply};

pub(crate) mod viewer;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const GUIDE_URI: &str = "kgen://guide/";
/// Lets the client know that a long task is still alive.
const HEARTBEAT: Duration = Duration::from_secs(4);
const INSTRUCTIONS: &str = "KGen View: a toolbox for pictures, PDF, AI models and files on this computer, plus full control of its viewer.

- Everything except the viewer_* tools works without opening any window. Prefer them to do work; use viewer_* when the user wants to see something or to act on what they have open.
- To create a PDF (report, proposal, catalogue, invoice, letter, portfolio...) read pdf_guide first: topics 'overview' and 'design', then the one you need. Create it with pdf_create, look at the pages it returns and correct them before finishing.
- Paths are absolute. Existing files are never replaced unless you use 'overwrite'.
- Look at pictures with image_view and image_sheet, and at PDF pages with pdf_render.
- viewer_command runs any command of the menus; its list is in viewer_status with commands: true.";

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

struct Server {
    output: Mutex<File>,
    /// Calls in progress, to be able to cancel them.
    calls: Mutex<HashMap<String, Arc<AtomicBool>>>,
    viewer: viewer::Viewer,
}

/// Keeps the handles of the protocol away from the rest of the program. Child processes and any
/// stray output go to NUL, so they cannot break the conversation or keep the pipe open.
fn take_streams() -> Result<(File, File), String> {
    let take = |which| -> Result<File, String> {
        let handle: HANDLE = unsafe { GetStdHandle(which) }.map_err(|error| error.to_string())?;
        if handle.is_invalid() || handle.0.is_null() {
            return Err("The MCP server needs standard input and output.".into());
        }
        unsafe {
            let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            // The process owns this handle and nothing else uses it from now on.
            Ok(File::from_raw_handle(handle.0))
        }
    };
    let (input, output) = (take(STD_INPUT_HANDLE)?, take(STD_OUTPUT_HANDLE)?);
    for (which, write) in [(STD_INPUT_HANDLE, false), (STD_OUTPUT_HANDLE, true)] {
        let nothing = std::fs::OpenOptions::new()
            .read(!write)
            .write(write)
            .open("NUL")
            .map_err(|error| error.to_string())?;
        let handle = std::os::windows::io::IntoRawHandle::into_raw_handle(nothing);
        unsafe { SetStdHandle(which, HANDLE(handle)) }.map_err(|error| error.to_string())?;
    }
    Ok((input, output))
}

pub(crate) fn run() -> Result<(), String> {
    let (input, output) = take_streams()?;
    let server = Arc::new(Server {
        output: Mutex::new(output),
        calls: Mutex::default(),
        viewer: viewer::Viewer::default(),
    });
    watch_session();
    let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
    for line in BufReader::new(input).split(b'\n') {
        let Ok(line) = line else { break };
        if line.trim_ascii().is_empty() {
            continue;
        }
        workers.retain(|worker| !worker.is_finished());
        match serde_json::from_slice::<Value>(&line) {
            Ok(message) => workers.extend(server.receive(message)),
            Err(error) => server.send(&failure(
                &Value::Null,
                -32700,
                &format!("Parse error: {error}"),
            )),
        }
    }
    for worker in workers {
        let _ = worker.join();
    }
    // The user can keep working in the window after the assistant leaves.
    server.viewer.wait();
    Ok(())
}

fn answer(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn failure(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

impl Server {
    fn send(&self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        let mut output = lock(&self.output);
        if output
            .write_all(line.as_bytes())
            .and_then(|()| output.flush())
            .is_err()
        {
            // Nobody listens any more.
            for cancelled in lock(&self.calls).values() {
                cancelled.store(true, Ordering::Release);
            }
        }
    }

    /// Returns the thread of a call that keeps working.
    fn receive(self: &Arc<Self>, message: Value) -> Option<thread::JoinHandle<()>> {
        let method = message["method"].as_str().unwrap_or_default();
        let params = &message["params"];
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
            if method == "notifications/cancelled"
                && let Some(cancelled) = lock(&self.calls).get(&params["requestId"].to_string())
            {
                cancelled.store(true, Ordering::Release);
            } else if !message.is_object() {
                self.send(&failure(
                    &Value::Null,
                    -32600,
                    "Send one JSON-RPC message in each line.",
                ));
            }
            return None;
        };
        if method == "tools/call" {
            let id = id.clone();
            let params = params.clone();
            let server = self.clone();
            let cancelled = Arc::new(AtomicBool::new(false));
            lock(&self.calls).insert(id.to_string(), cancelled.clone());
            let worker = thread::Builder::new().name("kgen-mcp-tool".into()).spawn({
                let id = id.clone();
                move || {
                    let result = server.call(&params, &cancelled);
                    lock(&server.calls).remove(&id.to_string());
                    // A cancelled call has no answer.
                    if !cancelled.load(Ordering::Acquire) {
                        server.send(&match result {
                            Ok(result) => answer(&id, result),
                            Err(message) => failure(&id, -32602, &message),
                        });
                    }
                }
            });
            return match worker {
                Ok(worker) => Some(worker),
                Err(error) => {
                    lock(&self.calls).remove(&id.to_string());
                    self.send(&failure(&id, -32603, &error.to_string()));
                    None
                }
            };
        }
        self.send(&reply(id, method, params));
        None
    }

    fn call(&self, params: &Value, cancelled: &Arc<AtomicBool>) -> Result<Value, String> {
        let name = params["name"].as_str().unwrap_or_default();
        let nothing = json!({});
        let arguments = Some(&params["arguments"])
            .filter(|arguments| !arguments.is_null())
            .unwrap_or(&nothing);
        let token = params["_meta"].get("progressToken").cloned();
        let last = Mutex::new((-1.0, 0.0, String::new()));
        let tell = |done: f64, total: f64, message: &str| {
            let Some(token) = &token else { return };
            let mut last = lock(&last);
            // The protocol only admits values that grow.
            let done = if done > last.0 { done } else { last.0 + 0.001 };
            *last = (done, total, message.to_owned());
            let mut params = json!({"progressToken": token, "progress": done, "message": message});
            if total > 0.0 {
                params["total"] = json!(total.max(done));
            }
            self.send(&json!({
                "jsonrpc": "2.0", "method": "notifications/progress", "params": params,
            }));
        };
        let stop = || cancelled.load(Ordering::Acquire);
        let context = Context {
            cancelled: &stop,
            progress: &tell,
        };
        let work = || -> Option<Result<Reply, String>> {
            if let Some(tool) = tools::find(name) {
                return Some(tool.call(arguments, None, &context));
            }
            self.viewer.call(name, arguments, token.is_some(), &context)
        };
        let result = if token.is_some() {
            thread::scope(|scope| {
                let (done, finished) = mpsc::channel();
                scope.spawn(move || done.send(work()));
                loop {
                    match finished.recv_timeout(HEARTBEAT) {
                        Ok(result) => break result,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let (done, total, message) = lock(&last).clone();
                            tell(done.max(0.0), total, &message);
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                    }
                }
            })
        } else {
            work()
        };
        match result {
            Some(result) => Ok(content(result)),
            None => Err(format!("Unknown tool: {name}")),
        }
    }
}

/// Result of a tool in the format of the protocol.
fn content(result: Result<Reply, String>) -> Value {
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => {
            return json!({"content": [{"type": "text", "text": error}], "isError": true});
        }
    };
    let text = reply.text.unwrap_or_else(|| {
        serde_json::to_string_pretty(&reply.value).unwrap_or_else(|_| reply.value.to_string())
    });
    let mut parts = vec![json!({"type": "text", "text": text})];
    parts.extend(reply.pictures.iter().map(|picture| {
        json!({
            "type": "image",
            "data": crate::base64::encode(&picture.bytes),
            "mimeType": picture.mime,
        })
    }));
    json!({"content": parts, "isError": false})
}

fn describe(name: &str, about: &str, effect: Effect, schema: Value, online: bool) -> Value {
    json!({
        "name": name,
        "description": about,
        "inputSchema": schema,
        "annotations": {
            "readOnlyHint": effect == Effect::Reads,
            "destructiveHint": effect == Effect::Changes,
            "idempotentHint": effect == Effect::Reads,
            "openWorldHint": online,
        },
    })
}

fn tool_list() -> Vec<Value> {
    tools::all()
        .map(|tool| {
            let online = tool.name == "ai_model_install";
            describe(tool.name, tool.about, tool.effect, (tool.schema)(), online)
        })
        .chain(viewer::TOOLS.iter().map(|tool| {
            let online = tool.name == "viewer_open";
            describe(tool.name, tool.about, tool.effect, (tool.schema)(), online)
        }))
        .collect()
}

/// Requests that are answered at once.
fn reply(id: &Value, method: &str, params: &Value) -> Value {
    match method {
        "initialize" => {
            let wanted = params["protocolVersion"].as_str().unwrap_or_default();
            let protocol = PROTOCOLS
                .into_iter()
                .find(|known| *known == wanted)
                .unwrap_or(PROTOCOLS[0]);
            answer(
                id,
                json!({
                    "protocolVersion": protocol,
                    "capabilities": {
                        "tools": {"listChanged": false},
                        "resources": {"listChanged": false, "subscribe": false},
                    },
                    "serverInfo": {
                        "name": "kgen-view",
                        "title": "KGen View",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => answer(id, json!({})),
        "tools/list" => answer(id, json!({"tools": tool_list()})),
        "resources/list" => {
            let resources: Vec<_> = crate::compose::topics()
                .map(|(name, about)| {
                    json!({
                        "uri": format!("{GUIDE_URI}{name}"),
                        "name": format!("pdf-guide-{name}"),
                        "description": about,
                        "mimeType": "text/markdown",
                    })
                })
                .collect();
            answer(id, json!({"resources": resources}))
        }
        "resources/templates/list" => answer(id, json!({"resourceTemplates": []})),
        "resources/read" => {
            let uri = params["uri"].as_str().unwrap_or_default();
            match uri.strip_prefix(GUIDE_URI).and_then(crate::compose::guide) {
                Some(text) => answer(
                    id,
                    json!({"contents": [{"uri": uri, "mimeType": "text/markdown", "text": text}]}),
                ),
                None => failure(id, -32002, &format!("Resource not found: {uri}")),
            }
        }
        _ => failure(id, -32601, &format!("Method not found: {method}")),
    }
}

/// A hidden window, so an update of the program can ask this process to close.
fn watch_session() {
    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_QUERYENDSESSION => LRESULT(1),
            WM_ENDSESSION if wparam.0 == 0 => LRESULT(0),
            WM_CLOSE | WM_ENDSESSION => {
                // An open window decides on its own and can have unsaved changes.
                if !viewer::is_open() {
                    std::process::exit(0);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
    }
    let watch = || -> windows::core::Result<()> {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: unsafe { GetModuleHandleW(None)? }.into(),
            lpszClassName: w!("KGenView.McpServer"),
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&class);
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class.lpszClassName,
                w!("KGen View MCP"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(class.hInstance),
                None,
            )?;
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        }
        Ok(())
    };
    let thread = thread::Builder::new()
        .name("kgen-mcp-session".into())
        .spawn(move || {
            if let Err(error) = watch() {
                eprintln!("KGen View could not watch the session: {error}");
            }
        });
    if let Err(error) = thread {
        eprintln!("KGen View could not watch the session: {error}");
    }
}

#[cfg(test)]
mod tests;

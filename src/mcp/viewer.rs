//! Control of the viewer. Its window lives in another thread of this process and opens the first
//! time that a tool needs it.
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, HGDIOBJ, SelectObject,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow},
        UI::{
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                GetClientRect, GetLastActivePopup, GetWindowTextW, IsIconic, IsWindow,
                PostMessageW, WM_APP, WM_CLOSE,
            },
        },
    },
    core::Free,
};

use super::lock;
use crate::pdf::{COLOR_NAMES, MarkStyle};
use crate::tools::{
    self, Context, Effect, Picture, Reply,
    args::{Args, flag, integer, list, number, object, one_of, text, validate},
};

pub(crate) const REQUEST_MESSAGE: u32 = WM_APP + 8;
/// Clients usually give up after a minute.
const PATIENCE: Duration = Duration::from_secs(45);
/// With progress, the client knows that the work goes on.
const LONG_PATIENCE: Duration = Duration::from_secs(900);
const OPEN_PATIENCE: Duration = Duration::from_secs(20);
/// Menus and dialogs of an action that the user has to answer.
const DIALOG_DELAY: Duration = Duration::from_millis(400);
/// Also what Direct2D draws.
const PRINT_ALL: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
const PRINT_CLIENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(PRINT_ALL.0 | PW_CLIENTONLY.0);

/// Work for the thread of the window.
pub(crate) enum Order {
    /// A tool and its arguments.
    Run(String, Value),
    /// The present state, and whether everything has finished.
    State { full: bool },
    /// The last files that the user opened.
    Recent,
}

pub(crate) type Answer = Result<Value, String>;

pub(crate) struct Request {
    pub order: Order,
    pub reply: Sender<Answer>,
}

/// What the window and the server share.
#[derive(Default)]
struct Shared {
    window: AtomicIsize,
    /// An assistant is waiting: errors go to it and not to a dialog.
    waiting: AtomicBool,
    errors: Mutex<Vec<String>>,
}

static SHARED: Shared = Shared {
    window: AtomicIsize::new(0),
    waiting: AtomicBool::new(false),
    errors: Mutex::new(Vec::new()),
};

fn window() -> Option<HWND> {
    let window = HWND(SHARED.window.load(Ordering::Acquire) as *mut _);
    (!window.0.is_null() && unsafe { IsWindow(Some(window)) }.as_bool()).then_some(window)
}

pub(crate) fn is_open() -> bool {
    window().is_some()
}

/// Returns whether the assistant receives the error, instead of the user.
pub(crate) fn take_error(error: &str) -> bool {
    let waiting = SHARED.waiting.load(Ordering::Acquire);
    if waiting {
        lock(&SHARED.errors).push(error.to_owned());
    }
    waiting
}

/// Whether the present action comes from the assistant.
pub(crate) fn is_waiting() -> bool {
    SHARED.waiting.load(Ordering::Acquire)
}

/// While it exists, the window sends its errors to the assistant.
struct Waiting;

impl Waiting {
    fn start() -> Self {
        lock(&SHARED.errors).clear();
        SHARED.waiting.store(true, Ordering::Release);
        Self
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        SHARED.waiting.store(false, Ordering::Release);
    }
}

/// The side of the window.
pub(crate) struct Inbox {
    pub requests: Receiver<Request>,
    ready: Sender<()>,
}

impl Inbox {
    pub fn opened(&self, window: HWND) {
        SHARED.window.store(window.0 as isize, Ordering::Release);
        let _ = self.ready.send(());
    }
}

struct Open {
    requests: Sender<Request>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
pub(crate) struct Viewer {
    open: Mutex<Option<Open>>,
}

pub(crate) struct ViewerTool {
    pub name: &'static str,
    pub about: &'static str,
    pub effect: Effect,
    pub schema: fn() -> Value,
}

/// Names of the tools before the toolbox existed.
fn old_name(name: &str, arguments: &Value) -> Option<(&'static str, Value)> {
    let command = match name {
        "get_status" => return Some(("viewer_status", json!({}))),
        "open_image" => return Some(("viewer_open", json!({"path": arguments["path"]}))),
        "convert_image" => {
            let format = arguments["format"].clone();
            let output = arguments["output_path"].clone();
            return Some((
                "viewer_save",
                json!({"output": output, "format": format, "copy": true}),
            ));
        }
        "next_image" => "next",
        "previous_image" => "previous",
        "fit_to_window" => "fit",
        "fit_to_width" => "fit_width",
        "toggle_fullscreen" => "fullscreen",
        "toggle_slideshow" => "slideshow",
        "toggle_animation" => "play_pause",
        "rotate_left" | "rotate_right" | "flip_horizontal" | "flip_vertical" | "undo" | "redo"
        | "actual_size" | "next_frame" | "previous_frame" => {
            return Some(("viewer_command", json!({"command": name})));
        }
        _ => return None,
    };
    Some(("viewer_command", json!({"command": command})))
}

impl Viewer {
    /// Waits until the user closes the window.
    pub fn wait(&self) {
        let open = lock(&self.open).take();
        if let Some(open) = open {
            let _ = open.thread.join();
        }
    }

    pub fn call(
        &self,
        name: &str,
        arguments: &Value,
        patient: bool,
        context: &Context,
    ) -> Option<Result<Reply, String>> {
        let old = old_name(name, arguments);
        let (name, arguments) = match &old {
            Some((name, arguments)) => (*name, arguments),
            None => (name, arguments),
        };
        let tool = TOOLS.iter().find(|tool| tool.name == name)?;
        Some(
            validate(&(tool.schema)(), arguments, "")
                .and_then(|()| self.run(tool.name, arguments, patient, context)),
        )
    }

    fn run(
        &self,
        name: &str,
        arguments: &Value,
        patient: bool,
        context: &Context,
    ) -> Result<Reply, String> {
        // One action at a time: each one starts when the window is quiet.
        let mut open = lock(&self.open);
        if name == "viewer_status" {
            let full = Args::new(arguments, None).flag("details");
            let mut state = match window() {
                Some(_) => ask(&open, Order::State { full }, context)?,
                None => json!({"open": false}),
            };
            if arguments["recent"] == true && window().is_some() {
                state["recent"] = ask(&open, Order::Recent, context)?;
            }
            if arguments["commands"] == true {
                state["commands"] = json!(crate::app::command_names().collect::<Vec<_>>());
            }
            return Ok(state.into());
        }
        if window().is_none() {
            let closes = name == "viewer_window" && arguments["action"] == "close";
            if closes || !matches!(name, "viewer_open" | "viewer_settings" | "viewer_window") {
                return Err("The viewer is closed. Use viewer_open first.".into());
            }
            *open = Some(start()?);
        }
        if name == "viewer_screenshot" {
            return screenshot();
        }
        if let Some(title) = dialog() {
            if name == "viewer_input" && arguments["keys"] == json!(["escape"]) {
                return close_dialog();
            }
            return Err(format!(
                "The viewer is showing the dialog \"{title}\" and waits for the user. Ask them to answer it, or close it with viewer_input and keys [\"escape\"]."
            ));
        }
        let _waiting = Waiting::start();
        let patience = if patient { LONG_PATIENCE } else { PATIENCE };
        // The steps of an edition go one by one, because some of them take a while.
        let steps: Vec<Value> = match arguments["operations"].as_array() {
            Some(steps) if name == "viewer_edit" => steps
                .iter()
                .map(|step| json!({"operations": [step]}))
                .collect(),
            _ => vec![arguments.clone()],
        };
        let mut result = json!({});
        for step in steps {
            match ask(&open, Order::Run(name.to_owned(), step), context) {
                Err(error) if error == DIALOG => return Ok(waiting_dialog().into()),
                answer => {
                    if let Value::Object(fields) = answer? {
                        for (key, value) in fields {
                            result[key] = value;
                        }
                    }
                }
            }
            match settle(&open, patience, context)? {
                Settled::Yes(state) => result["viewer"] = state,
                Settled::Dialog => return Ok(waiting_dialog().into()),
                Settled::No(state) => {
                    result["viewer"] = state;
                    result["working"] = json!(
                        "It is still working. Use viewer_status to know when 'busy' disappears."
                    );
                    break;
                }
            }
            let errors = std::mem::take(&mut *lock(&SHARED.errors));
            if !errors.is_empty() {
                return Err(errors.join("\n"));
            }
        }
        Ok(result.into())
    }
}

const DIALOG: &str = "dialog";

fn waiting_dialog() -> Value {
    json!({
        "dialog": dialog().unwrap_or_default(),
        "message": "The viewer shows a dialog and the user has to answer it. viewer_screenshot shows it.",
    })
}

/// Title of the dialog that blocks the window.
fn dialog() -> Option<String> {
    let window = window()?;
    if unsafe { IsWindowEnabled(window) }.as_bool() {
        return None;
    }
    let mut title = [0u16; 256];
    let length = unsafe { GetWindowTextW(GetLastActivePopup(window), &mut title) };
    Some(String::from_utf16_lossy(&title[..length.max(0) as usize]))
}

fn close_dialog() -> Result<Reply, String> {
    let window = window().ok_or("The viewer is closed.")?;
    let popup = unsafe { GetLastActivePopup(window) };
    if popup != window {
        unsafe { PostMessageW(Some(popup), WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map_err(|error| error.to_string())?;
    }
    let since = Instant::now();
    while dialog().is_some() && since.elapsed() < Duration::from_secs(2) {
        thread::sleep(Duration::from_millis(30));
    }
    if dialog().is_some() {
        return Err("This dialog belongs to Windows: only the user can close it.".into());
    }
    Ok(json!({"dialog_closed": true}).into())
}

fn start() -> Result<Open, String> {
    let (requests, receiver) = mpsc::channel();
    let (ready, opened) = mpsc::channel();
    let inbox = Inbox {
        requests: receiver,
        ready,
    };
    let thread = thread::Builder::new()
        .name("kgen-viewer".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            if let Err(error) = crate::app::run_for_assistant(inbox) {
                eprintln!("KGen View could not open its window: {error}");
            }
            SHARED.window.store(0, Ordering::Release);
        })
        .map_err(|error| error.to_string())?;
    opened
        .recv_timeout(OPEN_PATIENCE)
        .map_err(|_| "The window of KGen View could not be opened.")?;
    Ok(Open { requests, thread })
}

fn ask(open: &Option<Open>, order: Order, context: &Context) -> Answer {
    let closed = || "The viewer is closed.".to_owned();
    let (open, window) = open.as_ref().zip(window()).ok_or_else(closed)?;
    let (reply, answer) = mpsc::channel();
    open.requests
        .send(Request { order, reply })
        .map_err(|_| closed())?;
    unsafe { PostMessageW(Some(window), REQUEST_MESSAGE, WPARAM(0), LPARAM(0)) }
        .map_err(|error| error.to_string())?;
    let mut blocked: Option<Instant> = None;
    loop {
        match answer.recv_timeout(Duration::from_millis(50)) {
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Disconnected) => return Err(closed()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if !is_open() {
            return Err(closed());
        }
        context.check()?;
        if dialog().is_some() {
            if blocked.get_or_insert_with(Instant::now).elapsed() > DIALOG_DELAY {
                return Err(DIALOG.into());
            }
        } else {
            blocked = None;
        }
    }
}

enum Settled {
    Yes(Value),
    No(Value),
    Dialog,
}

/// Waits for the end of everything that the action started.
fn settle(open: &Option<Open>, patience: Duration, context: &Context) -> Result<Settled, String> {
    let since = Instant::now();
    let mut quiet = 0;
    let mut told = String::new();
    loop {
        thread::sleep(Duration::from_millis(40));
        if !is_open() {
            return Ok(Settled::Yes(json!({"open": false})));
        }
        if dialog().is_some() {
            thread::sleep(DIALOG_DELAY);
            if dialog().is_some() {
                return Ok(Settled::Dialog);
            }
        }
        let state = match ask(open, Order::State { full: false }, context) {
            Ok(state) => state,
            Err(error) if error == DIALOG => return Ok(Settled::Dialog),
            // The action closed the window.
            Err(_) if !is_open() => return Ok(Settled::Yes(json!({"open": false}))),
            Err(error) => return Err(error),
        };
        if state["busy"].is_null() {
            quiet += 1;
            // A second look, because some work starts a moment later.
            if quiet >= 3 {
                return Ok(Settled::Yes(state));
            }
            continue;
        }
        quiet = 0;
        if since.elapsed() > patience {
            return Ok(Settled::No(state));
        }
        let message = state["message"].as_str().unwrap_or_default();
        if message != told {
            (context.progress)(since.elapsed().as_secs_f64(), 0.0, message);
            told = message.to_owned();
        }
    }
}

/// Pixels of a window, also when others cover it.
fn print(window: HWND, flags: PRINT_WINDOW_FLAGS) -> Result<(u32, u32, Vec<u8>), String> {
    let mut area = RECT::default();
    let whole = flags.0 & PW_CLIENTONLY.0 == 0;
    unsafe {
        if whole {
            windows::Win32::UI::WindowsAndMessaging::GetWindowRect(window, &mut area)
        } else {
            GetClientRect(window, &mut area)
        }
    }
    .map_err(|error| error.to_string())?;
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 {
        return Err("The window has no size.".into());
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let device = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(device), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let mut bitmap = match bitmap {
            Ok(bitmap) => bitmap,
            Err(error) => {
                let _ = DeleteDC(device);
                return Err(error.to_string());
            }
        };
        let before = SelectObject(device, HGDIOBJ(bitmap.0));
        let printed = PrintWindow(window, device, flags).as_bool();
        let pixels = printed.then(|| {
            let count = width as usize * height as usize * 4;
            // The section has exactly this size and lives until the end of the block.
            let mut pixels = std::slice::from_raw_parts(bits.cast::<u8>(), count).to_vec();
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
            pixels
        });
        SelectObject(device, before);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        bitmap.0 = std::ptr::null_mut();
        bitmap.free();
        let _ = DeleteDC(device);
        let pixels = pixels.ok_or("Windows could not copy the window.")?;
        Ok((width as u32, height as u32, pixels))
    }
}

fn screenshot() -> Result<Reply, String> {
    let window = window().ok_or("The viewer is closed.")?;
    if unsafe { IsIconic(window) }.as_bool() {
        return Err("The window is minimized. Use viewer_window with action 'restore'.".into());
    }
    // The last action can still be moving things.
    thread::sleep(Duration::from_millis(250));
    let (width, height, pixels) = print(window, PRINT_CLIENT)?;
    let mut pictures: Vec<Picture> = vec![tools::reduced(width, height, pixels)?];
    let mut value = json!({"width": width, "height": height});
    if let Some(title) = dialog() {
        let popup = unsafe { GetLastActivePopup(window) };
        if popup != window
            && let Ok((width, height, pixels)) = print(popup, PRINT_ALL)
        {
            pictures.push(tools::reduced(width, height, pixels)?);
        }
        value["dialog"] = json!(title);
    }
    Ok(Reply {
        value,
        text: None,
        pictures,
    })
}

const fn tool(
    name: &'static str,
    effect: Effect,
    schema: fn() -> Value,
    about: &'static str,
) -> ViewerTool {
    ViewerTool {
        name,
        about,
        effect,
        schema,
    }
}

pub(crate) const TOOLS: &[ViewerTool] = &[
    tool(
        "viewer_open",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    (
                        "path",
                        text("Picture, video, PDF, ZIP, CBZ or folder to open."),
                    ),
                    (
                        "member",
                        text("Name of a file inside the ZIP, such as \"photos/01.jpg\"."),
                    ),
                    (
                        "url",
                        text("HTTPS address of a picture or of a remote gallery."),
                    ),
                    (
                        "index",
                        integer(
                            "File of the current list, from 1. See viewer_files.",
                            1,
                            10_000_000,
                        ),
                    ),
                    (
                        "go",
                        one_of(
                            "Move in the current list.",
                            &["next", "previous", "first", "last"],
                        ),
                    ),
                    ("password", text("Password of a PDF.")),
                    discard(),
                ],
            )
        },
        "Show a file to the user in the KGen View window, which opens when it is closed. Without arguments it only opens the window. To look at files yourself use image_view, pdf_render or folder_list.",
    ),
    tool(
        "viewer_status",
        Effect::Reads,
        || {
            object(
                &[],
                vec![
                    (
                        "details",
                        flag(
                            "Also the data of the file, the settings, and the form and search of a PDF.",
                        ),
                    ),
                    ("commands", flag("Also the names for viewer_command.")),
                    (
                        "recent",
                        flag(
                            "Also the last files that the user opened. They are private: use it only when the user asks for them.",
                        ),
                    ),
                ],
            )
        },
        "What the window shows: file, position, zoom, unsaved changes, playback and mode. It does not open the window.",
    ),
    tool(
        "viewer_screenshot",
        Effect::Reads,
        || object(&[], vec![]),
        "See the window as the user sees it, and the dialog in front of it. Its width and height are the coordinates of viewer_input.",
    ),
    tool(
        "viewer_command",
        Effect::Changes,
        || {
            object(
                &["command"],
                vec![
                    (
                        "command",
                        one_of(
                            "Name of the command.",
                            &crate::app::command_names().collect::<Vec<_>>(),
                        ),
                    ),
                    discard(),
                ],
            )
        },
        "Run a command of the menus, the toolbar or the keyboard. The ones that ask something (open, save_as, delete, print...) show their dialog to the user, who has to answer; the other viewer_* tools do the same without dialogs.",
    ),
    tool(
        "viewer_files",
        Effect::Reads,
        || {
            object(
                &[],
                vec![
                    (
                        "sort",
                        one_of(
                            "Change the order of the folder.",
                            &["explorer", "name", "date", "size", "random"],
                        ),
                    ),
                    ("descending", flag("Order from last to first.")),
                    (
                        "filter",
                        one_of(
                            "Show only some pictures. none shows all again.",
                            &[
                                "none",
                                "stars",
                                "keyword",
                                "kept",
                                "discarded",
                                "unmarked",
                                "duplicates",
                            ],
                        ),
                    ),
                    (
                        "stars",
                        integer("Least number of stars of the filter.", 1, 5),
                    ),
                    ("keyword", text("Keyword of the filter.")),
                    ("offset", integer("Files to skip.", 0, 10_000_000)),
                    ("limit", integer("100 by default.", 1, 2000)),
                ],
            )
        },
        "Files of the folder, ZIP or gallery that is open, with their marks and stars. It can also change their order and filter them.",
    ),
    tool(
        "viewer_view",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    (
                        "zoom",
                        json!({
                            "type": ["string", "number"],
                            "description": "\"fit\", \"width\", \"actual\" or a percentage such as 150.",
                        }),
                    ),
                    (
                        "center",
                        list(
                            "Point of the picture in the middle of the window: [x, y] in pixels.",
                            number("Pixels.", 0.0, 1_000_000.0),
                        ),
                    ),
                    (
                        "frame",
                        integer("Frame or page of the picture, from 1.", 1, 1_000_000),
                    ),
                    ("playing", flag("Play or stop an animated picture.")),
                    (
                        "select",
                        list(
                            "Select a part of the picture: [left, top, width, height].",
                            integer("Pixels.", 0, 1_000_000),
                        ),
                    ),
                    ("fullscreen", flag("Full screen.")),
                    ("filmstrip", flag("Strip of thumbnails.")),
                    (
                        "gallery",
                        one_of("Grid of the folder.", &["off", "mosaic", "details"]),
                    ),
                    (
                        "loupe",
                        list(
                            "Magnifying glass over a point of the window [x, y].",
                            integer("Pixels.", 0, 100_000),
                        ),
                    ),
                    ("loupe_off", flag("Take the magnifying glass away.")),
                    ("comic_spread", flag("Two pages at a time in CBZ files.")),
                    (
                        "comic_right_to_left",
                        flag("Read CBZ files from right to left."),
                    ),
                ],
            )
        },
        "Change how the open file is shown: zoom, position, frame, selection, full screen, gallery, filmstrip, magnifying glass and comics.",
    ),
    tool(
        "viewer_edit",
        Effect::Creates,
        || {
            object(
                &["operations"],
                vec![("operations", tools::edit_operations())],
            )
        },
        "Edit the open picture in front of the user, with the same operations as image_edit. Nothing is written until viewer_save, and viewer_command undo goes back.",
    ),
    tool(
        "viewer_save",
        Effect::Changes,
        || {
            object(
                &[],
                vec![
                    (
                        "output",
                        text("File to write. By default, the open one, which needs 'overwrite'."),
                    ),
                    (
                        "format",
                        text("Extension of the picture. By default, the one of the file."),
                    ),
                    (
                        "quality",
                        integer("Quality of JPEG, from 1 to 100.", 1, 100),
                    ),
                    (
                        "copy",
                        flag("Export a copy and leave the open file as it is."),
                    ),
                    ("overwrite", flag("Replace a file that already exists.")),
                ],
            )
        },
        "Save the open picture or PDF with its changes, without dialogs.",
    ),
    tool(
        "viewer_organize",
        Effect::Changes,
        || {
            object(
                &["action"],
                vec![
                    (
                        "action",
                        one_of(
                            "rate and keywords write in the picture; mark keeps, discards or clears the mark of the quick selection; move_marked moves all the marked ones to a folder; details changes author and description, which are written with viewer_save.",
                            &[
                                "rate",
                                "keywords",
                                "mark",
                                "rename",
                                "details",
                                "move_marked",
                                "clear_marks",
                                "find_duplicates",
                                "discard_copies",
                                "wallpaper",
                            ],
                        ),
                    ),
                    ("stars", integer("rate: from 0 to 5.", 0, 5)),
                    (
                        "keywords",
                        json!({"type": "array", "items": {"type": "string"}, "description": "keywords: all of them; an empty list removes them."}),
                    ),
                    (
                        "mark",
                        one_of("mark, move_marked.", &["keep", "discard", "none"]),
                    ),
                    ("name", text("rename: new name, with the same extension.")),
                    ("author", text("details.")),
                    ("description", text("details.")),
                    ("folder", text("move_marked: folder that already exists.")),
                    (
                        "mode",
                        one_of("wallpaper: fill by default.", &["fill", "fit", "center"]),
                    ),
                ],
            )
        },
        "Organize the pictures of the open folder: stars, keywords, quick selection, names, duplicates and the desktop background. For files that are not open use tags_write.",
    ),
    tool(
        "viewer_compare",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    ("path", text("Picture to compare with the open one.")),
                    (
                        "index",
                        integer("Or a file of the current list, from 1.", 1, 10_000_000),
                    ),
                    (
                        "mode",
                        one_of("How they are shown.", &["side_by_side", "curtain"]),
                    ),
                    (
                        "split",
                        number("curtain: part of the first picture, from 0 to 1.", 0.0, 1.0),
                    ),
                    ("stop", flag("Finish the comparison.")),
                ],
            )
        },
        "Show the open picture next to another one, or both under a curtain.",
    ),
    tool(
        "viewer_slideshow",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    ("running", flag("Start or stop.")),
                    ("seconds", number("Time of each picture.", 0.5, 60.0)),
                    ("fade", flag("Soft change between pictures.")),
                    ("random", flag("Random order.")),
                    ("subfolders", flag("Also the folders inside.")),
                    (
                        "auto_advance",
                        flag("Pass the files on their own, without full screen."),
                    ),
                    (
                        "auto_advance_seconds",
                        number("Time of each file.", 0.1, 60.0),
                    ),
                ],
            )
        },
        "Slideshow and automatic advance.",
    ),
    tool(
        "viewer_pdf",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    ("page", integer("Go to a page, from 1.", 1, 1_000_000)),
                    (
                        "zoom",
                        json!({
                            "type": ["string", "number"],
                            "description": "\"page\", \"width\", \"actual\" or a percentage.",
                        }),
                    ),
                    ("facing", flag("Two pages at a time.")),
                    ("cover", flag("With facing, the first page alone.")),
                    ("night", flag("Dark pages.")),
                    (
                        "rotate",
                        json!({"type": "integer", "enum": [90, 180, 270, -90], "description": "Turn the view."}),
                    ),
                    (
                        "panel",
                        one_of(
                            "Side panel.",
                            &["off", "pages", "outline", "results", "info"],
                        ),
                    ),
                    (
                        "search",
                        text("Text to find. An empty one closes the search."),
                    ),
                    ("match", integer("Result to show, from 1.", 1, 1_000_000)),
                    (
                        "select",
                        text("Select this text in the current page or in 'page'."),
                    ),
                    (
                        "highlight",
                        text("Mark this text in the current page or in 'page'. 'style' says how."),
                    ),
                    (
                        "style",
                        one_of(
                            "What 'highlight' does: highlight by default, underline, strikeout, or text to change the color of the letters.",
                            &MarkStyle::NAMES,
                        ),
                    ),
                    (
                        "color",
                        one_of(
                            "Color of the mark. none removes it.",
                            &[&COLOR_NAMES[..], &["none"]].concat(),
                        ),
                    ),
                    (
                        "fields",
                        list(
                            "Fill the form of the current page or of 'page'. The names are in viewer_status with details.",
                            object(
                                &["name", "value"],
                                vec![
                                    ("name", text("Name of the field.")),
                                    (
                                        "value",
                                        json!({
                                            "type": ["string", "boolean", "integer"],
                                            "description": "Text, option of a list, true or false, or number of the option button from 1.",
                                        }),
                                    ),
                                ],
                            ),
                        ),
                    ),
                ],
            )
        },
        "Control the PDF that is open: page, zoom, search, side panel, selection, highlights, underlines, color of the letters and form. Save the changes with viewer_save. To work without a window use the pdf_* tools.",
    ),
    tool(
        "viewer_video",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    ("playing", flag("Play or pause.")),
                    ("seconds", number("Go to this moment.", 0.0, 1_000_000.0)),
                    ("percent", number("Go to this part.", 0.0, 100.0)),
                    ("next_frame", flag("Advance one frame, paused.")),
                    ("volume", integer("From 0 to 200.", 0, 200)),
                    ("muted", flag("Without sound.")),
                    ("loop", flag("Repeat.")),
                    (
                        "rate",
                        number("Speed: 0.5, 0.75, 1, 1.25, 1.5 or 2.", 0.5, 2.0),
                    ),
                    (
                        "audio_track",
                        json!({"type": "integer", "description": "Track of viewer_status."}),
                    ),
                    (
                        "subtitle_track",
                        json!({"type": "integer", "description": "Track of viewer_status. -1 turns them off and -2 is automatic."}),
                    ),
                    ("chapter", integer("Go to a chapter, from 1.", 1, 10_000)),
                    ("auto_next", flag("Continue with the next video.")),
                    ("sounds", flag("Sounds of the controls.")),
                    ("previous_frame", flag("Go back one frame, paused.")),
                    (
                        "repeat_from",
                        number("Start in seconds of a part that repeats.", 0.0, 1_000_000.0),
                    ),
                    (
                        "repeat_to",
                        number("End in seconds of that part.", 0.0, 1_000_000.0),
                    ),
                    ("stop_repeating_part", flag("Play the whole video again.")),
                    ("mini", flag("Small window over the others.")),
                    (
                        "aspect",
                        one_of(
                            "Shape of the picture. fill removes black bars.",
                            &["original", "fill", "16:9", "4:3", "21:9"],
                        ),
                    ),
                    (
                        "zoom",
                        integer("100, 110, 125, 150, 200, 250 or 300 percent.", 100, 300),
                    ),
                    (
                        "subtitle_file",
                        text("Path of a srt, ass, ssa, vtt or sub file to load."),
                    ),
                    (
                        "subtitle_delay",
                        number(
                            "Seconds. Positive shows the subtitles later.",
                            -600.0,
                            600.0,
                        ),
                    ),
                ],
            )
        },
        "Control the video that is open. viewer_screenshot shows the present frame.",
    ),
    tool(
        "viewer_settings",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    ("language", one_of("Language.", &["es", "en"])),
                    ("theme", one_of("Theme.", &["system", "light", "dark"])),
                    (
                        "auto_resize",
                        flag(
                            "Fit the window to each file. If false, it keeps its size, also the next time.",
                        ),
                    ),
                    ("color_icons", flag("Icons with color.")),
                    ("always_on_top", flag("Window over the others.")),
                    ("strip_metadata", flag("Save pictures without camera data.")),
                    (
                        "view_memory",
                        one_of(
                            "Remember zoom and position: not at all, of each picture, or keep them in the next one.",
                            &["none", "image", "session"],
                        ),
                    ),
                    (
                        "color_format",
                        one_of("Text of the color picker.", &["hex", "rgb", "hsl"]),
                    ),
                    ("music_overlay", flag("Bar with the music that is playing.")),
                    ("music_only", flag("The bar ignores videos.")),
                    ("music_corner", flag("Bar in the corner.")),
                    (
                        "screen_capture",
                        flag("Resident capture with its shortcut."),
                    ),
                    ("capture_freeze", flag("Freeze the screen while capturing.")),
                    (
                        "capture_with_windows",
                        flag("Start the capture with Windows."),
                    ),
                    (
                        "viewer_with_windows",
                        flag("Start the viewer with Windows."),
                    ),
                ],
            )
        },
        "Read the settings of the program, or change some. Without arguments it only reads them.",
    ),
    tool(
        "viewer_window",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    (
                        "action",
                        one_of(
                            "What to do with the window.",
                            &["maximize", "minimize", "restore", "front", "close"],
                        ),
                    ),
                    (
                        "area",
                        list(
                            "Place in the desktop: [left, top, width, height].",
                            json!({"type": "integer", "description": "Pixels."}),
                        ),
                    ),
                    discard(),
                ],
            )
        },
        "Move, resize, maximize, minimize, show or close the window.",
    ),
    tool(
        "viewer_input",
        Effect::Changes,
        || {
            object(
                &[],
                vec![
                    (
                        "keys",
                        list(
                            "Keys, in order, such as \"right\", \"ctrl+f\", \"f11\" or \"escape\".",
                            text("Key."),
                        ),
                    ),
                    ("text", text("Text to write where the cursor is.")),
                    (
                        "mouse",
                        one_of(
                            "What the mouse does at 'at'.",
                            &["move", "click", "double_click", "drag", "wheel"],
                        ),
                    ),
                    (
                        "at",
                        list(
                            "Point of the window: [x, y] of viewer_screenshot.",
                            integer("Pixels.", 0, 100_000),
                        ),
                    ),
                    (
                        "to",
                        list("drag: last point [x, y].", integer("Pixels.", 0, 100_000)),
                    ),
                    (
                        "wheel",
                        json!({"type": "integer", "minimum": -50, "maximum": 50, "description": "Steps, up when positive."}),
                    ),
                    ("ctrl", flag("With Ctrl.")),
                    ("shift", flag("With Shift.")),
                ],
            )
        },
        "Send keys, text or mouse to the window. For anything that the other viewer_* tools do not cover. It does not answer dialogs, which belong to the user, but \"escape\" closes them.",
    ),
];

fn discard() -> (&'static str, Value) {
    (
        "discard_changes",
        flag(
            "Lose the changes that are not saved. Without it, the action fails when there are some.",
        ),
    )
}

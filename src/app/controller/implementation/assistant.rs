//! Orders of an assistant that arrive through the MCP server. Everything runs in the thread of the
//! window and uses the same functions as the menus.
use super::*;
use crate::{
    mcp::viewer::{Inbox, Order},
    platform::wallpaper::WallpaperMode,
    settings::ViewMemory,
    tools::args::Args,
    ui::color_text::ColorFormat,
};
use serde_json::{Map, Value, json};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{GetKeyboardState, SetKeyboardState, VK_CONTROL, VK_MENU, VK_SHIFT},
    WindowsAndMessaging::{
        SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SendMessageW, WM_CHAR, WM_KEYDOWN, WM_KEYUP,
        WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    },
};

pub(super) const UNSAVED: &str = "The open file has changes that are not saved. Save them with viewer_save, or use discard_changes: true if the user agrees to lose them.";
const BUSY: &str = "The viewer is still working on the previous action. Try again in a moment.";

pub(in crate::app::controller) struct Assistant {
    inbox: Inbox,
    /// For the PDF that is opening.
    pub(super) password: Option<String>,
    discard: bool,
}

impl Assistant {
    pub(super) fn new(inbox: Inbox) -> Self {
        Self {
            inbox,
            password: None,
            discard: false,
        }
    }
}

/// Every command of the viewer, by the name that an assistant uses.
const COMMANDS: &[(&str, usize)] = &[
    ("open", cmd::OPEN),
    ("save_as", cmd::SAVE_AS),
    ("reload", cmd::RELOAD),
    ("exit", cmd::EXIT),
    ("undo", cmd::UNDO),
    ("redo", cmd::REDO),
    ("copy", cmd::COPY),
    ("copy_path", cmd::COPY_PATH),
    ("open_link", cmd::COPY_URL),
    ("open_folder", cmd::OPEN_FOLDER),
    ("crop", cmd::CROP),
    ("delete", cmd::DELETE),
    ("rename", cmd::RENAME),
    ("rotate_left", cmd::ROTATE_LEFT),
    ("rotate_right", cmd::ROTATE_RIGHT),
    ("flip_horizontal", cmd::FLIP_H),
    ("flip_vertical", cmd::FLIP_V),
    ("adjust", cmd::ADJUST),
    ("resize", cmd::RESIZE),
    ("canvas_size", cmd::CANVAS_SIZE),
    ("histogram", cmd::HISTOGRAM),
    ("convert", cmd::CONVERT_IMAGE),
    ("read_text", cmd::READ_TEXT),
    ("pick_color", cmd::PICK_COLOR),
    ("properties", cmd::INFO),
    ("wallpaper", cmd::WALLPAPER),
    ("previous", cmd::PREVIOUS),
    ("next", cmd::NEXT),
    ("previous_frame", cmd::PREVIOUS_FRAME),
    ("next_frame", cmd::NEXT_FRAME),
    ("play_pause", cmd::PAUSE_ANIMATION),
    ("fit", cmd::FIT),
    ("fit_width", cmd::FIT_WIDTH),
    ("actual_size", cmd::ACTUAL),
    ("fullscreen", cmd::FULLSCREEN),
    ("slideshow", cmd::SLIDESHOW),
    ("auto_advance", cmd::AUTO_ADVANCE),
    ("slides_fade", cmd::SLIDES_FADE),
    ("slides_random", cmd::SLIDES_RANDOM),
    ("slides_subfolders", cmd::SLIDES_SUBFOLDERS),
    ("gallery", cmd::GALLERY),
    ("filmstrip", cmd::FILMSTRIP),
    ("loupe", cmd::LOUPE),
    ("compare", cmd::COMPARE),
    ("compare_file", cmd::COMPARE_FILE),
    ("compare_curtain", cmd::COMPARE_CURTAIN),
    ("comic_spread", cmd::COMIC_SPREAD),
    ("comic_right_to_left", cmd::COMIC_RIGHT_TO_LEFT),
    ("keywords", cmd::KEYWORDS),
    ("filter_none", cmd::FILTER_NONE),
    ("filter_keyword", cmd::FILTER_KEYWORD),
    ("mark_keep", cmd::MARK_KEEP),
    ("mark_discard", cmd::MARK_DISCARD),
    ("mark_none", cmd::MARK_NONE),
    ("move_kept", cmd::MOVE_KEPT),
    ("move_discarded", cmd::MOVE_DISCARDED),
    ("recycle_discarded", cmd::RECYCLE_DISCARDED),
    ("clear_marks", cmd::CLEAR_MARKS),
    ("find_duplicates", cmd::FIND_DUPLICATES),
    ("discard_copies", cmd::DISCARD_COPIES),
    ("clear_recent", cmd::CLEAR_RECENT),
    ("pdf_search", cmd::PDF_SEARCH),
    ("pdf_copy_text", cmd::PDF_COPY_TEXT),
    ("pdf_copy_image", cmd::PDF_COPY_IMAGE),
    ("pdf_save_image", cmd::PDF_SAVE_IMAGE),
    ("pdf_extract", cmd::PDF_EXTRACT),
    ("pdf_print", cmd::PDF_PRINT),
    ("pdf_goto_page", cmd::PDF_GOTO_PAGE),
    ("pdf_back", cmd::PDF_BACK),
    ("pdf_forward", cmd::PDF_FORWARD),
    ("pdf_edit_form", cmd::PDF_EDIT_FORM),
    ("pdf_single_page", cmd::PDF_SINGLE_PAGE),
    ("pdf_double_page", cmd::PDF_DOUBLE_PAGE),
    ("pdf_cover", cmd::PDF_COVER),
    ("pdf_night", cmd::PDF_NIGHT),
    ("pdf_thumbnails", cmd::PDF_THUMBNAILS),
    ("pdf_bookmarks", cmd::PDF_BOOKMARKS),
    ("pdf_highlight", cmd::PDF_HIGHLIGHT),
    ("pdf_unhighlight", cmd::PDF_UNHIGHLIGHT),
    ("pdf_underline", cmd::PDF_UNDERLINE),
    ("pdf_strikeout", cmd::PDF_STRIKE),
    ("pdf_text_color", cmd::PDF_TEXT_COLOR),
    ("pdf_select_all", cmd::PDF_SELECT_ALL),
    ("record_screen", cmd::RECORD_SCREEN),
    ("record_settings", cmd::RECORD_SETTINGS),
    ("capture_folder", cmd::CAPTURE_FOLDER),
    ("capture_hotkey", cmd::CAPTURE_HOTKEY),
    ("music_overlay", cmd::MUSIC_OVERLAY),
    ("default_apps", cmd::DEFAULT_APPS),
    ("always_on_top", cmd::ALWAYS_ON_TOP),
    ("language", cmd::LANGUAGE),
    ("theme", cmd::THEME),
    ("check_update", cmd::CHECK_UPDATE),
    ("install_update", cmd::UPDATE),
    ("about", cmd::ABOUT),
];

pub(crate) fn command_names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|(name, _)| *name)
}

/// Keys and mouse for the window. They are sent after the state is free, because the window
/// receives them as if they came from the user.
pub(super) struct Input {
    messages: Vec<InputMessage>,
    reply: std::sync::mpsc::Sender<crate::mcp::viewer::Answer>,
}

impl Input {
    pub(super) fn send(self, hwnd: HWND) {
        let mut before = [0u8; 256];
        let known = unsafe { GetKeyboardState(&mut before) }.is_ok();
        for (message, wparam, lparam, ctrl, shift) in self.messages {
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                break;
            }
            let mut keys = before;
            for (key, down) in [(VK_CONTROL, ctrl), (VK_SHIFT, shift), (VK_MENU, false)] {
                keys[usize::from(key.0)] = if down { 0x80 } else { 0 };
            }
            unsafe {
                if known {
                    let _ = SetKeyboardState(&keys);
                }
                SendMessageW(hwnd, message, Some(WPARAM(wparam)), Some(LPARAM(lparam)));
            }
        }
        if known {
            unsafe {
                let _ = SetKeyboardState(&before);
            }
        }
        let _ = self.reply.send(Ok(json!({})));
    }
}

fn point(args: &Args, name: &str) -> Result<Option<POINT>, String> {
    let numbers: Vec<i32> = args
        .list(name)
        .iter()
        .filter_map(|value| value.as_f64().map(|value| value as i32))
        .collect();
    match numbers[..] {
        [] => Ok(None),
        [x, y] => Ok(Some(POINT { x, y })),
        _ => Err(format!("'{name}' needs two numbers: [x, y].")),
    }
}

/// A key such as "ctrl+shift+f" or "f11".
fn key(name: &str) -> Result<(u16, bool, bool), String> {
    let lower = name.trim().to_lowercase();
    let mut parts: Vec<&str> = if lower == "+" {
        vec!["+"]
    } else {
        lower.split('+').map(str::trim).collect()
    };
    let last = parts.pop().unwrap_or_default();
    let (mut ctrl, mut shift) = (false, false);
    for part in parts {
        match part {
            "ctrl" | "control" => ctrl = true,
            "shift" => shift = true,
            _ => {
                return Err(format!(
                    "'{name}' is not possible: use only ctrl and shift."
                ));
            }
        }
    }
    let code = match last {
        "enter" | "return" => 0x0d,
        "escape" | "esc" => 0x1b,
        "space" => 0x20,
        "tab" => 0x09,
        "backspace" => 0x08,
        "delete" => 0x2e,
        "insert" => 0x2d,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "+" | "plus" => 0xbb,
        "-" | "minus" => 0xbd,
        "," => 0xbc,
        "." => 0xbe,
        last => {
            let function = last
                .strip_prefix('f')
                .and_then(|number| number.parse::<u16>().ok())
                .filter(|number| (1..=12).contains(number));
            match (function, last.as_bytes()) {
                (Some(number), _) => 0x6f + number,
                (None, &[letter]) if letter.is_ascii_alphanumeric() => {
                    u16::from(letter.to_ascii_uppercase())
                }
                _ => return Err(format!("The key '{name}' is not known.")),
            }
        }
    };
    Ok((code, ctrl, shift))
}

/// Message, its two values and whether Ctrl and Shift are held.
type InputMessage = (u32, usize, isize, bool, bool);

fn input(args: &Args) -> Result<Vec<InputMessage>, String> {
    let (ctrl, shift) = (args.flag("ctrl"), args.flag("shift"));
    let mut messages = Vec::new();
    if let Some(action) = args.text("mouse") {
        let at = point(args, "at")?.ok_or("'mouse' needs 'at'.")?;
        let place = |point: POINT| ((point.y as isize) << 16) | (point.x as isize & 0xffff);
        let held = usize::from(shift) * 4 + usize::from(ctrl) * 8;
        let mut add = |message, wparam: usize, point| {
            messages.push((message, wparam | held, place(point), ctrl, shift));
        };
        add(WM_MOUSEMOVE, 0, at);
        match action {
            "click" | "double_click" => {
                add(WM_LBUTTONDOWN, 1, at);
                add(WM_LBUTTONUP, 0, at);
                if action == "double_click" {
                    add(WM_LBUTTONDBLCLK, 1, at);
                    add(WM_LBUTTONUP, 0, at);
                }
            }
            "drag" => {
                let to = point(args, "to")?.ok_or("'drag' needs 'to'.")?;
                add(WM_LBUTTONDOWN, 1, at);
                for step in 1..=12 {
                    let along = |from: i32, to: i32| from + (to - from) * step / 12;
                    let point = POINT {
                        x: along(at.x, to.x),
                        y: along(at.y, to.y),
                    };
                    add(WM_MOUSEMOVE, 1, point);
                }
                add(WM_LBUTTONUP, 0, to);
            }
            "wheel" => {
                let steps = args.number("wheel").ok_or("'mouse' needs 'wheel'.")? as i32;
                for _ in 0..steps.abs() {
                    let delta = (steps.signum() * 120) as i16 as u16;
                    add(WM_MOUSEWHEEL, usize::from(delta) << 16, at);
                }
            }
            _ => {}
        }
    }
    for name in args.list("keys").iter().filter_map(Value::as_str) {
        let (code, ctrl, shift) = key(name)?;
        messages.push((WM_KEYDOWN, usize::from(code), 1, ctrl, shift));
        messages.push((
            WM_KEYUP,
            usize::from(code),
            0xc000_0001_u32 as isize,
            ctrl,
            shift,
        ));
    }
    if let Some(text) = args.text("text") {
        messages.extend(
            text.encode_utf16()
                .map(|unit| (WM_CHAR, usize::from(unit), 1, false, false)),
        );
    }
    if messages.is_empty() {
        return Err("Use 'keys', 'text' or 'mouse'.".into());
    }
    Ok(messages)
}

impl AppState {
    pub(super) fn assistant_discards(&self) -> bool {
        self.assistant
            .as_ref()
            .is_some_and(|assistant| assistant.discard)
    }

    /// Answers the next request. Returns the input that the window has to receive afterwards.
    pub(super) fn accept_assistant_request(&mut self) -> Option<Input> {
        let request = self.assistant.as_ref()?.inbox.requests.try_recv().ok()?;
        let answer = match request.order {
            Order::State { full } => Ok(self.assistant_state(full)),
            Order::Recent => Ok(self.recent_files()),
            Order::Run(name, arguments) => {
                let args = Args::new(&arguments, None);
                if name == "viewer_input" {
                    match input(&args) {
                        Ok(mut messages) => {
                            for (message, _, place, ..) in &mut messages {
                                if *message == WM_MOUSEWHEEL {
                                    // Only this message uses the coordinates of the desktop.
                                    let mut point = POINT {
                                        x: *place as i16 as i32,
                                        y: (*place >> 16) as i16 as i32,
                                    };
                                    unsafe {
                                        let _ = ClientToScreen(self.hwnd, &mut point);
                                    }
                                    *place =
                                        ((point.y as isize) << 16) | (point.x as isize & 0xffff);
                                }
                            }
                            return Some(Input {
                                messages,
                                reply: request.reply,
                            });
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    if let Some(assistant) = &mut self.assistant {
                        assistant.discard = args.flag("discard_changes");
                    }
                    let result = self.assist(&name, &args);
                    if let Some(assistant) = &mut self.assistant {
                        assistant.discard = false;
                    }
                    result.map(Value::Object)
                }
            }
        };
        let _ = request.reply.send(answer);
        None
    }

    fn assist(&mut self, name: &str, args: &Args) -> Result<Map<String, Value>, String> {
        let working = self.file_busy
            || self.load_started.is_some()
            || self.pdf.as_ref().is_some_and(|view| view.saving);
        if working && !matches!(name, "viewer_window" | "viewer_settings") {
            return Err(BUSY.into());
        }
        match name {
            "viewer_open" => self.assist_open(args)?,
            "viewer_command" => {
                let wanted = args.required("command")?;
                let (_, id) = COMMANDS
                    .iter()
                    .find(|(name, _)| *name == wanted)
                    .ok_or_else(|| format!("Unknown command: {wanted}"))?;
                if wanted.starts_with("pdf_") && self.pdf.is_none() {
                    return Err("There is no PDF open.".into());
                }
                self.handle_command(*id);
            }
            "viewer_files" => return self.assist_files(args),
            "viewer_view" => self.assist_view(args)?,
            "viewer_edit" => self.assist_edit(args)?,
            "viewer_save" => return self.assist_save(args),
            "viewer_organize" => self.assist_organize(args)?,
            "viewer_compare" => self.assist_compare(args)?,
            "viewer_slideshow" => self.assist_slideshow(args),
            "viewer_pdf" => self.assist_pdf(args)?,
            "viewer_video" => self.assist_video(args)?,
            "viewer_settings" => {
                self.assist_settings(args)?;
                let mut reply = Map::new();
                reply.insert("settings".into(), self.settings_state());
                return Ok(reply);
            }
            "viewer_window" => self.assist_window(args)?,
            _ => return Err(format!("Unknown tool: {name}")),
        }
        Ok(Map::new())
    }

    /// Runs the command of a switch only when it has another value.
    pub(super) fn assist_switch(&mut self, args: &Args, name: &str, present: bool, id: usize) {
        if args
            .get(name)
            .and_then(Value::as_bool)
            .is_some_and(|wanted| wanted != present)
        {
            self.handle_command(id);
        }
    }

    fn assist_open(&mut self, args: &Args) -> Result<(), String> {
        if let Some(assistant) = &mut self.assistant {
            assistant.password = args.text("password").map(str::to_owned);
        }
        if let Some(url) = args.text("url") {
            crate::platform::remote::validate_https_url(url)?;
            self.request_leave(PendingAction::Remote(url.to_owned()));
            return Ok(());
        }
        if let Some(index) = args.integer("index") {
            let index = index as usize - 1;
            let path = self.nav_path(index).ok_or_else(|| {
                format!(
                    "There is no file {}: the list has {}.",
                    index + 1,
                    self.nav_len()
                )
            })?;
            self.close_gallery();
            self.request_leave(PendingAction::Load(path));
            return Ok(());
        }
        if let Some(go) = args.text("go") {
            if self.nav_len() == 0 {
                return Err("There is no list of files.".into());
            }
            match go {
                "next" => self.navigate(1),
                "previous" => self.navigate(-1),
                go => self.navigate_edge(go == "first"),
            }
            return Ok(());
        }
        let Some(mut path) = args.path("path")? else {
            unsafe {
                let _ = SetForegroundWindow(self.hwnd);
            }
            return Ok(());
        };
        if path.is_dir() {
            let order = self.catalog_loader.order();
            let files = std::fs::read_dir(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_file() && crate::catalog::is_supported(path))
                .collect();
            path = order
                .apply(files)
                .into_iter()
                .next()
                .ok_or("The folder has no files that KGen View can open.")?;
        }
        let path = crate::tools::args::existing(path)?;
        if let Some(member) = args.text("member") {
            if !archive::is_archive_path(&path) {
                return Err("'member' is only for ZIP and CBZ files.".into());
            }
            let unsaved = self
                .document
                .as_ref()
                .is_some_and(|document| document.dirty || document.metadata_dirty)
                || self.pdf.as_ref().is_some_and(|view| view.modified());
            if unsaved && !self.assistant_discards() {
                return Err(UNSAVED.into());
            }
            self.note_opened(&path);
            self.start_load_archive_member(path, member.to_owned());
            return Ok(());
        }
        self.open_file(path);
        Ok(())
    }

    fn assist_files(&mut self, args: &Args) -> Result<Map<String, Value>, String> {
        let order = self.catalog_loader.order();
        let key = args
            .text("sort")
            .and_then(|name| {
                let names = ["explorer", "name", "date", "size", "random"];
                names.iter().position(|known| *known == name)
            })
            .map_or(order.key, |index| SortKey::ALL[index]);
        let descending = args
            .get("descending")
            .and_then(Value::as_bool)
            .unwrap_or(order.descending);
        if args.text("sort").is_some() || descending != order.descending {
            self.sort_folder(key, descending);
        }
        if let Some(filter) = args.text("filter") {
            if filter != "none" && !self.local_images() {
                return Err("The filters only work with the pictures of a folder.".into());
            }
            let filter = match filter {
                "stars" => Filter::Stars(args.integer("stars").unwrap_or(1) as u8),
                "keyword" => Filter::Keyword(args.required("keyword")?.to_owned()),
                "kept" => Filter::Marked(Some(Mark::Keep)),
                "discarded" => Filter::Marked(Some(Mark::Discard)),
                "unmarked" => Filter::Marked(None),
                "duplicates" if self.library.duplicates.is_empty() => {
                    return Err(
                        "Look for the duplicates first: viewer_organize with find_duplicates."
                            .into(),
                    );
                }
                "duplicates" => Filter::Duplicates,
                _ => Filter::None,
            };
            self.set_filter(filter);
        }
        let mut reply = Map::new();
        reply.insert("count".into(), json!(self.nav_len()));
        let first = args.integer("offset").unwrap_or(0) as usize;
        let count = args.integer("limit").unwrap_or(100) as usize;
        let files: Vec<_> = (first..self.nav_len())
            .take(count)
            .map(|index| {
                let mut file = json!({"index": index + 1, "name": self.nav_name(index)});
                if let Some(path) = self.nav_path(index) {
                    if let Some(mark) = self.library.marks.get(&path) {
                        file["mark"] = json!(match mark {
                            Mark::Keep => "keep",
                            Mark::Discard => "discard",
                        });
                    }
                    if let Some(tags) = self.library.tags(&path) {
                        if tags.stars > 0 {
                            file["stars"] = json!(tags.stars);
                        }
                        if !tags.keywords.is_empty() {
                            file["keywords"] = json!(tags.keywords);
                        }
                    }
                }
                file
            })
            .collect();
        reply.insert("files".into(), json!(files));
        if let Some(folder) = self
            .current_path()
            .filter(|_| self.active_archive.is_none() && self.remote_catalog.is_none())
            .and_then(Path::parent)
        {
            reply.insert("folder".into(), json!(display_path(folder)));
        }
        Ok(reply)
    }

    fn need_picture(&self) -> Result<(), String> {
        if self.shows_images() && self.document.is_some() {
            Ok(())
        } else {
            Err("There is no picture open.".into())
        }
    }

    fn assist_view(&mut self, args: &Args) -> Result<(), String> {
        self.assist_switch(args, "fullscreen", self.fullscreen, cmd::FULLSCREEN);
        self.assist_switch(args, "filmstrip", self.settings.filmstrip, cmd::FILMSTRIP);
        self.assist_switch(args, "comic_spread", self.comic.spread(), cmd::COMIC_SPREAD);
        self.assist_switch(
            args,
            "comic_right_to_left",
            self.comic.right_to_left(),
            cmd::COMIC_RIGHT_TO_LEFT,
        );
        if let Some(gallery) = args.text("gallery") {
            self.show_gallery(gallery)?;
        }
        if self.pdf.is_some() || self.video().is_some() {
            return match args.get("zoom") {
                Some(_) => Err("Use viewer_pdf for the zoom of a PDF.".into()),
                None => Ok(()),
            };
        }
        if let Some(zoom) = args.get("zoom") {
            self.need_picture()?;
            let percent = match zoom {
                Value::String(name) => match name.trim() {
                    "fit" => {
                        self.set_zoom(ZoomMode::Fit);
                        None
                    }
                    "width" => {
                        self.set_zoom(ZoomMode::FitWidth);
                        None
                    }
                    "actual" => {
                        self.set_zoom(ZoomMode::Actual);
                        None
                    }
                    text => Some(
                        text.trim_end_matches('%')
                            .trim()
                            .parse::<f64>()
                            .map_err(|_| format!("'{text}' is not a zoom."))?,
                    ),
                },
                number => number.as_f64(),
            };
            if let Some(percent) = percent {
                if !(1.0..=6400.0).contains(&percent) {
                    return Err("The zoom goes from 1 to 6400.".into());
                }
                self.set_zoom(ZoomMode::Custom);
                self.zoom = (percent / 100.0) as f32;
            }
        }
        if let Some(center) = point(args, "center")? {
            self.need_picture()?;
            let _ = self.calculate_view();
            self.zoom_mode = ZoomMode::Custom;
            self.center = (center.x as f32, center.y as f32);
            self.invalidate();
            self.schedule_view();
        }
        if let Some(frame) = args.integer("frame") {
            self.need_picture()?;
            let count = self.document.as_ref().map_or(0, ImageDocument::frame_count);
            if frame as usize > count {
                return Err(format!(
                    "There is no frame {frame}: the picture has {count}."
                ));
            }
            self.change_frame(frame as isize - 1 - self.requested_page as isize);
        }
        self.assist_switch(
            args,
            "playing",
            self.animation_playing,
            cmd::PAUSE_ANIMATION,
        );
        let select: Vec<u32> = args
            .list("select")
            .iter()
            .filter_map(|value| value.as_f64().map(|value| value as u32))
            .collect();
        match select[..] {
            [] => {}
            [left, top, width, height] => {
                self.need_picture()?;
                let (full_width, full_height) = self
                    .document
                    .as_ref()
                    .map_or((0, 0), ImageDocument::view_dimensions);
                let (right, bottom) = (left.saturating_add(width), top.saturating_add(height));
                if width == 0 || height == 0 || right > full_width || bottom > full_height {
                    return Err(format!(
                        "The selection is outside: the picture is {full_width} × {full_height}."
                    ));
                }
                self.crop_selection = Some((left, top, right, bottom));
                self.invalidate();
            }
            _ => return Err("'select' needs [left, top, width, height].".into()),
        }
        if args.flag("loupe_off") {
            self.close_loupe();
        }
        if let Some(place) = point(args, "loupe")? {
            self.need_picture()?;
            self.open_loupe(false);
            self.move_loupe(place);
            self.invalidate();
        }
        Ok(())
    }

    fn assist_edit(&mut self, args: &Args) -> Result<(), String> {
        self.need_picture()?;
        for step in args.list("operations") {
            let Some(mut copy) = self.document.as_ref().map(ImageDocument::export_snapshot) else {
                return Err("There is no picture open.".into());
            };
            let known = copy.edit_count();
            crate::tools::edit_step(&mut copy, step)?;
            for operation in copy.take_edits_after(known) {
                if operation.is_raster() {
                    let Some(document) = self.document.as_ref().map(ImageDocument::export_snapshot)
                    else {
                        return Err("There is no picture open.".into());
                    };
                    self.close_canvas();
                    if !self.submit_image_edit(document, operation) {
                        return Err(BUSY.into());
                    }
                } else {
                    self.edit(|document| document.apply_edit(operation));
                }
            }
        }
        Ok(())
    }

    fn assist_save(&mut self, args: &Args) -> Result<Map<String, Value>, String> {
        let mut reply = Map::new();
        if self.pdf.is_some() {
            let path = self.assist_save_pdf(args)?;
            reply.insert("output".into(), json!(display_path(&path)));
            return Ok(reply);
        }
        self.need_picture()?;
        self.apply_adjust();
        let Some(mut document) = self.document.as_ref().map(ImageDocument::export_snapshot) else {
            return Err("There is no picture open.".into());
        };
        let inside = self.active_archive.is_some() || self.remote_catalog.is_some();
        let output = args.text("output");
        if output.is_none() && inside {
            return Err("The file is not in a folder: say where to save it with 'output'.".into());
        }
        let (path, format) = match output {
            Some(_) => crate::tools::export_target(args, &document.path)?,
            None => {
                let mut arguments = json!({
                    "output": display_path(&document.path),
                    "overwrite": args.flag("overwrite"),
                });
                for name in ["format", "quality"] {
                    arguments[name] = args.get(name).cloned().unwrap_or_default();
                }
                crate::tools::export_target(&Args::new(&arguments, None), &document.path)?
            }
        };
        if !format.supports_dimensions(document.view_dimensions()) {
            return Err(format!("{} does not admit that size.", format.name));
        }
        if args.flag("copy") && path.exists() {
            return Err("'copy' always makes a new file: choose another name.".into());
        }
        document.keep_exif = !Settings::strip_metadata();
        reply.insert("output".into(), json!(display_path(&path)));
        self.file_busy = self.file_service.submit(if args.flag("copy") {
            FileTask::ExportCopy {
                document,
                path,
                format,
            }
        } else {
            FileTask::Save {
                document,
                path,
                format,
            }
        });
        if self.file_busy {
            Ok(reply)
        } else {
            Err(BUSY.into())
        }
    }

    fn assist_organize(&mut self, args: &Args) -> Result<(), String> {
        let action = args.required("action")?;
        self.need_picture()?;
        if !matches!(action, "details" | "wallpaper") && !self.local_images() {
            return Err("This only works with the pictures of a folder.".into());
        }
        let mark = match args.text("mark") {
            Some("keep") => Some(Mark::Keep),
            Some("discard") => Some(Mark::Discard),
            _ => None,
        };
        match action {
            "rate" => self.rate(args.integer("stars").ok_or("'rate' needs 'stars'.")? as u8),
            "keywords" => {
                if args.get("keywords").is_none() {
                    return Err("'keywords' needs the list 'keywords'.".into());
                }
                let words: Vec<_> = args
                    .list("keywords")
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                self.set_keywords(&words.join(", "));
            }
            "mark" => {
                if args.text("mark").is_none() {
                    return Err("'mark' needs 'mark'.".into());
                }
                self.mark_image(mark);
            }
            "rename" => {
                self.submit_rename(args.required("name")?);
            }
            "details" => {
                let value = |name: &str, label: &str| {
                    args.text(name).map(str::to_owned).unwrap_or_else(|| {
                        self.document
                            .iter()
                            .flat_map(|document| &document.metadata)
                            .find(|(known, _)| known == label)
                            .map(|(_, value)| value.clone())
                            .unwrap_or_default()
                    })
                };
                let edit = PropertiesEdit {
                    // The name has its own action.
                    file_name: String::new(),
                    author: value("author", "Autor"),
                    description: value("description", "Descripción"),
                    image_api_url: self.settings.image_api_url.clone(),
                    image_api_key: self.settings.image_api_key.clone(),
                };
                self.finish_properties(edit);
            }
            "move_marked" => {
                let mark = mark.ok_or("'move_marked' needs 'mark': keep or discard.")?;
                let folder = args.folder("folder")?;
                let paths = self.marked_files(mark);
                if paths.is_empty() {
                    return Err("No picture of this folder has that mark.".into());
                }
                let unsaved = self.document.as_ref().is_some_and(|document| {
                    (document.dirty || document.metadata_dirty) && paths.contains(&document.path)
                });
                if unsaved {
                    return Err(UNSAVED.into());
                }
                self.relocate(paths, Some(folder));
            }
            "clear_marks" => self.clear_marks(),
            "find_duplicates" => {
                if !self.library.finder.is_running() {
                    self.find_duplicates();
                }
            }
            "discard_copies" => self.discard_copies(),
            _ => self.set_wallpaper(match args.text("mode") {
                Some("fit") => WallpaperMode::Fit,
                Some("center") => WallpaperMode::Center,
                _ => WallpaperMode::Fill,
            }),
        }
        Ok(())
    }

    fn assist_slideshow(&mut self, args: &Args) {
        if let Some(seconds) = args.number("seconds") {
            self.set_slideshow_interval((seconds * 1000.0) as u32);
        }
        if let Some(seconds) = args.number("auto_advance_seconds") {
            self.set_auto_advance_interval((seconds * 1000.0) as u32);
        }
        self.assist_switch(args, "fade", Settings::slideshow_fade(), cmd::SLIDES_FADE);
        self.assist_switch(
            args,
            "random",
            Settings::slideshow_random(),
            cmd::SLIDES_RANDOM,
        );
        self.assist_switch(
            args,
            "subfolders",
            Settings::slideshow_subfolders(),
            cmd::SLIDES_SUBFOLDERS,
        );
        self.assist_switch(args, "running", self.slideshow, cmd::SLIDESHOW);
        self.assist_switch(args, "auto_advance", self.auto_advance, cmd::AUTO_ADVANCE);
    }

    fn assist_settings(&mut self, args: &Args) -> Result<(), String> {
        let spanish = self.lang() == Language::Spanish;
        if args
            .text("language")
            .is_some_and(|name| (name == "es") != spanish)
        {
            self.handle_command(cmd::LANGUAGE);
        }
        if let Some(theme) = args.text("theme") {
            self.settings.theme = match theme {
                "light" => ThemeMode::Light,
                "dark" => ThemeMode::Dark,
                _ => ThemeMode::System,
            };
            self.settings.save();
            unsafe { self.apply_theme() };
        }
        if let Some(fit) = args.get("auto_resize").and_then(Value::as_bool) {
            self.set_fits_window(fit);
        }
        if let Some(memory) = args.text("view_memory") {
            self.set_view_memory(match memory {
                "image" => ViewMemory::Image,
                "session" => ViewMemory::Session,
                _ => ViewMemory::None,
            });
        }
        if let Some(format) = args.text("color_format") {
            self.set_color_format(match format {
                "rgb" => ColorFormat::Rgb,
                "hsl" => ColorFormat::Hsl,
                _ => ColorFormat::Hex,
            });
        }
        let on_top = self.settings.always_on_top;
        self.assist_switch(
            args,
            "color_icons",
            self.settings.beta_icons,
            cmd::BETA_ICONS,
        );
        self.assist_switch(args, "always_on_top", on_top, cmd::ALWAYS_ON_TOP);
        self.assist_switch(
            args,
            "strip_metadata",
            Settings::strip_metadata(),
            cmd::STRIP_METADATA,
        );
        self.assist_switch(
            args,
            "music_overlay",
            Settings::music_overlay(),
            cmd::MUSIC_OVERLAY,
        );
        self.assist_switch(args, "music_only", Settings::music_only(), cmd::MUSIC_ONLY);
        self.assist_switch(
            args,
            "music_corner",
            Settings::music_corner(),
            cmd::MUSIC_CORNER,
        );
        self.assist_switch(
            args,
            "screen_capture",
            CaptureSettings::load().enabled,
            cmd::CAPTURE_TOGGLE,
        );
        self.assist_switch(
            args,
            "capture_freeze",
            CaptureSettings::freeze_captures(),
            cmd::CAPTURE_FREEZE,
        );
        if args.flag("capture_with_windows") && !CaptureSettings::load().enabled {
            return Err("'capture_with_windows' needs 'screen_capture'.".into());
        }
        self.assist_switch(
            args,
            "capture_with_windows",
            CaptureSettings::load().start_with_windows,
            cmd::CAPTURE_STARTUP,
        );
        self.assist_switch(
            args,
            "viewer_with_windows",
            Settings::viewer_starts_with_windows(),
            cmd::VIEWER_STARTUP,
        );
        Ok(())
    }

    fn assist_window(&mut self, args: &Args) -> Result<(), String> {
        let area: Vec<i32> = args
            .list("area")
            .iter()
            .filter_map(|value| value.as_f64().map(|value| value as i32))
            .collect();
        match area[..] {
            [] => {}
            [left, top, width, height] if width >= 200 && height >= 150 => {
                if self.fullscreen {
                    self.toggle_fullscreen();
                }
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_RESTORE);
                    SetWindowPos(
                        self.hwnd,
                        None,
                        left,
                        top,
                        width,
                        height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                }
                .map_err(|error| error.to_string())?;
            }
            _ => {
                return Err(
                    "'area' needs [left, top, width, height], with at least 200 × 150.".into(),
                );
            }
        }
        let show = match args.text("action") {
            Some("maximize") => SW_MAXIMIZE,
            Some("minimize") => SW_MINIMIZE,
            Some("restore") => SW_RESTORE,
            Some("front") => {
                unsafe {
                    if IsIconic(self.hwnd).as_bool() {
                        let _ = ShowWindow(self.hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(self.hwnd);
                }
                return Ok(());
            }
            Some(_) => {
                self.request_leave(PendingAction::Close);
                return Ok(());
            }
            None => return Ok(()),
        };
        unsafe {
            let _ = ShowWindow(self.hwnd, show);
        }
        Ok(())
    }

    /// What the viewer is still doing.
    fn assistant_busy(&self) -> Option<&'static str> {
        if self.load_started.is_some() || self.loading_path.is_some() {
            Some("opening the file")
        } else if self.file_busy {
            Some("working with the file")
        } else if self.remote_opening || self.remote_download_busy {
            Some("downloading")
        } else if self.library.finder.is_running() {
            Some("looking for duplicates")
        } else if self.slides.is_reading() {
            Some("reading the folders")
        } else if self.view_pending || self.zoom_motion.is_some() || self.pending_action.is_some() {
            Some("drawing")
        } else if self.update_check.is_some() || self.update_download_busy {
            Some("looking for updates")
        } else {
            self.pdf_busy()
                .or_else(|| self.video_busy())
                .or_else(|| self.compare_busy())
        }
    }

    fn assistant_state(&mut self, full: bool) -> Value {
        let mut state = json!({"open": true});
        // An automatic check of updates does not concern the assistant.
        let busy = self.assistant_busy().filter(|busy| {
            *busy != "looking for updates" || matches!(self.update_check, Some(UpdateCheck::Manual))
        });
        if let Some(busy) = busy {
            state["busy"] = json!(busy);
        }
        let mut message = self.status_model.primary.clone();
        if let Some(path) = self.current_path() {
            state["path"] = json!(self.display_file_location(path));
        }
        if let Some((position, count)) = self.image_position() {
            state["position"] = json!(position);
            state["count"] = json!(count);
        }
        if let Some(document) = &self.document {
            // The status bar repeats the size when it has nothing to say.
            if self.status_model.position.is_some() {
                message.clear();
            }
            let (width, height) = document.view_dimensions();
            state["kind"] = json!("picture");
            state["width"] = json!(width);
            state["height"] = json!(height);
            state["zoom"] = json!((self.zoom * 100.0).round());
            if document.dirty || document.metadata_dirty {
                state["unsaved_changes"] = json!(true);
            }
            if document.frame_count() > 1 {
                state["frame"] = json!(self.requested_page + 1);
                state["frames"] = json!(document.frame_count());
                state["playing"] = json!(self.animation_playing);
            }
            if let Some((left, top, right, bottom)) = self.crop_selection {
                state["selection"] = json!([left, top, right - left, bottom - top]);
            }
            if full {
                state["format"] = json!(document.format_name);
                state["bytes"] = json!(document.file_size);
                let metadata: Map<String, Value> = document
                    .metadata
                    .iter()
                    .map(|(name, value)| (name.clone(), json!(value)))
                    .collect();
                state["metadata"] = Value::Object(metadata);
            }
        }
        if let Some(pdf) = self.pdf_state(full) {
            state["kind"] = json!("pdf");
            state["pdf"] = pdf;
        }
        if let Some(video) = self.video_state(full) {
            state["kind"] = json!("video");
            state["video"] = video;
            message.clear();
        }
        for (name, active) in [
            ("fullscreen", self.fullscreen),
            ("slideshow", self.slideshow),
            ("auto_advance", self.auto_advance),
            ("gallery", self.gallery.open),
            ("comparing", self.compare.is_some()),
            ("loupe", self.loupe.is_some()),
            ("remote", self.remote_catalog.is_some()),
        ] {
            if active {
                state[name] = json!(true);
            }
        }
        if let Some(filter) = self.library.filter.label(self.lang()) {
            state["filter"] = json!(filter);
        }
        if let Some(update) = &self.update_available {
            state["update_available"] = json!(update.display_version());
        }
        if !message.is_empty() {
            state["message"] = json!(message);
        }
        if full {
            state["settings"] = self.settings_state();
            let mut area = RECT::default();
            if unsafe { GetWindowRect(self.hwnd, &mut area) }.is_ok() {
                state["window"] = json!([
                    area.left,
                    area.top,
                    area.right - area.left,
                    area.bottom - area.top
                ]);
            }
        }
        state
    }

    /// Private data that only leaves the program when it is asked for.
    fn recent_files(&self) -> Value {
        json!(self.history.recent())
    }

    fn settings_state(&self) -> Value {
        let capture = CaptureSettings::load();
        json!({
            "language": self.lang().pick("es", "en"),
            "theme": match self.settings.theme {
                ThemeMode::System => "system",
                ThemeMode::Light => "light",
                ThemeMode::Dark => "dark",
            },
            "auto_resize": Settings::fits_window(),
            "color_icons": self.settings.beta_icons,
            "always_on_top": self.settings.always_on_top,
            "confirm_delete": self.settings.confirm_delete,
            "strip_metadata": Settings::strip_metadata(),
            "view_memory": match Settings::view_memory() {
                ViewMemory::None => "none",
                ViewMemory::Image => "image",
                ViewMemory::Session => "session",
            },
            "color_format": match Settings::color_format() {
                ColorFormat::Hex => "hex",
                ColorFormat::Rgb => "rgb",
                ColorFormat::Hsl => "hsl",
            },
            "slideshow_seconds": f64::from(self.settings.slideshow_ms) / 1000.0,
            "slideshow_fade": Settings::slideshow_fade(),
            "slideshow_random": Settings::slideshow_random(),
            "slideshow_subfolders": Settings::slideshow_subfolders(),
            "auto_advance_seconds": f64::from(self.settings.auto_advance_ms) / 1000.0,
            "comic_spread": self.comic.spread(),
            "comic_right_to_left": self.comic.right_to_left(),
            "filmstrip": self.settings.filmstrip,
            "music_overlay": Settings::music_overlay(),
            "music_only": Settings::music_only(),
            "music_corner": Settings::music_corner(),
            "screen_capture": capture.enabled,
            "capture_freeze": capture.frozen,
            "capture_with_windows": capture.start_with_windows,
            "viewer_with_windows": Settings::viewer_starts_with_windows(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_have_one_name_each() {
        let names: HashSet<_> = command_names().collect();
        let ids: HashSet<_> = COMMANDS.iter().map(|(_, id)| *id).collect();
        assert_eq!(names.len(), COMMANDS.len());
        assert_eq!(ids.len(), COMMANDS.len());
    }

    #[test]
    fn keys_are_read_with_their_modifiers() {
        assert_eq!(key("Ctrl+Shift+F").unwrap(), (0x46, true, true));
        assert_eq!(key("f11").unwrap(), (0x7a, false, false));
        assert_eq!(key("f").unwrap(), (0x46, false, false));
        assert_eq!(key("+").unwrap(), (0xbb, false, false));
        assert!(key("alt+f4").is_err());
        assert!(key("f13").is_err());
    }

    #[test]
    fn a_drag_goes_from_one_point_to_the_other() {
        let value = json!({"mouse": "drag", "at": [10, 20], "to": [130, 260]});
        let messages = input(&Args::new(&value, None)).unwrap();
        assert_eq!(messages.first().unwrap().2, (20 << 16) | 10);
        assert_eq!(messages.last().unwrap().0, WM_LBUTTONUP);
        assert_eq!(messages.last().unwrap().2, (260 << 16) | 130);
        assert!(input(&Args::new(&json!({"mouse": "click"}), None)).is_err());
        assert!(input(&Args::new(&json!({}), None)).is_err());
    }
}

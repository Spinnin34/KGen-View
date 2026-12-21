use super::size::{number, rounded};
use super::*;
use crate::{
    imaging::{ExportFormat, ImageDocument, ResampleFilter, ResizeOptions, editable_size},
    settings::Settings,
};
use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    thread,
};
use windows::Win32::{
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus},
};

pub(super) const CLIENT: (i32, i32) = (448, 342);
const STRIP: i32 = 103;
const SIZE_MODE: i32 = 104;
const WIDTH: i32 = 105;
const HEIGHT: i32 = 106;
const KEEP_RATIO: i32 = 107;
const RESULT: i32 = 108;
const TIMES: i32 = 109;
const PERCENT: usize = 1;
const PIXELS: usize = 2;
pub(super) const TIMER_CONVERSION: usize = 17;
pub(super) const WM_CONVERSION_DONE: u32 = WM_APP + 16;
/// Reaches the viewer window, so it must differ from every message in there.
pub const WM_CONVERSION_CLOSED: u32 = WM_APP + 34;
pub use super::tool_message;

#[derive(Default, Clone, Copy)]
struct Controls {
    formats: HWND,
    convert: HWND,
    close: HWND,
    status: HWND,
}
pub(super) struct DialogState {
    language: Language,
    snapshot: Arc<ImageDocument>,
    formats: Vec<ExportFormat>,
    initial_format: usize,
    completion: Arc<Mutex<Option<Result<PathBuf, String>>>>,
    busy: Cell<bool>,
    dots: Cell<usize>,
    controls: Cell<Controls>,
}

impl DialogState {
    fn label<'a>(&self, es: &'a str, en: &'a str) -> &'a str {
        if self.language == Language::Spanish {
            es
        } else {
            en
        }
    }
    fn set_status(&self, text: &str) {
        set_text(self.controls.get().status, text);
    }
    pub(super) fn create(&self, hwnd: HWND, d: &Dialog) -> HWND {
        d.group(
            hwnd,
            d.text("Imagen abierta", "Open image"),
            [8, 8, 432, 76],
        );
        let name = self
            .snapshot
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        d.control(
            hwnd,
            0,
            w!("STATIC"),
            &name,
            SS_NOPREFIX | WINDOW_STYLE(0x4000),
            [20, 30, 406, 20],
        );
        let (w, h) = self.snapshot.view_dimensions();
        d.label(
            hwnd,
            0,
            &format!("{}   ·   {w} × {h} px", self.snapshot.format_name),
            [20, 52, 406, 20],
        );
        d.group(
            hwnd,
            d.text("Imagen de salida", "Output image"),
            [8, 92, 432, 164],
        );
        d.label(hwnd, 0, d.text("Formato", "Format"), [20, 121, 76, 21]);
        let labels: Vec<_> = self.formats.iter().map(ExportFormat::short_label).collect();
        let items: Vec<_> = labels.iter().map(String::as_str).collect();
        let formats = d.combo(hwnd, 101, &items, self.initial_format, [96, 116, 330, 240]);
        d.label(hwnd, 0, d.text("Tamaño", "Size"), [20, 155, 76, 21]);
        d.combo(
            hwnd,
            SIZE_MODE,
            &[
                d.text("Original", "Original"),
                d.text("Porcentaje", "Percentage"),
                d.text("Píxeles", "Pixels"),
            ],
            0,
            [96, 150, 116, 160],
        );
        d.input(hwnd, WIDTH, "", [222, 150, 58, 23]);
        d.label(hwnd, TIMES, "×", [286, 153, 14, 20]);
        d.input(hwnd, HEIGHT, "", [302, 150, 58, 23]);
        d.checkbox(
            hwnd,
            KEEP_RATIO,
            d.text("Mantener proporción", "Keep proportions"),
            true,
            [96, 184, 170, 24],
        );
        d.label(hwnd, RESULT, "", [276, 187, 150, 20]);
        self.change_mode(hwnd);
        d.checkbox(
            hwnd,
            STRIP,
            d.text(
                "Quitar datos EXIF y ubicación GPS",
                "Remove EXIF data and GPS location",
            ),
            Settings::strip_metadata(),
            [20, 220, 406, 24],
        );
        let status = d.label(
            hwnd,
            102,
            d.text(
                "Se guardará una copia de la imagen.",
                "A copy of the image will be saved.",
            ),
            [12, 262, 424, 32],
        );
        d.divider(hwnd, 8, 294, 432);
        let convert = d.button(
            hwnd,
            ACCEPT,
            d.text("Convertir", "Convert"),
            BS_DEFPUSHBUTTON,
            [232, 302, 98, 29],
        );
        let close = d.button(
            hwnd,
            CANCEL,
            d.text("Cerrar", "Close"),
            BS_PUSHBUTTON,
            [338, 302, 98, 29],
        );
        self.controls.set(Controls {
            formats,
            convert,
            close,
            status,
        });
        formats
    }

    pub(super) fn command(&self, hwnd: HWND, id: i32, notification: u32) {
        match id {
            SIZE_MODE if notification == CBN_SELCHANGE => self.change_mode(hwnd),
            KEEP_RATIO => self.follow(hwnd, WIDTH),
            // Only what the user types moves the other side.
            WIDTH | HEIGHT
                if notification == EN_CHANGE && unsafe { GetFocus() } == control(hwnd, id) =>
            {
                self.follow(hwnd, id)
            }
            _ => {}
        }
    }

    fn change_mode(&self, hwnd: HWND) {
        let (width, height) = self.snapshot.view_dimensions();
        let mode = selected(hwnd, SIZE_MODE);
        // Percentages need one field; the others show both sides.
        let (first, second) = match mode {
            PERCENT => ("100".into(), String::new()),
            _ => (width.to_string(), height.to_string()),
        };
        set_text(control(hwnd, WIDTH), &first);
        set_text(control(hwnd, HEIGHT), &second);
        set_text(
            control(hwnd, TIMES),
            if mode == PERCENT { "%" } else { "×" },
        );
        let shown = if mode == PERCENT { SW_HIDE } else { SW_SHOW };
        unsafe {
            let _ = ShowWindow(control(hwnd, HEIGHT), shown);
        }
        self.enable_size(hwnd, true);
        self.show_size(hwnd);
    }

    fn enable_size(&self, hwnd: HWND, ready: bool) {
        let mode = selected(hwnd, SIZE_MODE);
        enable(hwnd, SIZE_MODE, ready);
        enable(hwnd, WIDTH, ready && mode != 0);
        enable(hwnd, HEIGHT, ready && mode == PIXELS);
        enable(hwnd, KEEP_RATIO, ready && mode == PIXELS);
    }

    fn follow(&self, hwnd: HWND, changed: i32) {
        if selected(hwnd, SIZE_MODE) == PIXELS && checked(hwnd, KEEP_RATIO) {
            let (width, height) = self.snapshot.view_dimensions();
            let (other, ratio) = if changed == WIDTH {
                (HEIGHT, f64::from(height) / f64::from(width))
            } else {
                (WIDTH, f64::from(width) / f64::from(height))
            };
            let text = number(hwnd, changed)
                .and_then(|value| rounded(value * ratio))
                .map(|value| value.to_string())
                .unwrap_or_default();
            set_text(control(hwnd, other), &text);
        }
        self.show_size(hwnd);
    }

    fn show_size(&self, hwnd: HWND) {
        let text = match self.output_size(hwnd) {
            Some((width, height)) => format!("{width} × {height} px"),
            None => self.label("Tamaño no válido", "Invalid size").into(),
        };
        set_text(control(hwnd, RESULT), &text);
    }

    fn output_size(&self, hwnd: HWND) -> Option<(u32, u32)> {
        let original = self.snapshot.view_dimensions();
        let size = match selected(hwnd, SIZE_MODE) {
            PERCENT => scaled(original, number(hwnd, WIDTH)?)?,
            PIXELS => (
                rounded(number(hwnd, WIDTH)?)?,
                rounded(number(hwnd, HEIGHT)?)?,
            ),
            _ => return Some(original),
        };
        (size == original || editable_size(size)).then_some(size)
    }
}

fn scaled((width, height): (u32, u32), percent: f64) -> Option<(u32, u32)> {
    Some((
        rounded(f64::from(width) * percent / 100.0)?,
        rounded(f64::from(height) * percent / 100.0)?,
    ))
}

#[test]
fn percentages_keep_the_ratio_and_reject_nothing_or_too_much() {
    assert_eq!(scaled((900, 600), 50.0), Some((450, 300)));
    assert_eq!(scaled((900, 3), 1.0), Some((9, 1)));
    assert_eq!(scaled((900, 600), 0.0), None);
    assert_eq!(scaled((900, 600), 20_000.0), None);
}

pub(super) fn panel(hwnd: HWND) -> Option<Rc<DialogState>> {
    with_body(hwnd, |_, body| match body {
        Body::Conversion(panel) => Some(panel.clone()),
        _ => None,
    })
    .flatten()
}

pub fn show(
    owner: HWND,
    dark: bool,
    language: Language,
    document: &ImageDocument,
    formats: Vec<ExportFormat>,
    selected_format: usize,
) -> Option<HWND> {
    let state = Rc::new(DialogState {
        language,
        snapshot: Arc::new(document.export_snapshot()),
        initial_format: selected_format.min(formats.len().checked_sub(1)?),
        formats,
        completion: Default::default(),
        busy: Cell::new(false),
        dots: Cell::new(0),
        controls: Cell::default(),
    });
    let title = state.label("Convertir formato", "Convert image format");
    let hwnd = show_modeless(owner, language, dark, title, Body::Conversion(state));
    (!hwnd.0.is_null()).then_some(hwnd)
}

pub(super) fn begin_conversion(hwnd: HWND, state: &DialogState) {
    if state.busy.get() {
        return;
    }
    let selected =
        unsafe { SendMessageW(state.controls.get().formats, CB_GETCURSEL, None, None) }.0;
    let Some(format) = state.formats.get(selected as usize).cloned() else {
        return;
    };
    let Some(size) = state.output_size(hwnd) else {
        state.set_status(state.label(
            "Escribe un tamaño válido para la copia.",
            "Enter a valid size for the copy.",
        ));
        return;
    };
    if !format.supports_dimensions(size) {
        state.set_status(state.label(
            "Este formato no admite ese tamaño. Cambia el tamaño o el formato.",
            "This format does not support that size. Change the size or the format.",
        ));
        return;
    }
    let source = &state.snapshot.path;
    let source_extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let suffix = if format.accepts_extension(source_extension) {
        state.label("-convertida", "-converted")
    } else {
        ""
    };
    let suggested = wide(&format!("{stem}{suffix}.{}", format.extension()));
    let pattern = wide(&format!(
        "{}\0{}\0\0",
        format.filter_label(),
        format.filter_pattern()
    ));
    let extension = wide(format.extension());
    let mut buffer = vec![0u16; 32768];
    let count = suggested.len().min(buffer.len());
    buffer[..count].copy_from_slice(&suggested[..count]);
    let identity = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let mut dialog = windows::Win32::UI::Controls::Dialogs::OPENFILENAMEW {
        lStructSize: size_of::<windows::Win32::UI::Controls::Dialogs::OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(pattern.as_ptr()),
        lpstrFile: windows::core::PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        nFilterIndex: 1,
        Flags: windows::Win32::UI::Controls::Dialogs::OFN_EXPLORER
            | windows::Win32::UI::Controls::Dialogs::OFN_PATHMUSTEXIST
            | windows::Win32::UI::Controls::Dialogs::OFN_OVERWRITEPROMPT
            | windows::Win32::UI::Controls::Dialogs::OFN_NOCHANGEDIR,
        lpstrDefExt: PCWSTR(extension.as_ptr()),
        ..Default::default()
    };
    if !unsafe { windows::Win32::UI::Controls::Dialogs::GetSaveFileNameW(&mut dialog) }.as_bool() {
        return;
    }
    let mut path = PathBuf::from(String::from_utf16_lossy(
        &buffer[..buffer
            .iter()
            .position(|value| *value == 0)
            .unwrap_or(buffer.len())],
    ));
    let path_extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    if !format.accepts_extension(path_extension) {
        let Some(complete) =
            crate::platform::save_path::complete(hwnd, path, format.extension(), state.language)
        else {
            return;
        };
        path = complete;
    }

    if unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } != identity {
        return;
    }
    set_busy(hwnd, state, true);
    state.dots.set(0);
    state.set_status(state.label("Convirtiendo…", "Converting…"));
    unsafe {
        let _ = SetTimer(Some(hwnd), TIMER_CONVERSION, 320, None);
    }
    let strip = checked(hwnd, STRIP);
    Settings::set_strip_metadata(strip);
    let mut snapshot = state.snapshot.export_snapshot();
    snapshot.keep_exif = !strip;
    if size != snapshot.view_dimensions() {
        snapshot.apply_edit(EditOperation::Resize {
            size,
            options: ResizeOptions {
                ai: None,
                filter: ResampleFilter::Lanczos,
                linear_light: false,
                sharpen: false,
                dpi: None,
            },
        });
    }
    let completion = state.completion.clone();
    let hwnd_value = hwnd.0 as usize;
    let language = state.language;
    let worker = thread::Builder::new()
        .name("KGen image conversion".into())
        .spawn(move || {
            let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            let result = if initialized {
                snapshot
                    .export_copy_as(&path, &format)
                    .map(|()| path)
                    .map_err(|error| error.to_string())
            } else {
                Err(if language == Language::Spanish {
                    "No se pudo inicializar Windows Imaging Component en segundo plano.".into()
                } else {
                    "Windows Imaging Component could not be initialized on the background thread."
                        .into()
                })
            };
            if initialized {
                unsafe { CoUninitialize() };
            }
            if let Ok(mut slot) = completion.lock() {
                *slot = Some(result);
            }
            let target = HWND(hwnd_value as *mut _);
            unsafe {
                let _ = PostMessageW(Some(target), WM_CONVERSION_DONE, WPARAM(0), LPARAM(0));
            }
        });
    if let Err(error) = worker {
        finish_conversion(
            hwnd,
            state,
            Err(format!(
                "{} {error}",
                state.label(
                    "No se pudo iniciar la conversión.",
                    "Could not start the conversion."
                )
            )),
        );
    }
}

pub(super) fn conversion_tick(hwnd: HWND, state: &DialogState, animate: bool) {
    if !state.busy.get() {
        return;
    }
    let result = state
        .completion
        .try_lock()
        .ok()
        .and_then(|mut result| result.take());
    if let Some(result) = result {
        finish_conversion(hwnd, state, result);
    } else if animate {
        let dots = (state.dots.get() + 1) % 3;
        state.dots.set(dots);
        let label = state.label("Convirtiendo", "Converting");
        state.set_status(&format!("{label}{}", ".".repeat(dots + 1)));
    }
}

fn finish_conversion(hwnd: HWND, state: &DialogState, result: Result<PathBuf, String>) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_CONVERSION);
    }
    set_busy(hwnd, state, false);
    match result {
        Ok(path) => {
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let label = state.label("Guardado como", "Saved as");
            state.set_status(&format!("{label} {name}"));
        }
        Err(error) => state.set_status(&error),
    }
}

fn set_busy(hwnd: HWND, state: &DialogState, busy: bool) {
    state.busy.set(busy);
    let controls = state.controls.get();
    let focus = unsafe { GetFocus() };
    if busy && (focus == controls.formats || focus == controls.convert) {
        unsafe {
            let _ = SetFocus(Some(controls.close));
        }
    }
    for control in [controls.formats, controls.convert] {
        unsafe {
            let _ = EnableWindow(control, !busy);
            let _ = InvalidateRect(Some(control), None, false);
        }
    }
    state.enable_size(hwnd, !busy);
    if !busy && unsafe { GetActiveWindow() } == hwnd && (focus.0.is_null() || focus == hwnd) {
        unsafe {
            let _ = SetFocus(Some(controls.formats));
        }
    }
}

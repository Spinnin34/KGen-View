use super::*;
use crate::{
    imaging::{ExportFormat, ImageDocument},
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

pub(super) const CLIENT: (i32, i32) = (448, 276);
const STRIP: i32 = 103;
pub(super) const TIMER_CONVERSION: usize = 17;
pub(super) const WM_CONVERSION_DONE: u32 = WM_APP + 16;
pub const WM_CONVERSION_CLOSED: u32 = WM_APP + 17;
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
            [8, 92, 432, 98],
        );
        d.checkbox(
            hwnd,
            STRIP,
            d.text(
                "Quitar datos EXIF y ubicación GPS",
                "Remove EXIF data and GPS location",
            ),
            Settings::strip_metadata(),
            [20, 152, 406, 24],
        );
        d.label(hwnd, 0, d.text("Formato", "Format"), [20, 121, 76, 21]);
        let labels: Vec<_> = self
            .formats
            .iter()
            .map(ExportFormat::filter_label)
            .collect();
        let items: Vec<_> = labels.iter().map(String::as_str).collect();
        let formats = d.combo(hwnd, 101, &items, self.initial_format, [96, 116, 330, 240]);
        let status = d.label(
            hwnd,
            102,
            d.text(
                "Se guardará una copia de la imagen.",
                "A copy of the image will be saved.",
            ),
            [12, 196, 424, 32],
        );
        d.divider(hwnd, 8, 228, 432);
        let convert = d.button(
            hwnd,
            ACCEPT,
            d.text("Convertir", "Convert"),
            BS_DEFPUSHBUTTON,
            [232, 236, 98, 29],
        );
        let close = d.button(
            hwnd,
            CANCEL,
            d.text("Cerrar", "Close"),
            BS_PUSHBUTTON,
            [338, 236, 98, 29],
        );
        self.controls.set(Controls {
            formats,
            convert,
            close,
            status,
        });
        formats
    }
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
    if !busy && unsafe { GetActiveWindow() } == hwnd && (focus.0.is_null() || focus == hwnd) {
        unsafe {
            let _ = SetFocus(Some(controls.formats));
        }
    }
}

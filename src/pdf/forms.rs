//! Changes to form fields through the form filler of PDFium, as if the reader clicked and typed.
//!
//! `pdfium-render` only replaces the stored value. That leaves the old text on the page and gives
//! check boxes a state that does not exist, so their mark disappears. It does not expose its
//! handles either, so everything here works on a copy in memory, that replaces the document after an edit.

use std::{
    ffi::{CString, c_char, c_int, c_ulong, c_void},
    ptr,
    sync::OnceLock,
};

use windows::{
    Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
    core::{PCSTR, s, w},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FieldEdit {
    Text(String),
    /// Check boxes and radio buttons.
    Click,
    /// Position in a list or a drop-down.
    Choose(usize),
}

type Handle = *mut c_void;
type Mouse = unsafe extern "C" fn(Handle, Handle, c_int, f64, f64) -> c_int;

struct Api {
    load_document: unsafe extern "C" fn(*const c_void, usize, *const c_char) -> Handle,
    close_document: unsafe extern "C" fn(Handle),
    init_form: unsafe extern "C" fn(Handle, *mut FormInfo) -> Handle,
    exit_form: unsafe extern "C" fn(Handle),
    load_page: unsafe extern "C" fn(Handle, c_int) -> Handle,
    close_page: unsafe extern "C" fn(Handle),
    after_load: unsafe extern "C" fn(Handle, Handle),
    before_close: unsafe extern "C" fn(Handle, Handle),
    mouse_move: Mouse,
    button_down: Mouse,
    button_up: Mouse,
    select_all: unsafe extern "C" fn(Handle, Handle) -> c_int,
    replace: unsafe extern "C" fn(Handle, Handle, *const u16),
    choose: unsafe extern "C" fn(Handle, Handle, c_int, c_int) -> c_int,
    kill_focus: unsafe extern "C" fn(Handle) -> c_int,
    save: unsafe extern "C" fn(Handle, *mut FileWrite, c_ulong) -> c_int,
    annotation: unsafe extern "C" fn(Handle, c_int) -> Handle,
    close_annotation: unsafe extern "C" fn(Handle),
    is_checked: unsafe extern "C" fn(Handle, Handle) -> c_int,
}

/// The library is already loaded by `pdfium-render`.
#[expect(
    clippy::missing_transmute_annotations,
    reason = "each field of `Api` gives the type"
)]
fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let module = unsafe { GetModuleHandleW(w!("pdfium.dll")) }.ok()?;
        let find = |name: PCSTR| unsafe { GetProcAddress(module, name) };
        // SAFETY: the types follow the headers of the PDFium version that the app distributes.
        macro_rules! function {
            ($name:literal) => {
                unsafe { std::mem::transmute(find(s!($name))?) }
            };
        }
        Some(Api {
            load_document: function!("FPDF_LoadMemDocument64"),
            close_document: function!("FPDF_CloseDocument"),
            init_form: function!("FPDFDOC_InitFormFillEnvironment"),
            exit_form: function!("FPDFDOC_ExitFormFillEnvironment"),
            load_page: function!("FPDF_LoadPage"),
            close_page: function!("FPDF_ClosePage"),
            after_load: function!("FORM_OnAfterLoadPage"),
            before_close: function!("FORM_OnBeforeClosePage"),
            mouse_move: function!("FORM_OnMouseMove"),
            button_down: function!("FORM_OnLButtonDown"),
            button_up: function!("FORM_OnLButtonUp"),
            select_all: function!("FORM_SelectAllText"),
            replace: function!("FORM_ReplaceSelection"),
            choose: function!("FORM_SetIndexSelected"),
            kill_focus: function!("FORM_ForceToKillFocus"),
            save: function!("FPDF_SaveAsCopy"),
            annotation: function!("FPDFPage_GetAnnot"),
            close_annotation: function!("FPDFPage_CloseAnnot"),
            is_checked: function!("FPDFAnnot_IsChecked"),
        })
    })
    .as_ref()
    .ok_or_else(|| "Esta versión de PDFium no puede editar formularios.".to_owned())
}

/// `FPDF_FORMFILLINFO` version 1, with the page after it for the callbacks. PDFium checks the
/// callbacks that are missing.
#[repr(C)]
struct FormInfo {
    version: c_int,
    release: usize,
    invalidate: unsafe extern "C" fn(*mut FormInfo, Handle, f64, f64, f64, f64),
    output_selected_rect: usize,
    set_cursor: unsafe extern "C" fn(*mut FormInfo, c_int),
    set_timer: unsafe extern "C" fn(*mut FormInfo, c_int, usize) -> c_int,
    kill_timer: unsafe extern "C" fn(*mut FormInfo, c_int),
    get_local_time: usize,
    on_change: usize,
    get_page: unsafe extern "C" fn(*mut FormInfo, Handle, c_int) -> Handle,
    get_current_page: unsafe extern "C" fn(*mut FormInfo, Handle) -> Handle,
    get_rotation: unsafe extern "C" fn(*mut FormInfo, Handle) -> c_int,
    /// Named actions, focus, links and scripts, and the fields of version 2.
    others: [usize; 48],
    page: Handle,
}

unsafe extern "C" fn invalidate(_: *mut FormInfo, _: Handle, _: f64, _: f64, _: f64, _: f64) {}
unsafe extern "C" fn set_cursor(_: *mut FormInfo, _: c_int) {}
unsafe extern "C" fn set_timer(_: *mut FormInfo, _: c_int, _: usize) -> c_int {
    1
}
unsafe extern "C" fn kill_timer(_: *mut FormInfo, _: c_int) {}
unsafe extern "C" fn get_page(info: *mut FormInfo, _: Handle, _: c_int) -> Handle {
    unsafe { (*info).page }
}
unsafe extern "C" fn get_current_page(info: *mut FormInfo, _: Handle) -> Handle {
    unsafe { (*info).page }
}
unsafe extern "C" fn get_rotation(_: *mut FormInfo, _: Handle) -> c_int {
    0
}

#[repr(C)]
struct FileWrite {
    version: c_int,
    write: unsafe extern "C" fn(*mut FileWrite, *const c_void, c_ulong) -> c_int,
    bytes: Vec<u8>,
}

unsafe extern "C" fn write(file: *mut FileWrite, data: *const c_void, size: c_ulong) -> c_int {
    if size > 0 {
        // SAFETY: PDFium passes a valid block and the same pointer that `save` received.
        unsafe {
            (*file)
                .bytes
                .extend_from_slice(std::slice::from_raw_parts(data.cast(), size as usize));
        }
    }
    1
}

/// Closes everything in the order that PDFium needs.
struct Session<'a> {
    api: &'a Api,
    document: Handle,
    form: Handle,
    page: Handle,
    info: Box<FormInfo>,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.page.is_null() {
                (self.api.before_close)(self.page, self.form);
                (self.api.close_page)(self.page);
            }
            self.info.page = ptr::null_mut();
            if !self.form.is_null() {
                (self.api.exit_form)(self.form);
            }
            (self.api.close_document)(self.document);
        }
    }
}

impl<'a> Session<'a> {
    /// # Safety
    ///
    /// Only the thread that calls PDFium can use it, and `bytes` has to outlive the session.
    unsafe fn open(bytes: &[u8], password: Option<&str>, page: usize) -> Option<Session<'a>> {
        let api = api().ok()?;
        let password = password.map(CString::new).transpose().ok()?;
        let index = c_int::try_from(page).ok()?;
        unsafe {
            let document = (api.load_document)(
                bytes.as_ptr().cast(),
                bytes.len(),
                password.as_ref().map_or(ptr::null(), |text| text.as_ptr()),
            );
            if document.is_null() {
                return None;
            }
            let mut session = Session {
                api,
                document,
                form: ptr::null_mut(),
                page: ptr::null_mut(),
                info: Box::new(FormInfo {
                    version: 1,
                    release: 0,
                    invalidate,
                    output_selected_rect: 0,
                    set_cursor,
                    set_timer,
                    kill_timer,
                    get_local_time: 0,
                    on_change: 0,
                    get_page,
                    get_current_page,
                    get_rotation,
                    others: [0; 48],
                    page: ptr::null_mut(),
                }),
            };
            session.form = (api.init_form)(document, &mut *session.info);
            if session.form.is_null() {
                return None;
            }
            session.page = (api.load_page)(document, index);
            if session.page.is_null() {
                return None;
            }
            session.info.page = session.page;
            (api.after_load)(session.page, session.form);
            Some(session)
        }
    }
}

/// Which of these annotations of a page are boxes with a mark. `pdfium-render` only knows the
/// boxes whose mark is called "Yes".
pub(super) fn checked(bytes: &[u8], page: usize, annotations: &[usize]) -> Option<Vec<bool>> {
    // SAFETY: only the PDF worker thread calls PDFium. `session` keeps the handles valid, and
    // `bytes` outlives it.
    unsafe {
        let session = Session::open(bytes, None, page)?;
        annotations
            .iter()
            .map(|index| {
                let index = c_int::try_from(*index).ok()?;
                let annotation = (session.api.annotation)(session.page, index);
                if annotation.is_null() {
                    return None;
                }
                let checked = (session.api.is_checked)(session.form, annotation) != 0;
                (session.api.close_annotation)(annotation);
                Some(checked)
            })
            .collect()
    }
}

/// Edits the field at a point of the page, in user space, and returns the new document.
pub(super) fn edit(
    bytes: &[u8],
    password: Option<&str>,
    page: usize,
    (x, y): (f32, f32),
    edit: &FieldEdit,
) -> Result<Vec<u8>, String> {
    let failed = || "No se pudo editar el campo del formulario.".to_owned();
    let api = api()?;
    let (x, y) = (f64::from(x), f64::from(y));
    // SAFETY: only the PDF worker thread calls PDFium. `session` keeps the handles valid, and
    // `bytes` outlives it.
    unsafe {
        let session = Session::open(bytes, password, page).ok_or_else(failed)?;
        let (form, page) = (session.form, session.page);
        (api.mouse_move)(form, page, 0, x, y);
        let pressed = (api.button_down)(form, page, 0, x, y);
        (api.button_up)(form, page, 0, x, y);
        if pressed == 0 {
            return Err(failed());
        }
        match edit {
            FieldEdit::Click => {}
            FieldEdit::Text(value) => {
                // PDFium separates the lines of a field with a carriage return.
                let value = value.replace("\r\n", "\r").replace('\n', "\r");
                let units: Vec<u16> = value.encode_utf16().chain([0]).collect();
                (api.select_all)(form, page);
                (api.replace)(form, page, units.as_ptr());
            }
            FieldEdit::Choose(index) => {
                let index = c_int::try_from(*index).map_err(|_| failed())?;
                if (api.choose)(form, page, index, 1) == 0 {
                    return Err(failed());
                }
            }
        }
        // The value is stored when the field loses the focus.
        (api.kill_focus)(form);
        let mut file = FileWrite {
            version: 1,
            write,
            bytes: Vec::with_capacity(bytes.len() + 4096),
        };
        if (api.save)(session.document, &mut file, 0) == 0 || file.bytes.is_empty() {
            return Err(failed());
        }
        Ok(file.bytes)
    }
}

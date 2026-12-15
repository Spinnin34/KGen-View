use super::*;
use crate::settings::CaptureHotkey;
use windows::Win32::UI::Controls::{
    HKM_GETHOTKEY, HKM_SETHOTKEY, HOTKEY_CLASS, HOTKEYF_ALT, HOTKEYF_CONTROL, HOTKEYF_SHIFT,
    ICC_HOTKEY_CLASS, INITCOMMONCONTROLSEX, InitCommonControlsEx,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};

pub(super) const CLIENT: (i32, i32) = (408, 204);
const KEYS: i32 = 1001;
const WINDOWS: i32 = 1002;
const STATUS: i32 = 1003;

pub(super) struct Panel {
    initial: CaptureHotkey,
    result: Option<CaptureHotkey>,
}

fn flags(value: u32, pairs: [(u32, u32); 3]) -> u32 {
    pairs
        .into_iter()
        .filter(|(mask, _)| value & mask != 0)
        .fold(0, |bits, (_, flag)| bits | flag)
}
const MODIFIERS: [(u32, u32); 3] = [(1, HOTKEYF_ALT), (2, HOTKEYF_CONTROL), (4, HOTKEYF_SHIFT)];

// Keep the native hotkey editor's keyboard handling and draw its value
// with the same input background and font as the other image tools.
unsafe extern "system" fn key_field(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    style: usize,
) -> LRESULT {
    let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    if matches!(msg, WM_PAINT | WM_PRINTCLIENT) {
        unsafe {
            let dc = if msg == WM_PAINT {
                GetDC(Some(hwnd))
            } else {
                HDC(wp.0 as *mut _)
            };
            let saved = SaveDC(dc);
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            let dark = style & 1 != 0;
            SetDCBrushColor(dc, colors(dark).1);
            FillRect(dc, &rect, HBRUSH(GetStockObject(DC_BRUSH).0));
            let font = send(hwnd, WM_GETFONT, 0);
            if font != 0 {
                SelectObject(dc, HGDIOBJ(font as *mut _));
            }
            SetTextColor(dc, COLORREF(if dark { 0xeeeeee } else { 0x1b1b1b }));
            SetBkMode(dc, TRANSPARENT);
            let code = send(hwnd, HKM_GETHOTKEY, 0) as u32;
            let key = CaptureHotkey {
                key: code & 255,
                modifiers: flags(code >> 8, MODIFIERS.map(|(a, b)| (b, a))),
            };
            let spanish = style & 2 != 0;
            let value = if key.key == 0 {
                if spanish {
                    "Pulsa las teclas"
                } else {
                    "Press keys"
                }
                .to_owned()
            } else {
                crate::platform::screenshot::hotkey_text(key, spanish)
            };
            rect.left += rect.bottom / 4;
            DrawTextW(
                dc,
                &mut value.encode_utf16().collect::<Vec<_>>(),
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            let _ = RestoreDC(dc, saved);
            if msg == WM_PAINT {
                ReleaseDC(Some(hwnd), dc);
            }
        }
    }
    result
}

impl Panel {
    pub(super) fn create(&self, hwnd: HWND, d: &Dialog) -> HWND {
        d.group(
            hwnd,
            d.text("Teclas de acceso directo", "Shortcut keys"),
            [8, 8, 392, 106],
        );
        d.label(
            hwnd,
            0,
            d.text("Combinación", "Shortcut"),
            [20, 37, 106, 20],
        );
        let input = d.control(
            hwnd,
            KEYS,
            HOTKEY_CLASS,
            "",
            WS_TABSTOP | WS_BORDER,
            [132, 32, 254, 26],
        );
        unsafe {
            let _ = SetWindowSubclass(
                input,
                Some(key_field),
                1,
                usize::from(d.dark) | (usize::from(d.language == Language::Spanish) << 1),
            );
        }
        let code = self.initial.key & 0xff | (flags(self.initial.modifiers, MODIFIERS) << 8);
        send(input, HKM_SETHOTKEY, code as usize);
        d.checkbox(
            hwnd,
            WINDOWS,
            d.text("Incluir la tecla Windows", "Include Windows key"),
            self.initial.modifiers & 8 != 0,
            [132, 70, 254, 23],
        );
        d.label(
            hwnd,
            STATUS,
            d.text(
                "Pulsa las teclas en el campo para cambiar el atajo.",
                "Press the keys in the field to change the shortcut.",
            ),
            [12, 123, 384, 22],
        );
        d.divider(hwnd, 8, 151, 392);
        d.button(
            hwnd,
            ACCEPT,
            d.text("Guardar", "Save"),
            BS_DEFPUSHBUTTON,
            [192, 163, 98, 29],
        );
        d.button(
            hwnd,
            CANCEL,
            d.text("Cancelar", "Cancel"),
            BS_PUSHBUTTON,
            [298, 163, 98, 29],
        );
        Self::preview(hwnd, d, self.initial);
        input
    }
    fn preview(hwnd: HWND, d: &Dialog, key: CaptureHotkey) {
        let label = d.text("Atajo", "Shortcut");
        let text = crate::platform::screenshot::hotkey_text(key, d.language == Language::Spanish);
        set_text(control(hwnd, STATUS), &format!("{label}   {text}"));
    }
    pub(super) fn command(&mut self, hwnd: HWND, d: &Dialog, id: i32) -> bool {
        if !matches!(id, KEYS | WINDOWS | ACCEPT) {
            return false;
        }
        let input = control(hwnd, KEYS);
        let code = send(input, HKM_GETHOTKEY, 0) as u32;
        let key = code & 255;
        if key == 0 || key == 0x7b {
            set_text(
                control(hwnd, STATUS),
                d.text(
                    "Elige una tecla disponible distinta de F12.",
                    "Choose an available key other than F12.",
                ),
            );
            if id == ACCEPT {
                unsafe {
                    let _ = SetFocus(Some(input));
                }
            }
            return false;
        }
        let modifiers = flags(code >> 8, MODIFIERS.map(|(a, b)| (b, a)))
            | if checked(hwnd, WINDOWS) { 8 } else { 0 };
        let hotkey = CaptureHotkey { key, modifiers };
        if steals_typing(hotkey) {
            set_text(
                control(hwnd, STATUS),
                d.text(
                    "Añade Ctrl, Alt o Windows para poder seguir escribiendo.",
                    "Add Ctrl, Alt or Windows so you can keep typing.",
                ),
            );
            if id == ACCEPT {
                unsafe {
                    let _ = SetFocus(Some(input));
                }
            }
            return false;
        }
        if id != ACCEPT {
            Self::preview(hwnd, d, hotkey);
            return false;
        }
        self.result = Some(hotkey);
        true
    }
}

/// A global shortcut takes its key away from every program. Letters, digits,
/// the space bar and punctuation need a modifier other than Shift.
fn steals_typing(hotkey: CaptureHotkey) -> bool {
    hotkey.modifiers & !4 == 0
        && matches!(hotkey.key, 0x08..=0x28 | 0x2d..=0x2e | 0x30..=0x5a | 0x60..=0x6f | 0xba..=0xe2)
}

#[test]
fn typing_keys_need_a_modifier() {
    let hotkey = |key, modifiers| CaptureHotkey { key, modifiers };
    assert!(steals_typing(hotkey(0x53, 0)) && steals_typing(hotkey(0x53, 4)));
    assert!(!steals_typing(hotkey(0x53, 12)) && !steals_typing(hotkey(0x53, 2)));
    // Print Screen and the function keys are fine on their own.
    assert!(!steals_typing(hotkey(0x2c, 0)) && !steals_typing(hotkey(0x77, 0)));
}

pub fn choose_hotkey(
    owner: HWND,
    initial: CaptureHotkey,
    language: Language,
    dark: bool,
) -> Result<Option<CaptureHotkey>, String> {
    let controls = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_HOTKEY_CLASS,
    };
    if !unsafe { InitCommonControlsEx(&controls) }.as_bool() {
        return Err("No se pudo inicializar el control de atajos.".into());
    }
    let title = if language == Language::Spanish {
        "Atajo de captura"
    } else {
        "Capture shortcut"
    };
    let (hwnd, dialog, focus) = create(
        owner,
        language,
        dark,
        title,
        Body::Shortcut(Panel {
            initial,
            result: None,
        }),
        false,
    )
    .ok_or("No se pudo abrir la ventana de atajos.")?;
    unsafe {
        if focus.0.is_null() {
            let _ = DestroyWindow(hwnd);
            return Err("No se pudo crear el control de atajos.".into());
        }
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(focus));
        let mut msg = MSG::default();
        let mut error = None;
        while IsWindow(Some(hwnd)).as_bool() {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                0 => {
                    PostQuitMessage(msg.wParam.0 as i32);
                    break;
                }
                -1 => {
                    error = Some(windows::core::Error::from_thread().to_string());
                    break;
                }
                _ => {}
            }
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if IsWindow(Some(hwnd)).as_bool() {
            close_dialog(hwnd);
        }
        let _ = EnableWindow(owner, true);
        let _ = SetForegroundWindow(owner);
        if let Some(error) = error {
            return Err(error);
        }
    }
    match &*dialog.body.borrow() {
        Body::Shortcut(panel) => Ok(panel.result),
        _ => Ok(None),
    }
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn shared_dialogs_preserve_shortcut_and_format_selection() {
    unsafe {
        use windows::Win32::System::Com::*;
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_HOTKEY_CLASS,
        };
        assert!(InitCommonControlsEx(&controls).as_bool());
        let owner = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("test"),
            WS_POPUP,
            0,
            0,
            900,
            700,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let doc = crate::imaging::ImageDocument::decode(std::path::Path::new(
            "resources/kgen-view-logo.png",
        ))
        .unwrap();
        for dark in [true, false] {
            let (hwnd, dialog, _) = create(
                owner,
                Language::Spanish,
                dark,
                "Atajo de captura",
                Body::Shortcut(Panel {
                    initial: CaptureHotkey {
                        key: 83,
                        modifiers: 12,
                    },
                    result: None,
                }),
                false,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, SW_SHOW);
            assert!(checked(hwnd, WINDOWS));
            SendMessageW(hwnd, WM_COMMAND, Some(WPARAM(1)), None);
            if let Body::Shortcut(p) = &*dialog.body.borrow() {
                assert_eq!(
                    p.result,
                    Some(CaptureHotkey {
                        key: 83,
                        modifiers: 12
                    })
                );
            }
            let hwnd = conversion_dialog::show(
                owner,
                dark,
                Language::Spanish,
                &doc,
                crate::imaging::ImageDocument::available_export_formats().unwrap(),
                1,
            )
            .unwrap();

            assert!(send(control(hwnd, 101), CB_GETCOUNT, 0) > 1);
            assert_eq!(selected(hwnd, 101), 1);
            DestroyWindow(hwnd).unwrap();
        }
        DestroyWindow(owner).unwrap();
        CoUninitialize();
    }
}

//! A single line of text, with the same look as the other tools.
use super::*;
use windows::Win32::UI::Controls::EM_SETPASSWORDCHAR;

pub(super) const CLIENT: (i32, i32) = (420, 104);
pub(super) const FIELD: i32 = 1101;

pub(super) struct Panel {
    initial: String,
    secret: bool,
    pub(super) result: Option<String>,
}

impl Panel {
    pub(super) fn create(&self, hwnd: HWND, d: &Dialog) -> HWND {
        let field = d.input(hwnd, FIELD, &self.initial, [14, 16, 392, 26]);
        // Names, tags and PDF searches can be longer than a number field.
        send(field, EM_SETLIMITTEXT, 0);
        if self.secret {
            send(field, EM_SETPASSWORDCHAR, usize::from('\u{2022}' as u16));
        }
        // Start with the current value selected, ready to be replaced.
        unsafe { SendMessageW(field, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))) };
        d.divider(hwnd, 8, 56, 404);
        d.button(
            hwnd,
            ACCEPT,
            d.text("Aceptar", "OK"),
            BS_DEFPUSHBUTTON,
            [204, 66, 98, 29],
        );
        d.button(
            hwnd,
            CANCEL,
            d.text("Cancelar", "Cancel"),
            BS_PUSHBUTTON,
            [310, 66, 98, 29],
        );
        field
    }

    pub(super) fn command(&mut self, hwnd: HWND, id: i32) -> bool {
        if id != ACCEPT {
            return false;
        }
        self.result = Some(value(hwnd, FIELD));
        true
    }
}

/// Asks for one line of text. `None` means the user cancelled.
pub fn prompt(
    owner: HWND,
    language: Language,
    dark: bool,
    title: &str,
    initial: &str,
    secret: bool,
) -> Option<String> {
    let body = Body::Prompt(Panel {
        initial: initial.to_owned(),
        secret,
        result: None,
    });
    let (hwnd, dialog, focus) = create(owner, language, dark, title, body, false)?;
    run_modal(hwnd, owner, focus).ok()?;
    match &mut *dialog.body.borrow_mut() {
        Body::Prompt(panel) => panel.result.take(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn enter_accepts_and_escape_cancels() -> windows::core::Result<()> {
        let owner = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("owner"),
                WS_POPUP | WS_VISIBLE,
                300,
                300,
                600,
                400,
                None,
                None,
                None,
                None,
            )?
        };
        for (key, expected) in [(VK_RETURN, Some("page 3")), (VK_ESCAPE, None)] {
            let typist = std::thread::spawn(move || {
                for _ in 0..200 {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    unsafe {
                        if let Ok(window) = FindWindowW(CLASS, None)
                            && let Ok(edit) = GetDlgItem(Some(window), FIELD)
                        {
                            let key = WPARAM(usize::from(key.0));
                            return PostMessageW(Some(edit), WM_KEYDOWN, key, LPARAM(0));
                        }
                    }
                }
                Ok(())
            });
            let answer = prompt(owner, Language::English, true, "Test", "page 3", false);
            assert_eq!(answer.as_deref(), expected);
            assert!(unsafe { IsWindowEnabled(owner) }.as_bool());
            typist.join().expect("typist thread")?;
        }
        unsafe { DestroyWindow(owner) }
    }
}

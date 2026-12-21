//! Color sliders. The viewer previews every change and stores it on accept.
use super::histogram::{TBM_GETPOS, prepare_sliders, set_slider};
use super::*;
use crate::imaging::ColorAdjust;
use windows::Win32::UI::Controls::{
    TBM_SETPAGESIZE, TBM_SETRANGEMAX, TBM_SETRANGEMIN, TBS_NOTICKS, TRACKBAR_CLASSW,
};

pub(super) const CLIENT: (i32, i32) = (440, 220);
const SLIDERS: i32 = 400;
const VALUES: i32 = 410;
const RESET: i32 = 420;

#[derive(Default)]
pub(super) struct Panel {
    values: [i32; 4],
}

impl Panel {
    pub fn create(&mut self, hwnd: HWND, d: &Dialog) -> HWND {
        prepare_sliders();
        let captions = [
            d.text("Brillo", "Brightness"),
            d.text("Contraste", "Contrast"),
            d.text("Saturación", "Saturation"),
            d.text("Gamma", "Gamma"),
        ];
        d.group(
            hwnd,
            d.text("Corrección de color", "Color correction"),
            [8, 8, 424, 152],
        );
        let mut first = HWND::default();
        for (i, caption) in captions.iter().enumerate() {
            let (id, y) = (i as i32, 36 + i as i32 * 29);
            d.label(hwnd, 0, caption, [20, y + 3, 88, 20]);
            let slider = d.control(
                hwnd,
                SLIDERS + id,
                TRACKBAR_CLASSW,
                caption,
                WS_TABSTOP | WINDOW_STYLE(TBS_NOTICKS),
                [110, y, 256, 26],
            );
            if d.dark {
                paint::install_trackbar(slider);
            }
            unsafe {
                SendMessageW(slider, TBM_SETRANGEMIN, Some(WPARAM(0)), Some(LPARAM(-100)));
                SendMessageW(slider, TBM_SETRANGEMAX, Some(WPARAM(1)), Some(LPARAM(100)));
                SendMessageW(slider, TBM_SETPAGESIZE, Some(WPARAM(0)), Some(LPARAM(10)));
            }
            // Right aligned, so the numbers line up.
            d.control(
                hwnd,
                VALUES + id,
                w!("STATIC"),
                "",
                SS_NOPREFIX | WINDOW_STYLE(2),
                [370, y + 3, 48, 20],
            );
            if i == 0 {
                first = slider;
            }
        }
        self.reset(hwnd);
        d.divider(hwnd, 8, 172, 424);
        d.button(
            hwnd,
            RESET,
            d.text("Restablecer", "Reset"),
            BS_PUSHBUTTON,
            [12, 182, 98, 29],
        );
        d.button(
            hwnd,
            ACCEPT,
            d.text("Aplicar", "Apply"),
            BS_DEFPUSHBUTTON,
            [224, 182, 98, 29],
        );
        d.button(
            hwnd,
            CANCEL,
            d.text("Cancelar", "Cancel"),
            BS_PUSHBUTTON,
            [330, 182, 98, 29],
        );
        first
    }

    pub fn value(&self) -> ColorAdjust {
        ColorAdjust {
            brightness: self.values[0] as i16,
            contrast: self.values[1] as i16,
            saturation: self.values[2] as i16,
            gamma: gamma(self.values[3]),
        }
    }

    /// Returns the notification for the viewer.
    pub fn command(&mut self, hwnd: HWND, id: i32) -> Option<isize> {
        match id {
            ACCEPT => Some(APPLY_ADJUST),
            RESET => {
                self.reset(hwnd);
                Some(PREVIEW_ADJUST)
            }
            _ => None,
        }
    }

    pub fn interact(&mut self, hwnd: HWND, d: &Dialog, message: u32, lparam: LPARAM) {
        if message != WM_HSCROLL {
            return;
        }
        for (i, value) in self.values.iter_mut().enumerate() {
            let slider = control(hwnd, SLIDERS + i as i32);
            if slider.0 as isize == lparam.0 {
                let position = (send(slider, TBM_GETPOS, 0) as i32).clamp(-100, 100);
                if position != *value {
                    *value = position;
                    show(hwnd, i, position);
                    d.notify(hwnd, PREVIEW_ADJUST);
                }
            }
        }
    }

    fn reset(&mut self, hwnd: HWND) {
        self.values = [0; 4];
        for i in 0..4 {
            set_slider(control(hwnd, SLIDERS + i as i32), 0);
            show(hwnd, i, 0);
        }
    }
}

/// The middle of the slider is 1.00, with 0.25 and 4.00 at the ends.
fn gamma(position: i32) -> u16 {
    (2f32.powf(position as f32 / 50.0) * 100.0).round() as u16
}

fn show(hwnd: HWND, index: usize, position: i32) {
    let text = if index == 3 {
        format!("{:.2}", f32::from(gamma(position)) / 100.0)
    } else {
        format!("{position:+}").replace("+0", "0")
    };
    set_text(control(hwnd, VALUES + index as i32), &text);
}

#[test]
fn gamma_slider_is_neutral_in_the_middle() {
    assert_eq!([-100, 0, 100].map(gamma), [25, 100, 400]);
}

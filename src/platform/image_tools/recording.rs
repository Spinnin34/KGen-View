use super::*;
use crate::{platform::screenshot::Folder, settings::RecordingSettings};

pub(super) const CLIENT: (i32, i32) = (428, 374);
const QUALITY: i32 = 1101;
const RESOLUTION: i32 = 1102;
const RATE: i32 = 1103;
const CODEC: i32 = 1104;
const MICROPHONE: i32 = 1105;
const SYSTEM: i32 = 1106;
const CURSOR: i32 = 1107;
const FOLDER: i32 = 1108;
const CHOOSE: i32 = 1109;
const ESTIMATE: i32 = 1110;
/// Position of the GIF format in its list.
const GIF: usize = 2;
const SS_PATHELLIPSIS: WINDOW_STYLE = WINDOW_STYLE(0x8000);

pub(super) struct Panel {
    initial: RecordingSettings,
    screen: (u32, u32),
}

impl Panel {
    fn new(screen: (u32, u32)) -> Self {
        Self {
            initial: RecordingSettings::load(),
            screen,
        }
    }

    pub(super) fn create(&self, hwnd: HWND, d: &Dialog) -> HWND {
        let settings = &self.initial;
        d.group(hwnd, d.text("Vídeo", "Video"), [8, 8, 412, 154]);
        let row = |index: i32, label: &str, id: i32, items: &[&str], selected: usize| {
            let y = 32 + index * 31;
            d.label(hwnd, 0, label, [20, y + 4, 116, 20]);
            d.combo(hwnd, id, items, selected, [140, y, 266, 200])
        };
        let quality = row(
            0,
            d.text("Calidad", "Quality"),
            QUALITY,
            &[
                d.text("Compacta", "Compact"),
                d.text("Equilibrada (recomendada)", "Balanced (recommended)"),
                d.text("Alta", "High"),
                d.text("Máxima", "Maximum"),
            ],
            settings.quality,
        );
        row(
            1,
            d.text("Resolución", "Resolution"),
            RESOLUTION,
            &[
                d.text("Original de la pantalla", "Original screen size"),
                "1440p",
                "1080p",
                "720p",
            ],
            settings.resolution,
        );
        let rates = RecordingSettings::FRAME_RATES.map(|rate| format!("{rate} fps"));
        row(
            2,
            d.text("Fotogramas", "Frame rate"),
            RATE,
            &rates.each_ref().map(String::as_str),
            RecordingSettings::FRAME_RATES
                .iter()
                .position(|rate| *rate == settings.fps)
                .unwrap_or(1),
        );
        row(
            3,
            d.text("Formato", "Format"),
            CODEC,
            &[
                d.text("H.264 (más compatible)", "H.264 (most compatible)"),
                d.text("HEVC (ocupa menos)", "HEVC (smaller files)"),
                d.text("GIF (clips cortos sin sonido)", "GIF (short silent clips)"),
            ],
            if settings.gif {
                GIF
            } else {
                usize::from(settings.hevc)
            },
        );
        d.group(
            hwnd,
            d.text("Sonido y cursor", "Sound and pointer"),
            [8, 170, 412, 76],
        );
        for (id, text, checked, x, y) in [
            (
                MICROPHONE,
                d.text("Grabar mi micrófono", "Record my microphone"),
                settings.microphone,
                20,
                191,
            ),
            (
                SYSTEM,
                d.text("Grabar el sonido del PC", "Record PC sound"),
                settings.system_audio,
                214,
                191,
            ),
            (
                CURSOR,
                d.text("Mostrar el cursor", "Show the pointer"),
                settings.cursor,
                20,
                216,
            ),
        ] {
            d.checkbox(hwnd, id, text, checked, [x, y, 192, 23]);
        }
        d.group(hwnd, d.text("Carpeta", "Folder"), [8, 254, 412, 50]);
        d.control(
            hwnd,
            FOLDER,
            w!("STATIC"),
            &folder_text(),
            SS_NOPREFIX | SS_PATHELLIPSIS,
            [20, 277, 278, 20],
        );
        d.button(
            hwnd,
            CHOOSE,
            d.text("Cambiar...", "Change..."),
            BS_PUSHBUTTON,
            [308, 271, 98, 26],
        );
        d.label(hwnd, ESTIMATE, "", [12, 311, 404, 18]);
        d.divider(hwnd, 8, 332, 412);
        d.button(
            hwnd,
            ACCEPT,
            d.text("Guardar", "Save"),
            BS_DEFPUSHBUTTON,
            [212, 339, 98, 29],
        );
        d.button(
            hwnd,
            CANCEL,
            d.text("Cancelar", "Cancel"),
            BS_PUSHBUTTON,
            [318, 339, 98, 29],
        );
        self.estimate(hwnd, d);
        quality
    }

    fn read(&self, hwnd: HWND) -> RecordingSettings {
        let rate = selected(hwnd, RATE).min(RecordingSettings::FRAME_RATES.len() - 1);
        RecordingSettings {
            quality: selected(hwnd, QUALITY),
            resolution: selected(hwnd, RESOLUTION),
            fps: RecordingSettings::FRAME_RATES[rate],
            hevc: selected(hwnd, CODEC) == 1,
            gif: selected(hwnd, CODEC) == GIF,
            cursor: checked(hwnd, CURSOR),
            microphone: checked(hwnd, MICROPHONE),
            system_audio: checked(hwnd, SYSTEM),
        }
    }

    fn estimate(&self, hwnd: HWND, d: &Dialog) {
        let settings = self.read(hwnd);
        // GIF files have their own rate and quality.
        for id in [QUALITY, RATE, MICROPHONE, SYSTEM] {
            let _ = unsafe { EnableWindow(control(hwnd, id), !settings.gif) };
        }
        if settings.gif {
            let (width, height) = settings.gif_size(self.screen);
            let limit = d.text("un minuto como máximo", "one minute at most");
            let text = format!(
                "{width} × {height}   ·   {} fps   ·   {limit}",
                RecordingSettings::GIF_FPS
            );
            return set_text(control(hwnd, ESTIMATE), &text);
        }
        let (width, height) = settings.output_size(self.screen);
        let megabytes = u64::from(settings.bitrate(width, height)) * 60 / 8 / 1_000_000;
        let size = d.text("unos", "about");
        let rate = d.text(
            "MB por minuto con mucho movimiento",
            "MB per minute with heavy motion",
        );
        set_text(
            control(hwnd, ESTIMATE),
            &format!("{width} × {height}   ·   {size} {megabytes} {rate}"),
        );
    }

    /// Returns true when the settings were saved and the window can close.
    pub(super) fn command(&self, hwnd: HWND, d: &Dialog, id: i32) -> bool {
        match id {
            QUALITY | RESOLUTION | RATE | CODEC => self.estimate(hwnd, d),
            CHOOSE => match Folder::Recordings.choose(hwnd) {
                Ok(()) => set_text(control(hwnd, FOLDER), &folder_text()),
                Err(error) => set_text(control(hwnd, ESTIMATE), &error.message()),
            },
            ACCEPT => {
                self.read(hwnd).save();
                return true;
            }
            _ => {}
        }
        false
    }
}

fn folder_text() -> String {
    Folder::Recordings
        .path()
        .map_or_else(|error| error, |path| path.display().to_string())
}

fn title(language: Language) -> &'static str {
    if language == Language::Spanish {
        "Configurar grabación de pantalla"
    } else {
        "Screen recording settings"
    }
}

/// For the resident process, which keeps listening to the shortcuts meanwhile.
pub fn show_recording_settings(owner: HWND, language: Language, dark: bool) -> HWND {
    let body = Body::Recording(Panel::new(desktop(owner)));
    show_modeless(owner, language, dark, title(language), body)
}

/// For the viewer, where it blocks the window like the shortcut editor.
pub fn edit_recording_settings(owner: HWND, language: Language, dark: bool) -> Result<(), String> {
    let body = Body::Recording(Panel::new(desktop(owner)));
    let (hwnd, _dialog, focus) = create(owner, language, dark, title(language), body, false)
        .ok_or("No se pudo abrir la configuración de la grabación.")?;
    run_modal(hwnd, owner, focus)
}

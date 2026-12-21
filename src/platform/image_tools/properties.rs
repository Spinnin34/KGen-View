use super::*;

use crate::imaging::ExifSummary;
use windows::Win32::UI::Shell::ShellExecuteW;

pub(super) const CLIENT: (i32, i32) = (660, 594);
const EXIF_WIDTH: i32 = 372;
const OPEN_MAP: i32 = 420;
const FILE_NAME: i32 = 400;
const AUTHOR: i32 = 401;
const DESCRIPTION: i32 = 402;
const API_URL: i32 = 403;
const API_KEY: i32 = 404;

#[derive(Default)]
pub struct PropertiesData {
    pub file_name: String,
    pub folder: String,
    pub full_path: String,
    pub format: String,
    pub resolution: String,
    pub original_size: String,
    pub current_size: String,
    pub print_size: String,
    pub current_colors: String,
    pub unique_colors: String,
    pub disk_size: String,
    pub memory_size: String,
    pub folder_index: String,
    pub file_time: String,
    pub load_time: String,
    pub author: String,
    pub description: String,
    pub image_api_url: String,
    pub image_api_key: String,
    pub exif: ExifSummary,
}

pub struct PropertiesEdit {
    pub file_name: String,
    pub author: String,
    pub description: String,
    pub image_api_url: String,
    pub image_api_key: String,
}

pub(super) struct Panel {
    data: PropertiesData,
    pub result: Option<PropertiesEdit>,
}

impl Panel {
    pub fn new(data: PropertiesData) -> Self {
        Self { data, result: None }
    }

    /// Pictures with camera data get a second column.
    pub fn client(&self) -> (i32, i32) {
        if self.data.exif.is_empty() {
            CLIENT
        } else {
            (CLIENT.0 + EXIF_WIDTH, CLIENT.1)
        }
    }

    fn create_exif(&self, hwnd: HWND, d: &Dialog) {
        let exif = &self.data.exif;
        let left = CLIENT.0;
        d.group(
            hwnd,
            d.text("Cámara y ubicación (EXIF)", "Camera and location (EXIF)"),
            // As tall as the column beside it.
            [left, 5, EXIF_WIDTH - 8, 546],
        );
        let coordinate = |value: f64, positive: char, negative: char| {
            let side = if value < 0.0 { negative } else { positive };
            format!("{:.6}° {side}", value.abs())
        };
        let (latitude, longitude) = exif
            .position
            .map(|(latitude, longitude)| {
                (
                    coordinate(latitude, 'N', 'S'),
                    coordinate(
                        longitude,
                        'E',
                        if d.language == Language::Spanish {
                            'O'
                        } else {
                            'W'
                        },
                    ),
                )
            })
            .unwrap_or_default();
        let flash = match exif.flash {
            Some(true) => d.text("Disparado", "Fired"),
            Some(false) => d.text("No disparado", "Did not fire"),
            None => "",
        };
        for (index, (label, value)) in [
            (d.text("Cámara", "Camera"), exif.camera.as_str()),
            (d.text("Objetivo", "Lens"), &exif.lens),
            (d.text("Fecha de captura", "Date taken"), &exif.captured),
            (d.text("Exposición", "Exposure"), &exif.exposure),
            (d.text("Apertura", "Aperture"), &exif.aperture),
            (d.text("Sensibilidad", "Sensitivity"), &exif.iso),
            (
                d.text("Distancia focal", "Focal length"),
                &exif.focal_length,
            ),
            (d.text("Compensación", "Exposure bias"), &exif.bias),
            ("Flash", flash),
            ("Software", &exif.software),
            (d.text("Latitud", "Latitude"), &latitude),
            (d.text("Longitud", "Longitude"), &longitude),
            (d.text("Altitud", "Altitude"), &exif.altitude),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 25 + index as i32 * 25;
            d.label(hwnd, 0, label, [left + 12, y + 2, 118, 18]);
            d.control(
                hwnd,
                0,
                w!("EDIT"),
                if value.is_empty() { "—" } else { value },
                WS_TABSTOP | WINDOW_STYLE((ES_READONLY | ES_AUTOHSCROLL) as u32),
                [left + 132, y, 218, 19],
            );
        }
        let map = d.button(
            hwnd,
            OPEN_MAP,
            d.text("Abrir en el mapa", "Open in map"),
            BS_PUSHBUTTON,
            [left + 210, 516, 140, 25],
        );
        if exif.position.is_none() {
            let _ = unsafe { EnableWindow(map, false) };
        }
    }

    pub fn create(&self, hwnd: HWND, d: &Dialog) -> HWND {
        let data = &self.data;
        d.group(hwnd, d.text("Archivo", "File"), [8, 5, 644, 112]);
        d.group(
            hwnd,
            d.text("Datos de la imagen", "Image details"),
            [8, 121, 644, 270],
        );
        d.group(
            hwnd,
            d.text("Campos editables", "Editable fields"),
            [8, 395, 644, 156],
        );

        let filename = field(
            hwnd,
            d,
            FILE_NAME,
            d.text("Nombre de archivo", "File name"),
            &data.file_name,
            23,
            20,
            false,
            true,
        );
        field(
            hwnd,
            d,
            0,
            d.text("Carpeta", "Folder"),
            &data.folder,
            47,
            20,
            true,
            true,
        );
        field(
            hwnd,
            d,
            0,
            d.text("Ruta completa", "Full path"),
            &data.full_path,
            71,
            38,
            true,
            true,
        );
        for (index, (label, value)) in [
            (d.text("Formato", "Format"), &data.format),
            (d.text("Resolución", "Resolution"), &data.resolution),
            (
                d.text("Tamaño original", "Original size"),
                &data.original_size,
            ),
            (d.text("Tamaño actual", "Current size"), &data.current_size),
            (
                d.text("Tamaño de impresión", "Print size"),
                &data.print_size,
            ),
            (
                d.text("Formato de píxel", "Pixel format"),
                &data.current_colors,
            ),
            (
                d.text("Colores únicos", "Unique colors"),
                &data.unique_colors,
            ),
            (d.text("Tamaño en disco", "Disk size"), &data.disk_size),
            (
                d.text("Memoria decodificada", "Decoded memory"),
                &data.memory_size,
            ),
            (
                d.text("Posición en carpeta", "Folder position"),
                &data.folder_index,
            ),
            (
                d.text("Fecha del archivo", "File date and time"),
                &data.file_time,
            ),
            (d.text("Tiempo de carga", "Load time"), &data.load_time),
        ]
        .into_iter()
        .enumerate()
        {
            field(
                hwnd,
                d,
                0,
                label,
                value,
                141 + index as i32 * 20,
                19,
                true,
                false,
            );
        }
        field(
            hwnd,
            d,
            AUTHOR,
            d.text("Autor", "Author"),
            &data.author,
            413,
            20,
            false,
            true,
        );
        field(
            hwnd,
            d,
            DESCRIPTION,
            d.text("Descripción", "Description"),
            &data.description,
            437,
            38,
            false,
            true,
        );
        field(
            hwnd,
            d,
            API_URL,
            d.text("Enlace del catálogo API", "Catalog API URL"),
            &data.image_api_url,
            479,
            20,
            false,
            true,
        );
        field(
            hwnd,
            d,
            API_KEY,
            d.text("Clave de lectura KGen", "KGen read key"),
            &data.image_api_key,
            503,
            20,
            false,
            true,
        );
        if !data.exif.is_empty() {
            self.create_exif(hwnd, d);
        }
        // The buttons stay at the right edge, with or without the EXIF column.
        let right = self.client().0 - 8;
        d.button(
            hwnd,
            ACCEPT,
            d.text("Guardar", "Save"),
            BS_DEFPUSHBUTTON,
            [right - 194, 559, 90, 25],
        );
        d.button(
            hwnd,
            CANCEL,
            d.text("Cancelar", "Cancel"),
            BS_PUSHBUTTON,
            [right - 92, 559, 90, 25],
        );
        filename
    }

    pub fn command(&mut self, hwnd: HWND, id: i32) -> bool {
        if id == OPEN_MAP
            && let Some(position) = self.data.exif.position
        {
            let url = wide(&map_url(position));
            unsafe {
                ShellExecuteW(
                    Some(hwnd),
                    w!("open"),
                    PCWSTR(url.as_ptr()),
                    None,
                    None,
                    SW_SHOWNORMAL,
                );
            }
            return false;
        }
        if id != ACCEPT || self.result.is_some() {
            return false;
        }
        self.result = Some(PropertiesEdit {
            file_name: read(hwnd, FILE_NAME),
            author: read(hwnd, AUTHOR),
            description: read(hwnd, DESCRIPTION),
            image_api_url: read(hwnd, API_URL),
            image_api_key: read(hwnd, API_KEY),
        });
        true
    }
}

fn map_url((latitude, longitude): (f64, f64)) -> String {
    format!(
        "https://www.openstreetmap.org/?mlat={latitude:.6}&mlon={longitude:.6}#map=16/{latitude:.6}/{longitude:.6}"
    )
}

#[test]
fn map_link_keeps_sign_and_uses_decimal_points() {
    assert_eq!(
        map_url((-33.5, 151.25)),
        "https://www.openstreetmap.org/?mlat=-33.500000&mlon=151.250000#map=16/-33.500000/151.250000"
    );
}

fn field(
    hwnd: HWND,
    d: &Dialog,
    id: i32,
    label: &str,
    value: &str,
    y: i32,
    height: i32,
    read_only: bool,
    border: bool,
) -> HWND {
    d.label(hwnd, 0, label, [18, y + 2, 185, 18]);
    let mut style = WS_TABSTOP;
    if id == API_KEY {
        style |= WINDOW_STYLE(ES_PASSWORD as u32);
    }
    if read_only {
        style |= WINDOW_STYLE(ES_READONLY as u32);
    }
    let multiline = height > 20;
    if multiline {
        style |= WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32);
    } else {
        style |= WINDOW_STYLE(ES_AUTOHSCROLL as u32);
    }
    let edit = d.control(hwnd, id, w!("EDIT"), value, style, [210, y, 420, height]);
    if border {
        paint::install_property_edit(edit, d.dark, multiline, d.px(8));
    }
    edit
}

fn read(hwnd: HWND, id: i32) -> String {
    let edit = control(hwnd, id);
    let length = unsafe { GetWindowTextLengthW(edit) }.max(0) as usize;
    let mut buffer = vec![0; length + 1];
    let read = unsafe { GetWindowTextW(edit, &mut buffer) }.max(0) as usize;
    String::from_utf16_lossy(&buffer[..read])
}

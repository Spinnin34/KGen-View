use std::mem::size_of;

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODT_MENU},
            WindowsAndMessaging::{
                CreatePopupMenu, DestroyMenu, GetSubMenu, HMENU, InsertMenuItemW, MENUINFO,
                MENUITEMINFOW, MFS_CHECKED, MFT_OWNERDRAW, MFT_SEPARATOR, MIIM_DATA, MIIM_FTYPE,
                MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, MIM_APPLYTOSUBMENUS,
                MIM_BACKGROUND, MIM_MAXHEIGHT, MIM_STYLE, MNS_NOCHECK, SPI_GETHIGHCONTRAST,
                SetMenuInfo, SystemParametersInfoW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
                TPM_TOPALIGN, TPM_VERTICAL, TPMPARAMS, TrackPopupMenuEx,
            },
        },
    },
    core::{Error as WinError, PWSTR},
};

use crate::{
    catalog::{SortKey, SortOrder},
    commands as cmd,
    i18n::{Language, Text, tr},
    platform::{screenshot, tags::stars_text, text::wide, wallpaper::WallpaperMode},
    settings::{CaptureSettings, Settings, ViewMemory},
    ui::{color_text::ColorFormat, layout::OVERFLOW_MENU_INDEX},
};

mod frame;
mod style;
use frame::{MenuBounds, MenuFrame};
use style::{MenuLabel, PopupStyle};

/// Entry of a menu made for one place, like the options of a PDF page.
#[derive(Clone, Debug)]
pub enum MenuEntry {
    Item {
        id: usize,
        label: String,
        checked: bool,
    },
    Separator,
}

impl MenuEntry {
    pub fn item(id: usize, label: impl Into<String>) -> Self {
        Self::Item {
            id,
            label: label.into(),
            checked: false,
        }
    }

    pub fn checked(mut self, value: bool) -> Self {
        if let Self::Item { checked, .. } = &mut self {
            *checked = value;
        }
        self
    }
}

struct Popup(HMENU);

impl Popup {
    fn new() -> Result<Self, WinError> {
        unsafe { CreatePopupMenu() }.map(Self)
    }

    fn attach(mut self) -> HMENU {
        std::mem::take(&mut self.0)
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            let _ = unsafe { DestroyMenu(self.0) };
        }
    }
}

/// State of the image viewer that the menus show as check marks.
#[derive(Clone, Default)]
pub struct ViewerMenu {
    /// Paths of the files opened last, newest first.
    pub recent: Vec<String>,
    pub gallery: bool,
    pub filmstrip: bool,
    pub comparing: bool,
    pub curtain: bool,
    /// Command of the active filter.
    pub filter: usize,
    pub kept: usize,
    pub discarded: usize,
    pub order: SortOrder,
    pub slideshow_ms: u32,
    pub comic_spread: bool,
    pub comic_right_to_left: bool,
    /// A search for duplicates is running.
    pub searching: bool,
}

pub struct ThemedMenu {
    viewer: ViewerMenu,
    root: Popup,
    labels: Vec<MenuLabel>,
    style: Option<PopupStyle>,
    capture: CaptureSettings,
    viewer_startup: bool,
    bounds: Option<MenuBounds>,
    parents: Vec<(HMENU, HMENU)>,
    tracked: HMENU,
}

impl ThemedMenu {
    pub fn new(
        hwnd: HWND,
        language: Language,
        dark: bool,
        beta_icons: bool,
        always_on_top: bool,
        auto_advance: bool,
        auto_advance_ms: u32,
        update_available: bool,
        pdf_mode: bool,
        multi_frame: bool,
        viewer: ViewerMenu,
        index: usize,
        anchor: RECT,
    ) -> Result<Self, WinError> {
        let cascades = matches!(index, 2..=4 | OVERFLOW_MENU_INDEX);
        let mut menu = Self::empty(hwnd, dark, viewer, cascades, anchor)?;
        menu.build(
            language,
            beta_icons,
            always_on_top,
            auto_advance,
            auto_advance_ms,
            update_available,
            pdf_mode,
            multi_frame,
        )?;
        menu.finish()?;
        Ok(menu)
    }

    /// A menu with only these entries.
    pub fn list(
        hwnd: HWND,
        dark: bool,
        entries: &[MenuEntry],
        anchor: RECT,
    ) -> Result<Self, WinError> {
        let mut menu = Self::empty(hwnd, dark, ViewerMenu::default(), false, anchor)?;
        menu.add(menu.root.0, entries)?;
        menu.finish()?;
        Ok(menu)
    }

    fn add(&mut self, parent: HMENU, entries: &[MenuEntry]) -> Result<(), WinError> {
        for entry in entries {
            match entry {
                MenuEntry::Item { id, label, checked } => {
                    self.toggle(parent, *id, label, *checked)?;
                }
                MenuEntry::Separator => self.separator(parent)?,
            }
        }
        Ok(())
    }

    fn empty(
        hwnd: HWND,
        dark: bool,
        viewer: ViewerMenu,
        cascades: bool,
        anchor: RECT,
    ) -> Result<Self, WinError> {
        let root = Popup::new()?;
        let bounds = MenuBounds::new(hwnd, anchor);
        let style = if high_contrast() {
            None
        } else {
            PopupStyle::new(hwnd, dark, bounds, cascades)
        };
        Ok(Self {
            viewer,
            root,
            labels: Vec::new(),
            style,
            capture: CaptureSettings::load(),
            viewer_startup: Settings::viewer_starts_with_windows(),
            bounds,
            parents: Vec::new(),
            tracked: HMENU::default(),
        })
    }

    /// Applies the style once every entry is in place.
    fn finish(&self) -> Result<(), WinError> {
        let mut info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_APPLYTOSUBMENUS,
            ..Default::default()
        };
        if let Some(bounds) = self.bounds {
            info.fMask |= MIM_MAXHEIGHT;
            info.cyMax = bounds.max_height();
        }
        if let Some(style) = &self.style {
            info.fMask |= MIM_BACKGROUND | MIM_STYLE;
            info.hbrBack = style.background;
            info.dwStyle = MNS_NOCHECK;
        }
        if info.fMask != MIM_APPLYTOSUBMENUS {
            unsafe { SetMenuInfo(self.root.0, &info)? };
        }
        Ok(())
    }

    pub fn begin(&mut self, index: usize) -> HMENU {
        self.tracked = if index == OVERFLOW_MENU_INDEX {
            self.root.0
        } else {
            unsafe { GetSubMenu(self.root.0, index as i32) }
        };
        self.tracked
    }

    pub fn track(hwnd: HWND, menu: HMENU, anchor: RECT) -> usize {
        let params = TPMPARAMS {
            cbSize: size_of::<TPMPARAMS>() as u32,
            rcExclude: anchor,
        };
        unsafe {
            TrackPopupMenuEx(
                menu,
                (TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_VERTICAL).0,
                anchor.left,
                anchor.bottom,
                hwnd,
                Some(&params),
            )
        }
        .0 as usize
    }

    fn build(
        &mut self,
        language: Language,
        beta_icons: bool,
        always_on_top: bool,
        auto_advance: bool,
        auto_advance_ms: u32,
        update_available: bool,
        pdf_mode: bool,
        multi_frame: bool,
    ) -> Result<(), WinError> {
        let file = self.popup(self.root.0, tr(language, Text::File))?;
        self.item(file, cmd::OPEN, tr(language, Text::Open))?;
        let recent = std::mem::take(&mut self.viewer.recent);
        if !recent.is_empty() {
            let menu = self.popup(file, language.pick("Recientes", "Recent files"))?;
            for (index, path) in recent.iter().enumerate() {
                self.item(menu, cmd::RECENT_FIRST + index, &recent_label(path))?;
            }
            self.separator(menu)?;
            self.item(
                menu,
                cmd::CLEAR_RECENT,
                language.pick("Vaciar la lista", "Clear the list"),
            )?;
        }
        self.item(
            file,
            cmd::COPY_URL,
            if language == Language::Spanish {
                "Abrir enlace o catálogo..."
            } else {
                "Open image link or catalog..."
            },
        )?;
        self.item(
            file,
            cmd::OPEN_VIDEO_LINK,
            language.pick(
                "Abrir vídeo de internet...\tCtrl+U",
                "Open internet video...\tCtrl+U",
            ),
        )?;
        self.item(file, cmd::SAVE_AS, tr(language, Text::SaveAs))?;
        if pdf_mode {
            self.item(
                file,
                cmd::PDF_PRINT,
                if language == Language::Spanish {
                    "Imprimir PDF..."
                } else {
                    "Print PDF..."
                },
            )?;
        }
        self.separator(file)?;
        self.item(file, cmd::OPEN_FOLDER, tr(language, Text::OpenFolder))?;
        self.item(file, cmd::COPY_PATH, tr(language, Text::CopyPath))?;
        if !pdf_mode {
            self.item(
                file,
                cmd::RENAME,
                language.pick("Cambiar nombre...\tF2", "Rename...\tF2"),
            )?;
        }
        self.item(file, cmd::DELETE, tr(language, Text::Delete))?;
        self.separator(file)?;
        self.item(file, cmd::EXIT, tr(language, Text::Exit))?;

        let edit = self.popup(self.root.0, tr(language, Text::Edit))?;
        self.item(edit, cmd::UNDO, tr(language, Text::Undo))?;
        if !pdf_mode {
            self.item(edit, cmd::REDO, tr(language, Text::Redo))?;
        }
        self.separator(edit)?;
        if !pdf_mode {
            self.item(edit, cmd::COPY, tr(language, Text::Copy))?;
        }
        if pdf_mode {
            self.item(
                edit,
                cmd::PDF_COPY_TEXT,
                if language == Language::Spanish {
                    "Copiar texto\tCtrl+C"
                } else {
                    "Copy text\tCtrl+C"
                },
            )?;
            self.item(
                edit,
                cmd::PDF_EDIT_FORM,
                if language == Language::Spanish {
                    "Siguiente campo del formulario"
                } else {
                    "Next form field"
                },
            )?;
            self.item(
                edit,
                cmd::PDF_SEARCH,
                if language == Language::Spanish {
                    "Buscar\tCtrl+F"
                } else {
                    "Find\tCtrl+F"
                },
            )?;
        }
        if !pdf_mode {
            self.item(
                edit,
                cmd::READ_TEXT,
                language.pick(
                    "Copiar texto de la imagen\tO",
                    "Copy text from the image\tO",
                ),
            )?;
        }
        if !pdf_mode {
            self.item(
                edit,
                cmd::PICK_COLOR,
                language.pick(
                    "Copiar un color de la imagen\tK",
                    "Copy a color from the image\tK",
                ),
            )?;
            let formats = self.popup(edit, language.pick("Formato del color", "Color format"))?;
            for format in ColorFormat::ALL {
                self.toggle(
                    formats,
                    cmd::COLOR_FORMAT + format as usize,
                    format.name(),
                    Settings::color_format() == format,
                )?;
            }
        }
        if !pdf_mode {
            self.separator(edit)?;
            self.item(edit, cmd::CROP, tr(language, Text::Crop))?;
            self.item(
                edit,
                cmd::ADJUST,
                language.pick("Ajustes de color...\tA", "Color adjustments...\tA"),
            )?;
            self.item(edit, cmd::HISTOGRAM, tr(language, Text::Histogram))?;
            self.item(edit, cmd::CANVAS_SIZE, tr(language, Text::CanvasSize))?;
            self.item(edit, cmd::RESIZE, tr(language, Text::ResizeImage))?;
            self.separator(edit)?;
            self.item(
                edit,
                cmd::CONVERT_IMAGE,
                if language == Language::Spanish {
                    "Convertir formato..."
                } else {
                    "Convert image format..."
                },
            )?;
        }

        let image = self.popup(self.root.0, tr(language, Text::Image))?;
        self.item(image, cmd::ROTATE_LEFT, tr(language, Text::RotateLeft))?;
        self.item(image, cmd::ROTATE_RIGHT, tr(language, Text::RotateRight))?;
        if !pdf_mode {
            self.item(image, cmd::FLIP_H, tr(language, Text::FlipHorizontal))?;
            self.item(image, cmd::FLIP_V, tr(language, Text::FlipVertical))?;
        }
        self.separator(image)?;
        if !pdf_mode {
            let rating = self.popup(image, language.pick("Valoración", "Rating"))?;
            for stars in 1..=5u8 {
                self.item(
                    rating,
                    cmd::RATE_NONE + usize::from(stars),
                    &format!("{}\tCtrl+{stars}", stars_text(stars)),
                )?;
            }
            self.item(
                rating,
                cmd::RATE_NONE,
                language.pick("Sin valoración\tCtrl+0", "No rating\tCtrl+0"),
            )?;
            self.item(
                image,
                cmd::KEYWORDS,
                language.pick("Etiquetas...", "Tags..."),
            )?;
            let culling =
                self.popup(image, language.pick("Selección rápida", "Quick selection"))?;
            for (command, spanish, english) in [
                (cmd::MARK_KEEP, "Mantener\tP", "Keep\tP"),
                (cmd::MARK_DISCARD, "Descartar\tX", "Discard\tX"),
                (cmd::MARK_NONE, "Quitar la marca\tU", "Remove the mark\tU"),
            ] {
                self.item(culling, command, language.pick(spanish, english))?;
            }
            self.separator(culling)?;
            let (kept, discarded) = (self.viewer.kept, self.viewer.discarded);
            for (command, spanish, english, count) in [
                (
                    cmd::MOVE_KEPT,
                    "Mover las mantenidas a...",
                    "Move the kept images to...",
                    kept,
                ),
                (
                    cmd::MOVE_DISCARDED,
                    "Mover las descartadas a...",
                    "Move the discarded images to...",
                    discarded,
                ),
                (
                    cmd::RECYCLE_DISCARDED,
                    "Enviar las descartadas a la Papelera",
                    "Send the discarded images to the Recycle Bin",
                    discarded,
                ),
            ] {
                self.item(
                    culling,
                    command,
                    &format!("{}\t{count}", language.pick(spanish, english)),
                )?;
            }
            self.separator(culling)?;
            self.item(
                culling,
                cmd::CLEAR_MARKS,
                language.pick("Quitar todas las marcas", "Remove all marks"),
            )?;
            let duplicates = self.popup(image, language.pick("Duplicados", "Duplicates"))?;
            self.item(
                duplicates,
                cmd::FIND_DUPLICATES,
                if self.viewer.searching {
                    language.pick("Cancelar la búsqueda", "Cancel the search")
                } else {
                    language.pick("Buscar en la carpeta", "Find in the folder")
                },
            )?;
            self.item(
                duplicates,
                cmd::DISCARD_COPIES,
                language.pick(
                    "Descartar las copias de menor calidad",
                    "Discard the copies with lower quality",
                ),
            )?;
            self.separator(image)?;
            let sort = self.popup(image, language.pick("Ordenar por", "Sort by"))?;
            let order = self.viewer.order;
            for (key, spanish, english) in [
                (
                    SortKey::Explorer,
                    "Como en el Explorador",
                    "Same as Explorer",
                ),
                (SortKey::Name, "Nombre", "Name"),
                (SortKey::Date, "Fecha de modificación", "Date modified"),
                (SortKey::Size, "Tamaño", "Size"),
                (SortKey::Random, "Aleatorio", "Random"),
            ] {
                self.toggle(
                    sort,
                    cmd::SORT_EXPLORER + key as usize,
                    language.pick(spanish, english),
                    order.key == key,
                )?;
            }
            self.separator(sort)?;
            self.toggle(
                sort,
                cmd::SORT_DESCENDING,
                language.pick("Descendente", "Descending"),
                order.descending,
            )?;
            let filter = self.popup(image, language.pick("Filtrar carpeta", "Filter folder"))?;
            let active = self.viewer.filter;
            self.toggle(
                filter,
                cmd::FILTER_NONE,
                language.pick("Todas las imágenes", "All images"),
                active == cmd::FILTER_NONE,
            )?;
            self.separator(filter)?;
            for stars in 1..=5u8 {
                let command = cmd::FILTER_NONE + usize::from(stars);
                let suffix = if stars == 5 {
                    ""
                } else {
                    language.pick(" o más", " or more")
                };
                self.toggle(
                    filter,
                    command,
                    &format!("{}{suffix}", stars_text(stars)),
                    active == command,
                )?;
            }
            self.separator(filter)?;
            self.toggle(
                filter,
                cmd::FILTER_KEYWORD,
                language.pick("Con una etiqueta...", "With a tag..."),
                active == cmd::FILTER_KEYWORD,
            )?;
            for (command, spanish, english) in [
                (cmd::FILTER_KEPT, "Mantenidas", "Kept"),
                (cmd::FILTER_DISCARDED, "Descartadas", "Discarded"),
                (cmd::FILTER_UNMARKED, "Sin marcar", "Unmarked"),
            ] {
                self.toggle(
                    filter,
                    command,
                    language.pick(spanish, english),
                    active == command,
                )?;
            }
            self.separator(image)?;
        }
        if !pdf_mode {
            let wallpaper = self.popup(
                image,
                language.pick("Usar como fondo de pantalla", "Set as desktop background"),
            )?;
            let current = Settings::wallpaper_mode();
            for (command, mode, spanish, english) in [
                (cmd::WALLPAPER_FILL, WallpaperMode::Fill, "Rellenar", "Fill"),
                (cmd::WALLPAPER_FIT, WallpaperMode::Fit, "Ajustar", "Fit"),
                (
                    cmd::WALLPAPER_CENTER,
                    WallpaperMode::Center,
                    "Centrar",
                    "Center",
                ),
            ] {
                // The shortcut belongs to the last mode that was used.
                let shortcut = if mode == current { "\tCtrl+W" } else { "" };
                self.toggle(
                    wallpaper,
                    command,
                    &format!("{}{shortcut}", language.pick(spanish, english)),
                    mode == current,
                )?;
            }
        }
        self.item(image, cmd::INFO, tr(language, Text::Information))?;
        if pdf_mode {
            self.item(
                image,
                cmd::PDF_BOOKMARKS,
                if language == Language::Spanish {
                    "Índice"
                } else {
                    "Outline"
                },
            )?;
            self.item(
                image,
                cmd::PDF_THUMBNAILS,
                if language == Language::Spanish {
                    "Miniaturas\tT"
                } else {
                    "Thumbnails\tT"
                },
            )?;
            self.item(
                image,
                cmd::PDF_GOTO_PAGE,
                if language == Language::Spanish {
                    "Ir a una página\tCtrl+G"
                } else {
                    "Go to a page\tCtrl+G"
                },
            )?;
        }

        let view = self.popup(self.root.0, tr(language, Text::View))?;
        self.item(view, cmd::PREVIOUS, tr(language, Text::Previous))?;
        self.item(view, cmd::NEXT, tr(language, Text::Next))?;
        if !pdf_mode {
            self.toggle(
                view,
                cmd::AUTO_ADVANCE,
                tr(language, Text::AutoAdvance),
                auto_advance,
            )?;
            let interval_label = match language {
                Language::Spanish => "Intervalo de avance",
                Language::English => "Advance interval",
            };
            let current_interval = format_interval(auto_advance_ms);
            let auto_interval =
                self.popup(view, &format!("{interval_label}\t{current_interval}"))?;
            for (command, interval) in [
                (cmd::AUTO_INTERVAL_100_MS, 100),
                (cmd::AUTO_INTERVAL_250_MS, 250),
                (cmd::AUTO_INTERVAL_500_MS, 500),
                (cmd::AUTO_INTERVAL_750_MS, 750),
                (cmd::AUTO_INTERVAL_1000_MS, 1_000),
                (cmd::AUTO_INTERVAL_2000_MS, 2_000),
                (cmd::AUTO_INTERVAL_3000_MS, 3_000),
                (cmd::AUTO_INTERVAL_5000_MS, 5_000),
            ] {
                self.toggle(
                    auto_interval,
                    command,
                    &format_interval(interval),
                    interval == auto_advance_ms,
                )?;
            }
        }
        self.separator(view)?;
        if !pdf_mode {
            self.toggle(
                view,
                cmd::GALLERY,
                language.pick("Cuadrícula de miniaturas\tG", "Thumbnail grid\tG"),
                self.viewer.gallery,
            )?;
            self.toggle(
                view,
                cmd::FILMSTRIP,
                language.pick("Tira de miniaturas\tT", "Filmstrip\tT"),
                self.viewer.filmstrip,
            )?;
            self.item(
                view,
                cmd::LOUPE,
                language.pick("Lupa\tMantener L", "Magnifier\tHold L"),
            )?;
            let compare = self.popup(view, language.pick("Comparar", "Compare"))?;
            self.toggle(
                compare,
                cmd::COMPARE,
                language.pick("Con la siguiente imagen\tC", "With the next image\tC"),
                self.viewer.comparing,
            )?;
            self.item(
                compare,
                cmd::COMPARE_FILE,
                language.pick("Elegir otra imagen...", "Choose another image..."),
            )?;
            self.toggle(
                compare,
                cmd::COMPARE_CURTAIN,
                language.pick("Cortina deslizante\tV", "Sliding curtain\tV"),
                self.viewer.curtain,
            )?;
            self.separator(view)?;
        }
        self.item(view, cmd::ACTUAL, tr(language, Text::ActualSize))?;
        self.item(view, cmd::FIT, tr(language, Text::Fit))?;
        self.item(view, cmd::FIT_WIDTH, tr(language, Text::FitWidth))?;
        if !pdf_mode {
            let memory = self.popup(
                view,
                language.pick("Recordar zoom y posición", "Remember zoom and position"),
            )?;
            for (mode, spanish, english) in [
                (ViewMemory::None, "No recordar", "Do not remember"),
                (ViewMemory::Image, "De cada imagen", "Of each image"),
                (
                    ViewMemory::Session,
                    "Mantener al cambiar de imagen",
                    "Keep for the next image",
                ),
            ] {
                self.toggle(
                    memory,
                    cmd::FORGET_VIEW + mode as usize,
                    language.pick(spanish, english),
                    Settings::view_memory() == mode,
                )?;
            }
        }
        self.separator(view)?;
        self.item(view, cmd::FULLSCREEN, tr(language, Text::Fullscreen))?;
        if !pdf_mode {
            self.item(view, cmd::SLIDESHOW, tr(language, Text::Slideshow))?;
            let slides = self.popup(
                view,
                language.pick("Opciones de la presentación", "Slideshow options"),
            )?;
            for (command, spanish, english, checked) in [
                (
                    cmd::SLIDES_FADE,
                    "Fundido entre imágenes",
                    "Fade between images",
                    Settings::slideshow_fade(),
                ),
                (
                    cmd::SLIDES_RANDOM,
                    "Orden aleatorio",
                    "Random order",
                    Settings::slideshow_random(),
                ),
                (
                    cmd::SLIDES_SUBFOLDERS,
                    "Incluir las subcarpetas",
                    "Include subfolders",
                    Settings::slideshow_subfolders(),
                ),
            ] {
                self.toggle(slides, command, language.pick(spanish, english), checked)?;
            }
            self.separator(slides)?;
            for (index, seconds) in cmd::SLIDES_SECONDS.into_iter().enumerate() {
                self.toggle(
                    slides,
                    cmd::SLIDES_INTERVAL + index,
                    &format!("{seconds} {}", language.pick("segundos", "seconds")),
                    self.viewer.slideshow_ms == seconds * 1000,
                )?;
            }
        }
        self.separator(view)?;
        if !pdf_mode {
            self.item(
                view,
                cmd::PAUSE_ANIMATION,
                tr(language, Text::PauseAnimation),
            )?;
        }
        if pdf_mode || multi_frame {
            self.item(view, cmd::PREVIOUS_FRAME, tr(language, Text::PreviousPage))?;
            self.item(view, cmd::NEXT_FRAME, tr(language, Text::NextPage))?;
        }
        if !pdf_mode {
            let comic = self.popup(view, language.pick("Cómics (CBZ)", "Comics (CBZ)"))?;
            self.toggle(
                comic,
                cmd::COMIC_SPREAD,
                language.pick("Doble página\tD", "Facing pages\tD"),
                self.viewer.comic_spread,
            )?;
            self.toggle(
                comic,
                cmd::COMIC_RIGHT_TO_LEFT,
                language.pick(
                    "De derecha a izquierda (manga)\tM",
                    "Right to left (manga)\tM",
                ),
                self.viewer.comic_right_to_left,
            )?;
        }
        self.separator(view)?;
        if pdf_mode {
            self.item(
                view,
                cmd::PDF_SINGLE_PAGE,
                if language == Language::Spanish {
                    "Una página"
                } else {
                    "Single page"
                },
            )?;
            self.item(
                view,
                cmd::PDF_DOUBLE_PAGE,
                if language == Language::Spanish {
                    "Doble página\tD"
                } else {
                    "Facing pages\tD"
                },
            )?;
        }
        self.item(view, cmd::RELOAD, tr(language, Text::Reload))?;
        self.toggle(
            view,
            cmd::ALWAYS_ON_TOP,
            tr(language, Text::AlwaysOnTop),
            always_on_top,
        )?;

        let options = self.popup(self.root.0, tr(language, Text::Options))?;
        self.item(options, cmd::LANGUAGE, tr(language, Text::LanguageMenu))?;
        self.item(options, cmd::THEME, tr(language, Text::Theme))?;
        self.item(
            options,
            cmd::DEFAULT_APPS,
            match language {
                Language::Spanish => "Configurar tipos de archivo predeterminados...",
                Language::English => "Configure default file types...",
            },
        )?;
        self.toggle(
            options,
            cmd::KEEP_WINDOW_SIZE,
            language.pick(
                "Mantener el tamaño de la ventana",
                "Keep the size of the window",
            ),
            !Settings::fits_window(),
        )?;
        self.toggle(
            options,
            cmd::VIEWER_STARTUP,
            match language {
                Language::Spanish => "Abrir KGen View al iniciar Windows",
                Language::English => "Open KGen View at Windows sign-in",
            },
            self.viewer_startup,
        )?;
        self.item(options, cmd::CHECK_UPDATE, tr(language, Text::CheckUpdate))?;
        if update_available {
            self.item(options, cmd::UPDATE, tr(language, Text::DownloadUpdate))?;
        }
        if !pdf_mode {
            self.toggle(
                options,
                cmd::STRIP_METADATA,
                language.pick(
                    "Quitar datos EXIF y GPS al exportar",
                    "Remove EXIF and GPS data when exporting",
                ),
                Settings::strip_metadata(),
            )?;
            self.toggle(
                options,
                cmd::BETA_ICONS,
                match language {
                    Language::Spanish => "Paleta de iconos (beta)",
                    Language::English => "Icon palette (beta)",
                },
                beta_icons,
            )?;
        }
        self.separator(options)?;
        self.toggle(
            options,
            cmd::CAPTURE_TOGGLE,
            match language {
                Language::Spanish => "Captura y grabación de pantalla",
                Language::English => "Screen capture and recording",
            },
            self.capture.enabled,
        )?;
        let hotkey = screenshot::hotkey_text(self.capture.hotkey, language == Language::Spanish);
        let hotkey_label = match language {
            Language::Spanish => "Cambiar atajo de captura...",
            Language::English => "Change capture shortcut...",
        };
        self.item(
            options,
            cmd::CAPTURE_HOTKEY,
            &format!("{hotkey_label}\t{hotkey}"),
        )?;
        self.item(
            options,
            cmd::CAPTURE_FOLDER,
            match language {
                Language::Spanish => "Carpeta de capturas...",
                Language::English => "Screenshot folder...",
            },
        )?;
        self.toggle(
            options,
            cmd::CAPTURE_FREEZE,
            match language {
                Language::Spanish => "Congelar capturas",
                Language::English => "Freeze screenshots",
            },
            self.capture.frozen,
        )?;
        self.toggle(
            options,
            cmd::CAPTURE_STARTUP,
            match language {
                Language::Spanish => "Iniciar capturas con Windows",
                Language::English => "Start capture with Windows",
            },
            self.capture.start_with_windows,
        )?;
        self.separator(options)?;
        self.item(
            options,
            cmd::RECORD_SCREEN,
            match language {
                Language::Spanish => "Grabar pantalla\tShift + Win + R",
                Language::English => "Record screen\tShift + Win + R",
            },
        )?;
        self.item(
            options,
            cmd::RECORD_SETTINGS,
            match language {
                Language::Spanish => "Configurar grabación...",
                Language::English => "Recording settings...",
            },
        )?;

        self.separator(options)?;
        let spanish = language == Language::Spanish;
        let music = self.popup(
            options,
            if spanish {
                "Barra flotante de música"
            } else {
                "Floating music controls"
            },
        )?;
        self.toggle(
            music,
            cmd::MUSIC_OVERLAY,
            if spanish {
                "Activar barra"
            } else {
                "Enable controls"
            },
            Settings::music_overlay(),
        )?;
        self.separator(music)?;
        self.toggle(
            music,
            cmd::MUSIC_ONLY,
            if spanish {
                "Solo música (excluir navegadores)"
            } else {
                "Music only (exclude browsers)"
            },
            Settings::music_only(),
        )?;
        self.toggle(
            music,
            cmd::MUSIC_CORNER,
            if spanish {
                "Ocultar hasta acercar el ratón a la esquina"
            } else {
                "Hide until pointer reaches corner"
            },
            Settings::music_corner(),
        )?;

        let help = self.popup(self.root.0, tr(language, Text::Help))?;
        self.item(help, cmd::ABOUT, tr(language, Text::About))?;

        Ok(())
    }

    pub fn popup_frame(&self, popup: HMENU) -> Option<MenuFrame> {
        let parent = if popup == self.tracked {
            HMENU::default()
        } else {
            self.parents.iter().find(|(menu, _)| *menu == popup)?.1
        };
        Some(MenuFrame {
            menu: popup,
            parent,
            has_child: self.parents.iter().any(|(_, parent)| *parent == popup),
            bounds: self.bounds,
            border: self.style.as_ref().map(PopupStyle::border),
        })
    }

    fn item(&mut self, menu: HMENU, id: usize, value: &str) -> Result<(), WinError> {
        self.toggle(menu, id, value, false)
    }

    fn toggle(
        &mut self,
        menu: HMENU,
        id: usize,
        value: &str,
        checked: bool,
    ) -> Result<(), WinError> {
        self.insert(menu, id, value, checked, HMENU::default())
    }

    fn popup(&mut self, parent: HMENU, value: &str) -> Result<HMENU, WinError> {
        let popup = Popup::new()?;
        self.insert(parent, 0, value, false, popup.0)?;
        let handle = popup.attach();
        self.parents.push((handle, parent));
        Ok(handle)
    }

    fn separator(&mut self, menu: HMENU) -> Result<(), WinError> {
        self.insert(menu, 0, "", false, HMENU::default())
    }

    fn insert(
        &mut self,
        menu: HMENU,
        id: usize,
        value: &str,
        checked: bool,
        submenu: HMENU,
    ) -> Result<(), WinError> {
        let mut text = wide(value);
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            ..Default::default()
        };
        if value.is_empty() {
            info.fMask = MIIM_FTYPE;
            info.fType = MFT_SEPARATOR;
        } else {
            info.fMask = MIIM_ID | MIIM_STATE | MIIM_STRING;
            info.wID = id as u32;
            info.dwTypeData = PWSTR(text.as_mut_ptr());
            if checked {
                info.fState = MFS_CHECKED;
            }
        }
        if !submenu.0.is_null() {
            info.fMask |= MIIM_SUBMENU;
            info.hSubMenu = submenu;
        }
        if let Some(style) = &self.style {
            info.fMask |= MIIM_DATA | MIIM_FTYPE;
            info.fType |= MFT_OWNERDRAW;
            self.labels.push(style.label(value, !submenu.0.is_null()));
            info.dwItemData = self.labels.len();
        }
        // Inserting past the last index appends the item.
        unsafe { InsertMenuItemW(menu, u32::MAX, true, &info) }
    }

    pub fn measure(&self, value: &mut MEASUREITEMSTRUCT) -> bool {
        if value.CtlType != ODT_MENU {
            return false;
        }
        let Some((_, label)) = self.item_style(value.itemData) else {
            return false;
        };
        (value.itemWidth, value.itemHeight) = label.size;
        true
    }

    pub fn draw(&self, value: &DRAWITEMSTRUCT) -> bool {
        if value.CtlType != ODT_MENU {
            return false;
        }
        let Some((style, label)) = self.item_style(value.itemData) else {
            return false;
        };
        style.draw(value, label);
        true
    }

    fn item_style(&self, data: usize) -> Option<(&PopupStyle, &MenuLabel)> {
        Some((self.style.as_ref()?, self.labels.get(data.checked_sub(1)?)?))
    }
}

/// The name of the file and the end of its folder.
fn recent_label(path: &str) -> String {
    const NAME: usize = 48;
    const FOLDER: usize = 36;
    let file = std::path::Path::new(path);
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let folder = file.parent().unwrap_or(file).to_string_lossy();
    let mut label: String = name.chars().take(NAME).collect();
    if name.chars().count() > NAME {
        label.push('…');
    }
    label.push_str("  ·  ");
    let hidden = folder.chars().count().saturating_sub(FOLDER);
    if hidden > 0 {
        label.push('…');
    }
    label.extend(folder.chars().skip(hidden));
    label
}

#[test]
fn recent_files_show_their_name_and_a_short_folder() {
    assert_eq!(recent_label("C:\\Fotos\\a.png"), "a.png  ·  C:\\Fotos");
    let long = format!("C:\\{}\\fin\\{}.png", "x".repeat(60), "y".repeat(60));
    let label = recent_label(&long);
    assert!(label.ends_with("\\fin") && label.chars().count() < 95);
}

fn high_contrast() -> bool {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&mut contrast as *mut HIGHCONTRASTW).cast()),
            Default::default(),
        )
    }
    .is_ok()
        && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

fn format_interval(milliseconds: u32) -> String {
    if milliseconds.is_multiple_of(1_000) {
        format!("{} s", milliseconds / 1_000)
    } else {
        format!("{milliseconds} ms")
    }
}

#[cfg(test)]
mod tests {
    use super::format_interval;

    #[test]
    fn auto_advance_interval_preserves_fractional_seconds() {
        assert_eq!(format_interval(750), "750 ms");
        assert_eq!(format_interval(1_000), "1 s");
        assert_eq!(format_interval(1_500), "1500 ms");
    }
}

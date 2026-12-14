use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Color32, ColorImage, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2,
};

use crate::catalog::FolderCatalog;

use super::{
    archive::ArchiveCatalog,
    image::{self, CanvasAnchor, Document, Edit},
    pdf::{PdfEvent, PdfPageImage, PdfWorker},
};

type OpenedResult = Result<
    (
        Document,
        FolderCatalog,
        Option<ArchiveCatalog>,
        Option<usize>,
    ),
    String,
>;

enum WorkerEvent {
    Captured(Result<Option<PathBuf>, String>),
    Trashed(Result<Option<PathBuf>, String>),
    VideoError(String),
    Opened {
        generation: u64,
        result: Box<OpenedResult>,
    },
    Saved {
        generation: u64,
        path: PathBuf,
        result: Result<(), String>,
    },
}

fn video_command(path: &Path) -> Command {
    let mut player = Command::new("mpv");
    player.args(["--no-config", "--input-terminal=no", "--msg-level=all=warn"]);
    if std::env::var_os("WAYLAND_DISPLAY").is_none()
        && std::env::var("LIBGL_ALWAYS_SOFTWARE").as_deref() == Ok("1")
    {
        player.arg("--vo=x11");
    }
    player.arg("--").arg(path);
    player
}

pub(super) fn run() -> eframe::Result {
    let startup_path = std::env::args_os()
        .skip(1)
        .find(|argument| !argument.to_string_lossy().starts_with("--"))
        .map(PathBuf::from);
    if let Some(path) = startup_path
        .as_deref()
        .filter(|path| crate::catalog::is_video(path))
    {
        use std::os::unix::process::CommandExt;
        // Opening a video from the file manager needs just one window.
        let error = video_command(path).exec();
        eprintln!("No se pudo iniciar mpv: {error}");
    }
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("kgen-view")
            .with_inner_size([1_050.0, 740.0])
            .with_min_inner_size([640.0, 440.0]),
        ..Default::default()
    };

    eframe::run_native(
        "KGen View",
        native_options,
        Box::new(move |creation| {
            creation.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(LinuxViewer::new(startup_path)))
        }),
    )
}

enum Transition {
    Trash,
    Open(PathBuf),
    Member(ArchiveCatalog, usize),
    Close,
}

struct LinuxViewer {
    pending: Option<Transition>,
    pan: Vec2,
    fit_scale: f32,
    saving: bool,
    sender: Sender<WorkerEvent>,
    receiver: Receiver<WorkerEvent>,
    pdf_events: Receiver<PdfEvent>,
    pdf_sender: Sender<PdfEvent>,
    pdf_worker: Option<PdfWorker>,
    generation: u64,
    document: Option<Document>,
    pdf: Option<PdfState>,
    pdf_search: String,
    catalog: FolderCatalog,
    archive: Option<ArchiveCatalog>,
    archive_index: Option<usize>,
    texture: Option<TextureHandle>,
    loading: bool,
    status: String,
    zoom: Option<f32>,
    crop_mode: bool,
    crop_drag: Option<(Pos2, Pos2)>,
    show_information: bool,
    show_resize: bool,
    resize_width: String,
    resize_height: String,
    resize_lock_aspect: bool,
    show_canvas: bool,
    canvas_width: String,
    canvas_height: String,
    canvas_horizontal: CanvasAnchor,
    canvas_vertical: CanvasAnchor,
    canvas_transparent: bool,
    canvas_fill: Color32,
    dark_theme: bool,
    fullscreen: bool,
    slideshow: bool,
    slideshow_interval: Duration,
    last_slideshow_tick: Instant,
    animation_playing: bool,
    last_animation_tick: Instant,
    startup_path: Option<PathBuf>,
}

struct PdfState {
    path: PathBuf,
    page_count: usize,
    page_index: usize,
    image: PdfPageImage,
}

impl LinuxViewer {
    fn new(startup_path: Option<PathBuf>) -> Self {
        let (sender, receiver) = mpsc::channel();
        let (pdf_sender, pdf_events) = mpsc::channel();
        Self {
            pending: None,
            pan: Vec2::ZERO,
            fit_scale: 1.0,
            saving: false,
            sender,
            receiver,
            pdf_events,
            pdf_sender,
            pdf_worker: None,
            generation: 0,
            document: None,
            pdf: None,
            pdf_search: String::new(),
            catalog: FolderCatalog::default(),
            archive: None,
            archive_index: None,
            texture: None,
            loading: false,
            status: String::new(),
            zoom: None,
            crop_mode: false,
            crop_drag: None,
            show_information: false,
            show_resize: false,
            resize_width: String::new(),
            resize_height: String::new(),
            resize_lock_aspect: true,
            show_canvas: false,
            canvas_width: String::new(),
            canvas_height: String::new(),
            canvas_horizontal: CanvasAnchor::Center,
            canvas_vertical: CanvasAnchor::Center,
            canvas_transparent: true,
            canvas_fill: Color32::BLACK,
            dark_theme: true,
            fullscreen: false,
            slideshow: false,
            slideshow_interval: Duration::from_secs(3),
            last_slideshow_tick: Instant::now(),
            animation_playing: true,
            last_animation_tick: Instant::now(),
            startup_path,
        }
    }

    fn request(&mut self, action: Transition, ctx: &egui::Context) {
        if self.loading || self.pending.is_some() {
            return;
        }
        if self.document.as_ref().is_some_and(|doc| doc.changed) {
            self.slideshow = false;
            self.pending = Some(action);
            ctx.request_repaint();
        } else {
            self.proceed(action, ctx);
        }
    }

    fn proceed(&mut self, action: Transition, ctx: &egui::Context) {
        match action {
            Transition::Open(path) => self.start_open(path, ctx),
            Transition::Member(archive, index) => {
                self.start_open_archive_member(archive, index, ctx)
            }
            Transition::Trash => self.trash(ctx),
            Transition::Close => {
                self.document = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn start_open(&mut self, path: PathBuf, ctx: &egui::Context) {
        if crate::catalog::is_video(&path) {
            let sender = self.sender.clone();
            let repaint = ctx.clone();
            if let Err(error) = thread::Builder::new().name("video".into()).spawn(move || {
                let result = video_command(&path).status();
                let message = match result {
                    Ok(status) if status.success() => return,
                    Ok(status) => format!("No se pudo reproducir el vídeo ({status})."),
                    Err(error) => format!("No se pudo iniciar mpv: {error}"),
                };
                let _ = sender.send(WorkerEvent::VideoError(message));
                repaint.request_repaint();
            }) {
                self.status = format!("No se pudo iniciar el vídeo: {error}");
            }
            return;
        }
        if ArchiveCatalog::is_archive_path(&path) {
            self.start_open_archive(path, ctx);
            return;
        }
        if crate::catalog::is_pdf(&path) {
            self.start_open_pdf(path, ctx);
            return;
        }
        if !image::is_supported(&path) {
            self.status = format!("El formato no está admitido en Linux: {}", path.display());
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let sender = self.sender.clone();
        let repaint = ctx.clone();
        self.loading = true;
        self.status = format!(
            "Abriendo {}…",
            path.file_name().unwrap_or_default().to_string_lossy()
        );

        let result = thread::Builder::new()
            .name("kgen-linux-open-image".into())
            .spawn(move || {
                let result = Document::load(&path).map(|document| {
                    let catalog = FolderCatalog::scan_cancellable(&path, 0, &|| false);
                    (document, catalog, None, None)
                });
                let _ = sender.send(WorkerEvent::Opened {
                    generation,
                    result: Box::new(result),
                });
                repaint.request_repaint();
            });
        if let Err(error) = result {
            self.loading = false;
            self.status = format!("No se pudo iniciar la carga: {error}");
        }
    }

    fn desktop_job(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce() -> WorkerEvent + Send + 'static,
    ) {
        let sender = self.sender.clone();
        let repaint = ctx.clone();
        self.loading = true;
        match thread::Builder::new()
            .name("kgen-desktop".into())
            .spawn(move || {
                let _ = sender.send(job());
                repaint.request_repaint();
            }) {
            Ok(_) => ctx.request_repaint(),
            Err(error) => {
                self.loading = false;
                self.status = format!("No se pudo iniciar la operación: {error}");
            }
        }
    }

    fn capture(&mut self, ctx: &egui::Context) {
        self.slideshow = false;
        self.desktop_job(ctx, || {
            WorkerEvent::Captured(
                Command::new("/usr/lib/kgen-view/capture")
                    .output()
                    .map_err(|e| e.to_string())
                    .and_then(|output| {
                        if output.status.code() == Some(2) {
                            return Ok(None);
                        }
                        if !output.status.success() {
                            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
                        }
                        let path =
                            PathBuf::from(String::from_utf8_lossy(&output.stdout).trim_end());
                        if !path.is_file() {
                            return Err("No se recibió la captura.".into());
                        }
                        Ok(Some(path))
                    }),
            )
        });
    }

    fn confirm_trash(&mut self, ctx: &egui::Context) {
        if !self.loading
            && self
                .document
                .as_ref()
                .is_some_and(|doc| doc.member_name.is_none())
        {
            self.slideshow = false;
            self.pending = Some(Transition::Trash);
            ctx.request_repaint();
        }
    }

    fn trash(&mut self, ctx: &egui::Context) {
        let Some(doc) = self
            .document
            .as_ref()
            .filter(|doc| doc.member_name.is_none())
        else {
            return;
        };
        let path = doc.path.clone();
        let (size, modified) = (doc.file_size, doc.modified);
        let next = self.catalog.adjacent_wrapped(1);
        self.desktop_job(ctx, move || {
            let recycle = || {
                let metadata = std::fs::metadata(&path).map_err(|e| e.to_string())?;
                if !metadata.is_file()
                    || metadata.len() != size
                    || metadata.modified().ok() != modified
                {
                    return Err("El archivo ha cambiado. Ábrelo de nuevo.".into());
                }
                let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
                let result = Command::new("gio")
                    .arg("trash")
                    .arg(absolute)
                    .output()
                    .map_err(|e| e.to_string())?;
                if !result.status.success() {
                    return Err(String::from_utf8_lossy(&result.stderr).trim().to_owned());
                }
                Ok(next)
            };
            WorkerEvent::Trashed(recycle())
        });
    }

    fn start_open_pdf(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loading = true;
        self.status = format!("Abriendo PDF {}…", path.display());
        if self.pdf_worker.is_none() {
            match PdfWorker::new(self.pdf_sender.clone(), ctx.clone()) {
                Ok(worker) => self.pdf_worker = Some(worker),
                Err(error) => {
                    self.loading = false;
                    self.status = error;
                    return;
                }
            }
        }
        match self
            .pdf_worker
            .as_ref()
            .map(|worker| worker.open(generation, path))
        {
            Some(Ok(())) => ctx.request_repaint(),
            Some(Err(error)) => {
                self.loading = false;
                self.status = error;
            }
            None => {
                self.loading = false;
                self.status = "No se pudo iniciar el lector PDF.".to_owned();
            }
        }
    }

    fn start_open_archive(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let sender = self.sender.clone();
        let repaint = ctx.clone();
        self.loading = true;
        self.status = format!("Abriendo archivo comprimido {}…", path.display());

        let result = thread::Builder::new()
            .name("kgen-linux-open-archive".into())
            .spawn(move || {
                let result = (|| {
                    let archive = ArchiveCatalog::open(&path)?;
                    let mut last_error = String::new();
                    for index in 0..archive.member_count() {
                        let member = match archive.extract(index) {
                            Ok(member) => member,
                            Err(error) => {
                                last_error = error;
                                continue;
                            }
                        };
                        match Document::load_archive_member(member) {
                            Ok(document) => {
                                return Ok((
                                    document,
                                    FolderCatalog::default(),
                                    Some(archive),
                                    Some(index),
                                ));
                            }
                            Err(error) => last_error = error,
                        }
                    }
                    Err(if last_error.is_empty() {
                        "El archivo no contiene imágenes que se puedan abrir.".to_owned()
                    } else {
                        last_error
                    })
                })();
                let _ = sender.send(WorkerEvent::Opened {
                    generation,
                    result: Box::new(result),
                });
                repaint.request_repaint();
            });
        if let Err(error) = result {
            self.loading = false;
            self.status = format!("No se pudo iniciar la carga del archivo: {error}");
        }
    }

    fn start_open_archive_member(
        &mut self,
        archive: ArchiveCatalog,
        index: usize,
        ctx: &egui::Context,
    ) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let sender = self.sender.clone();
        let repaint = ctx.clone();
        self.loading = true;
        self.status = archive
            .member_name(index)
            .map(|name| format!("Abriendo {name}…"))
            .unwrap_or_else(|| "Abriendo imagen comprimida…".to_owned());

        let result = thread::Builder::new()
            .name("kgen-linux-open-archive-member".into())
            .spawn(move || {
                let result = archive
                    .extract(index)
                    .and_then(Document::load_archive_member)
                    .map(|document| {
                        (
                            document,
                            FolderCatalog::default(),
                            Some(archive),
                            Some(index),
                        )
                    });
                let _ = sender.send(WorkerEvent::Opened {
                    generation,
                    result: Box::new(result),
                });
                repaint.request_repaint();
            });
        if let Err(error) = result {
            self.loading = false;
            self.status = format!("No se pudo iniciar la carga: {error}");
        }
    }

    fn start_save(&mut self, destination: PathBuf, ctx: &egui::Context) {
        if self.loading {
            return;
        }
        let Some(document) = &self.document else {
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let sender = self.sender.clone();
        let repaint = ctx.clone();
        let source = document.path.clone();
        let source_lease = document.source_lease();
        let expected_size = document.file_size;
        let expected_modified = document.modified;
        let edits = document.edits.clone();
        self.saving = true;
        self.loading = true;
        self.status = format!(
            "Guardando {}…",
            destination
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        );

        let result = thread::Builder::new()
            .name("kgen-linux-save-image".into())
            .spawn(move || {
                let _source_lease = source_lease;
                let result = image::save(
                    &source,
                    expected_size,
                    expected_modified,
                    &edits,
                    &destination,
                );
                let _ = sender.send(WorkerEvent::Saved {
                    generation,
                    path: destination,
                    result,
                });
                repaint.request_repaint();
            });
        if let Err(error) = result {
            self.loading = false;
            self.saving = false;
            self.status = format!("No se pudo iniciar el guardado: {error}");
        }
    }

    fn pick_and_open(&mut self, ctx: &egui::Context) {
        let mut extensions = image::supported_extensions();
        extensions.extend(["zip".to_owned(), "cbz".to_owned(), "pdf".to_owned()]);
        extensions.extend(
            crate::catalog::VIDEO_EXTENSIONS
                .iter()
                .map(|extension| (*extension).to_owned()),
        );
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Archivos admitidos", &extensions)
            .pick_file()
        {
            self.request(Transition::Open(path), ctx);
        }
    }

    fn pick_save_path(&mut self, ctx: &egui::Context) {
        let Some(document) = &self.document else {
            return;
        };
        let extensions: Vec<String> = ImageFormatChoice::extensions();
        let suggested_source = document
            .member_name
            .as_deref()
            .map(Path::new)
            .unwrap_or(&document.display_path);
        let suggested = suggested_source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "imagen.png".to_owned());
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Formatos de imagen", &extensions)
            .set_file_name(suggested)
            .save_file()
        {
            let path = ensure_image_extension(path);
            self.start_save(path, ctx);
        }
    }

    fn poll_workers(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                WorkerEvent::VideoError(message) => self.status = message,
                WorkerEvent::Captured(result) => {
                    self.loading = false;
                    match result {
                        Ok(Some(path)) => self.request(Transition::Open(path), ctx),
                        Ok(None) => {}
                        Err(error) => {
                            self.status = format!("No se pudo realizar la captura: {error}")
                        }
                    }
                }
                WorkerEvent::Trashed(result) => {
                    self.loading = false;
                    match result {
                        Ok(next) => {
                            self.document = None;
                            self.status = "Imagen enviada a la Papelera.".into();
                            self.show_resize = false;
                            self.show_canvas = false;
                            self.crop_mode = false;
                            self.crop_drag = None;
                            self.texture = None;
                            self.catalog = FolderCatalog::default();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Title("KGen View".into()));
                            if let Some(path) = next {
                                self.start_open(path, ctx);
                            }
                        }
                        Err(error) => {
                            self.status = format!("No se pudo enviar a la Papelera: {error}")
                        }
                    }
                }
                WorkerEvent::Opened { generation, result } if generation == self.generation => {
                    self.loading = false;
                    match *result {
                        Ok((document, catalog, archive, archive_index)) => {
                            self.pdf = None;
                            self.status = format!(
                                "{} · {} × {} · {}",
                                document.format,
                                document.size.0,
                                document.size.1,
                                human_bytes(document.file_size)
                            );
                            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                                "{} — KGen View",
                                display_source(&document)
                            )));
                            self.document = Some(document);
                            self.show_resize = false;
                            self.show_canvas = false;
                            self.pan = Vec2::ZERO;
                            self.catalog = catalog;
                            self.archive = archive;
                            self.archive_index = archive_index;
                            self.last_animation_tick = Instant::now();
                            self.animation_playing = true;
                            self.texture = None;
                            self.zoom = None;
                            self.crop_mode = false;
                            self.crop_drag = None;
                        }
                        Err(error) => self.status = format!("No se pudo abrir: {error}"),
                    }
                }
                WorkerEvent::Saved {
                    generation,
                    path,
                    result,
                } if generation == self.generation => {
                    self.saving = false;
                    self.loading = false;
                    match result {
                        Ok(()) => {
                            if let Some(doc) = &mut self.document {
                                doc.changed = false;
                            }
                            self.start_open(path, ctx);
                        }
                        Err(error) => self.status = format!("No se pudo guardar: {error}"),
                    }
                }
                WorkerEvent::Opened { .. } | WorkerEvent::Saved { .. } => {}
            }
        }
        self.poll_pdf_events(ctx);
    }

    fn poll_pdf_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.pdf_events.try_recv() {
            match event {
                PdfEvent::Opened {
                    generation,
                    path,
                    page_count,
                    page,
                    image,
                    catalog,
                } if generation == self.generation => {
                    self.loading = false;
                    self.document = None;
                    self.archive = None;
                    self.archive_index = None;
                    self.catalog = catalog;
                    self.pdf = Some(PdfState {
                        path: path.clone(),
                        page_count,
                        page_index: page,
                        image,
                    });
                    self.texture = None;
                    self.zoom = None;
                    self.crop_mode = false;
                    self.crop_drag = None;
                    self.status = format!("PDF · página {} de {}", page + 1, page_count);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                        "{} — KGen View",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    )));
                }
                PdfEvent::Rendered {
                    generation,
                    page,
                    image,
                } if generation == self.generation => {
                    self.loading = false;
                    if let Some(pdf) = self.pdf.as_mut() {
                        pdf.page_index = page;
                        pdf.image = image;
                        self.status = format!("PDF · página {} de {}", page + 1, pdf.page_count);
                        self.texture = None;
                    }
                }
                PdfEvent::SearchResult { generation, result } if generation == self.generation => {
                    match result {
                        Some(page) => {
                            self.status =
                                format!("Coincidencia encontrada en la página {}", page + 1);
                            self.request_pdf_page(page, ctx);
                        }
                        None => self.status = "No se encontró el texto en el PDF.".to_owned(),
                    }
                }
                PdfEvent::Failed {
                    generation,
                    message,
                } if generation == self.generation => {
                    self.loading = false;
                    self.status = format!("No se pudo procesar el PDF: {message}");
                }
                PdfEvent::Opened { .. }
                | PdfEvent::Rendered { .. }
                | PdfEvent::SearchResult { .. }
                | PdfEvent::Failed { .. } => {}
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if ctx.input(|input| input.key_released(egui::Key::Delete) && input.modifiers.is_none()) {
            self.confirm_trash(ctx);
            return;
        }
        let shortcuts = ctx.input(|input| {
            (
                input.modifiers.command && input.key_pressed(egui::Key::O),
                input.modifiers.command && input.modifiers.shift && input.key_pressed(egui::Key::S),
                input.modifiers.command && input.key_pressed(egui::Key::Z),
                input.modifiers.command && input.key_pressed(egui::Key::Y),
                input.key_pressed(egui::Key::ArrowLeft),
                input.key_pressed(egui::Key::ArrowRight),
                input.key_pressed(egui::Key::Home),
                input.key_pressed(egui::Key::End),
                input.key_pressed(egui::Key::F),
                input.key_pressed(egui::Key::F11),
                input.key_pressed(egui::Key::I),
                input.key_pressed(egui::Key::Escape),
            )
        });
        if shortcuts.0 {
            self.pick_and_open(ctx);
        }
        if shortcuts.1 {
            self.pick_save_path(ctx);
        }
        if shortcuts.2 {
            self.undo();
        }
        if shortcuts.3 {
            self.redo();
        }
        if shortcuts.4 {
            self.step_frame_or_navigate(-1, ctx);
        }
        if shortcuts.5 {
            self.step_frame_or_navigate(1, ctx);
        }
        if shortcuts.6 {
            if self.pdf.is_some() {
                self.request_pdf_page(0, ctx);
            } else if let Some(path) = self.catalog.first() {
                self.request(Transition::Open(path), ctx);
            }
        }
        if shortcuts.7 {
            if let Some(pdf) = self.pdf.as_ref() {
                self.request_pdf_page(pdf.page_count.saturating_sub(1), ctx);
            } else if let Some(path) = self.catalog.last() {
                self.request(Transition::Open(path), ctx);
            }
        }
        if shortcuts.8 {
            self.zoom = None;
        }
        if shortcuts.9 {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        if shortcuts.10 {
            self.show_information = !self.show_information;
        }
        if shortcuts.11 {
            self.crop_mode = false;
            self.crop_drag = None;
            if self.fullscreen {
                self.fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
        }
    }

    fn navigate(&mut self, offset: isize, ctx: &egui::Context) {
        if let (Some(archive), Some(index)) = (&self.archive, self.archive_index)
            && let Some(next) = archive.adjacent_index(index, offset)
        {
            self.request(Transition::Member(archive.clone(), next), ctx);
            return;
        }
        if let Some(path) = self.catalog.adjacent_wrapped(offset) {
            self.request(Transition::Open(path), ctx);
        }
    }

    fn request_pdf_page(&mut self, page: usize, ctx: &egui::Context) {
        if self.loading {
            return;
        }
        let Some(pdf) = self.pdf.as_ref() else {
            return;
        };
        if page >= pdf.page_count || page == pdf.page_index {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loading = true;
        self.status = format!("Cargando página {}…", page + 1);
        let width = (ctx.input(|input| input.content_rect().width().max(512.0) as u32) * 2)
            .clamp(512, 4096);
        let result = self
            .pdf_worker
            .as_ref()
            .map(|worker| worker.render(generation, page, width));
        if let Some(Err(error)) = result {
            self.loading = false;
            self.status = error;
        }
    }

    fn search_pdf(&mut self) {
        if self.loading || self.pdf_search.trim().is_empty() {
            return;
        }
        let Some(pdf) = self.pdf.as_ref() else {
            return;
        };
        let start_page = (pdf.page_index + 1) % pdf.page_count;
        let query = self.pdf_search.trim().to_owned();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        match self
            .pdf_worker
            .as_ref()
            .map(|worker| worker.search(generation, query, start_page))
        {
            Some(Ok(())) => self.status = "Buscando en el PDF…".to_owned(),
            Some(Err(error)) => self.status = error,
            None => self.status = "No hay un lector PDF disponible.".to_owned(),
        }
    }

    fn step_frame(&mut self, offset: isize) {
        if self
            .document
            .as_mut()
            .is_some_and(|document| document.step_frame(offset))
        {
            self.texture = None;
            self.last_animation_tick = Instant::now();
        }
    }

    fn step_frame_or_navigate(&mut self, offset: isize, ctx: &egui::Context) {
        if let Some(pdf) = self.pdf.as_ref() {
            let next = pdf.page_index as isize + offset;
            if (0..pdf.page_count as isize).contains(&next) {
                self.request_pdf_page(next as usize, ctx);
            } else {
                self.navigate(offset, ctx);
            }
            return;
        }
        if self
            .document
            .as_ref()
            .is_some_and(|document| document.animation_frames.len() > 1)
        {
            self.step_frame(offset);
        } else {
            self.navigate(offset, ctx);
        }
    }

    fn undo(&mut self) {
        if let Some(document) = self.document.as_mut()
            && document.undo()
        {
            self.texture = None;
            self.status = "Se deshizo la edición".to_owned();
        }
    }

    fn redo(&mut self) {
        if let Some(document) = self.document.as_mut()
            && document.redo()
        {
            self.texture = None;
            self.status = "Se rehizo la edición".to_owned();
        }
    }

    fn apply_edit(&mut self, edit: Edit) {
        if let Some(document) = self.document.as_mut() {
            document.apply(edit);
            self.texture = None;
            self.zoom = None;
            self.status = "Cambios sin guardar".to_owned();
        }
    }

    fn open_resize_dialog(&mut self) {
        let Some(document) = &self.document else {
            return;
        };
        let (width, height) = document.view_size();
        self.resize_width = width.to_string();
        self.resize_height = height.to_string();
        self.resize_lock_aspect = true;
        self.show_resize = true;
    }

    fn show_resize_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_resize {
            return;
        }
        let Some(document) = &self.document else {
            self.show_resize = false;
            return;
        };
        let current_size = document.view_size();
        let mut open = self.show_resize;
        let mut close = false;
        let mut apply_size = None;
        egui::Window::new("Cambiar tamaño")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                let width_changed = ui
                    .horizontal(|ui| {
                        ui.label("Ancho:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.resize_width).desired_width(100.0),
                        )
                        .changed()
                    })
                    .inner;
                let height_changed = ui
                    .horizontal(|ui| {
                        ui.label("Alto:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.resize_height)
                                .desired_width(100.0),
                        )
                        .changed()
                    })
                    .inner;
                ui.checkbox(&mut self.resize_lock_aspect, "Mantener proporciones");

                if self.resize_lock_aspect
                    && width_changed
                    && let Ok(width) = self.resize_width.parse::<u32>()
                {
                    let height = (f64::from(width) * f64::from(current_size.1)
                        / f64::from(current_size.0))
                    .round()
                    .clamp(1.0, 100_000.0) as u32;
                    self.resize_height = height.to_string();
                } else if self.resize_lock_aspect
                    && height_changed
                    && let Ok(height) = self.resize_height.parse::<u32>()
                {
                    let width = (f64::from(height) * f64::from(current_size.0)
                        / f64::from(current_size.1))
                    .round()
                    .clamp(1.0, 100_000.0) as u32;
                    self.resize_width = width.to_string();
                }

                ui.label("Los valores válidos están entre 1 y 100 000 píxeles.");
                ui.horizontal(|ui| {
                    if ui.button("Aplicar").clicked() {
                        match (
                            self.resize_width.parse::<u32>(),
                            self.resize_height.parse::<u32>(),
                        ) {
                            (Ok(width), Ok(height))
                                if (1..=100_000).contains(&width)
                                    && (1..=100_000).contains(&height) =>
                            {
                                apply_size = Some((width, height));
                                close = true;
                            }
                            _ => {
                                self.status =
                                    "Introduce un ancho y un alto entre 1 y 100 000.".into();
                            }
                        }
                    }
                    if ui.button("Cancelar").clicked() {
                        close = true;
                    }
                });
            });
        self.show_resize = open && !close;
        if let Some(size) = apply_size {
            self.apply_edit(Edit::Resize { size });
        }
    }

    fn open_canvas_dialog(&mut self) {
        let Some(document) = &self.document else {
            return;
        };
        let (width, height) = document.view_size();
        self.canvas_width = width.to_string();
        self.canvas_height = height.to_string();
        self.canvas_horizontal = CanvasAnchor::Center;
        self.canvas_vertical = CanvasAnchor::Center;
        self.canvas_transparent = true;
        self.show_canvas = true;
    }

    fn show_canvas_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_canvas {
            return;
        }
        if self.document.is_none() {
            self.show_canvas = false;
            return;
        }

        let mut open = self.show_canvas;
        let mut close = false;
        let mut apply = None;
        egui::Window::new("Tamaño del lienzo")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Ancho:");
                    ui.add(egui::TextEdit::singleline(&mut self.canvas_width).desired_width(100.0));
                });
                ui.horizontal(|ui| {
                    ui.label("Alto:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.canvas_height).desired_width(100.0),
                    );
                });
                ui.label("Ancla horizontal");
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.canvas_horizontal,
                        CanvasAnchor::Start,
                        "Izquierda",
                    );
                    ui.selectable_value(
                        &mut self.canvas_horizontal,
                        CanvasAnchor::Center,
                        "Centro",
                    );
                    ui.selectable_value(&mut self.canvas_horizontal, CanvasAnchor::End, "Derecha");
                });
                ui.label("Ancla vertical");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.canvas_vertical, CanvasAnchor::Start, "Arriba");
                    ui.selectable_value(&mut self.canvas_vertical, CanvasAnchor::Center, "Centro");
                    ui.selectable_value(&mut self.canvas_vertical, CanvasAnchor::End, "Abajo");
                });
                ui.checkbox(&mut self.canvas_transparent, "Fondo transparente");
                if !self.canvas_transparent {
                    ui.horizontal(|ui| {
                        ui.label("Color de fondo:");
                        ui.color_edit_button_srgba(&mut self.canvas_fill);
                    });
                }
                ui.label("Dimensiones válidas: de 1 a 100 000 píxeles por lado.");
                ui.horizontal(|ui| {
                    if ui.button("Aplicar").clicked() {
                        match (
                            self.canvas_width.parse::<u32>(),
                            self.canvas_height.parse::<u32>(),
                        ) {
                            (Ok(width), Ok(height))
                                if (1..=100_000).contains(&width)
                                    && (1..=100_000).contains(&height) =>
                            {
                                let fill = if self.canvas_transparent {
                                    Color32::TRANSPARENT
                                } else {
                                    self.canvas_fill
                                };
                                apply = Some((width, height, fill.to_srgba_unmultiplied()));
                                close = true;
                            }
                            _ => {
                                self.status =
                                    "Introduce un ancho y un alto entre 1 y 100 000.".into();
                            }
                        }
                    }
                    if ui.button("Cancelar").clicked() {
                        close = true;
                    }
                });
            });
        self.show_canvas = open && !close;
        if let Some((width, height, fill)) = apply {
            self.apply_edit(Edit::Canvas {
                size: (width, height),
                horizontal: self.canvas_horizontal,
                vertical: self.canvas_vertical,
                fill,
            });
        }
    }

    fn refresh_texture(&mut self, ctx: &egui::Context) {
        if self.texture.is_some() {
            return;
        }
        let image = if let Some(document) = &self.document {
            ColorImage::from_rgba_unmultiplied(
                [
                    document.preview.width() as usize,
                    document.preview.height() as usize,
                ],
                document.preview.as_raw(),
            )
        } else if let Some(pdf) = &self.pdf {
            ColorImage::from_rgba_unmultiplied([pdf.image.width, pdf.image.height], &pdf.image.rgba)
        } else {
            self.texture = None;
            return;
        };
        self.texture = Some(ctx.load_texture("kgen-linux-image", image, TextureOptions::LINEAR));
    }

    fn draw_toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Captura").clicked() {
                self.capture(ctx);
            }
            if ui
                .add_enabled(
                    self.document
                        .as_ref()
                        .is_some_and(|doc| doc.member_name.is_none()),
                    egui::Button::new("Papelera"),
                )
                .clicked()
            {
                self.confirm_trash(ctx);
            }
            if ui.button("Abrir").clicked() {
                self.pick_and_open(ctx);
            }
            if ui
                .add_enabled(self.document.is_some(), egui::Button::new("Guardar como"))
                .clicked()
            {
                self.pick_save_path(ctx);
            }
            if ui
                .add_enabled(
                    self.document.is_some() || self.pdf.is_some(),
                    egui::Button::new("Anterior"),
                )
                .clicked()
            {
                self.step_frame_or_navigate(-1, ctx);
            }
            if ui
                .add_enabled(
                    self.document.is_some() || self.pdf.is_some(),
                    egui::Button::new("Siguiente"),
                )
                .clicked()
            {
                self.step_frame_or_navigate(1, ctx);
            }
            if self
                .document
                .as_ref()
                .is_some_and(|document| document.animation_frames.len() > 1)
            {
                if ui.button("Fotograma anterior").clicked() {
                    self.step_frame(-1);
                }
                if ui.button("Fotograma siguiente").clicked() {
                    self.step_frame(1);
                }
            }
            ui.separator();
            if ui
                .add_enabled(
                    self.document.is_some(),
                    egui::Button::new("Girar izquierda"),
                )
                .clicked()
            {
                self.apply_edit(Edit::RotateLeft);
            }
            if ui
                .add_enabled(self.document.is_some(), egui::Button::new("Cambiar tamaño"))
                .clicked()
            {
                self.open_resize_dialog();
            }
            if ui
                .add_enabled(
                    self.document.is_some(),
                    egui::Button::new("Tamaño del lienzo"),
                )
                .clicked()
            {
                self.open_canvas_dialog();
            }
            if ui
                .add_enabled(self.document.is_some(), egui::Button::new("Girar derecha"))
                .clicked()
            {
                self.apply_edit(Edit::RotateRight);
            }
            if ui
                .add_enabled(self.document.is_some(), egui::Button::new("Voltear H"))
                .clicked()
            {
                self.apply_edit(Edit::FlipHorizontal);
            }
            if ui
                .add_enabled(self.document.is_some(), egui::Button::new("Voltear V"))
                .clicked()
            {
                self.apply_edit(Edit::FlipVertical);
            }
            if ui
                .add_enabled(
                    self.document
                        .as_ref()
                        .is_some_and(|doc| !doc.undo.is_empty()),
                    egui::Button::new("Deshacer"),
                )
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(
                    self.document
                        .as_ref()
                        .is_some_and(|doc| !doc.redo.is_empty()),
                    egui::Button::new("Rehacer"),
                )
                .clicked()
            {
                self.redo();
            }
            let crop_button = egui::Button::new(if self.crop_mode {
                "Selecciona recorte…"
            } else {
                "Recortar"
            })
            .selected(self.crop_mode);
            if ui
                .add_enabled(self.document.is_some(), crop_button)
                .clicked()
            {
                self.crop_mode = !self.crop_mode;
                self.crop_drag = None;
            }
            ui.separator();
            if ui.button("Ajustar").clicked() {
                self.zoom = None;
            }
            if ui
                .add_enabled(
                    self.document.is_some() || self.pdf.is_some(),
                    egui::Button::new("100 %"),
                )
                .clicked()
            {
                self.zoom = Some(1.0);
            }
            if ui
                .add_enabled(
                    self.document.is_some() || self.pdf.is_some(),
                    egui::Button::new("−"),
                )
                .clicked()
            {
                self.zoom =
                    Some((self.zoom.unwrap_or(self.fit_scale) / 1.2).max(self.fit_scale.min(0.05)));
            }
            if ui
                .add_enabled(
                    self.document.is_some() || self.pdf.is_some(),
                    egui::Button::new("+"),
                )
                .clicked()
            {
                self.zoom = Some((self.zoom.unwrap_or(self.fit_scale) * 1.2).min(16.0));
            }
            if ui.button("Información").clicked() {
                self.show_information = true;
            }
            if ui
                .button(if self.dark_theme {
                    "Tema claro"
                } else {
                    "Tema oscuro"
                })
                .clicked()
            {
                self.dark_theme = !self.dark_theme;
                ctx.set_visuals(if self.dark_theme {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
            }
            if ui
                .button(if self.fullscreen {
                    "Salir pantalla completa"
                } else {
                    "Pantalla completa"
                })
                .clicked()
            {
                self.fullscreen = !self.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
            if ui
                .button(if self.slideshow {
                    "Detener presentación"
                } else {
                    "Presentación"
                })
                .clicked()
            {
                self.slideshow = !self.slideshow;
                self.last_slideshow_tick = Instant::now();
            }
            if self
                .document
                .as_ref()
                .is_some_and(|document| document.animation_frames.len() > 1)
                && ui
                    .button(if self.animation_playing {
                        "Pausar GIF"
                    } else {
                        "Reproducir GIF"
                    })
                    .clicked()
            {
                self.animation_playing = !self.animation_playing;
                self.last_animation_tick = Instant::now();
            }
            if self.pdf.is_some() {
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(&mut self.pdf_search)
                        .hint_text("Buscar en el PDF")
                        .desired_width(150.0),
                );
                if ui.button("Buscar").clicked() {
                    self.search_pdf();
                }
            }
        });
    }

    fn draw_canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.refresh_texture(ctx);
        let status_height = 25.0;
        let canvas_height = (ui.available_height() - status_height - 6.0).max(80.0);
        let (canvas, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), canvas_height),
            Sense::hover(),
        );
        ui.painter()
            .rect_filled(canvas, 0.0, ui.visuals().extreme_bg_color);

        let logical_size = if let Some(document) = self.document.as_ref() {
            document.view_size()
        } else if let Some(pdf) = self.pdf.as_ref() {
            (pdf.image.width as u32, pdf.image.height as u32)
        } else {
            let message = if self.loading {
                "Cargando archivo…"
            } else {
                "Abre una imagen, PDF o arrastra un archivo aquí"
            };
            ui.painter().text(
                canvas.center(),
                egui::Align2::CENTER_CENTER,
                message,
                egui::FontId::proportional(22.0),
                ui.visuals().weak_text_color(),
            );
            let _ = ui.interact(
                canvas,
                ui.make_persistent_id("kgen-drop-target"),
                Sense::click(),
            );
            self.draw_status(ui);
            return;
        };
        let Some(texture) = self.texture.as_ref() else {
            self.draw_status(ui);
            return;
        };
        let fit_scale = (canvas.width() / logical_size.0 as f32)
            .min(canvas.height() / logical_size.1 as f32)
            .min(1.0);
        self.fit_scale = fit_scale;
        let scale = self.zoom.unwrap_or(fit_scale);
        let display_size = Vec2::new(logical_size.0 as f32 * scale, logical_size.1 as f32 * scale);
        let limit = ((display_size - canvas.size()) * 0.5).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-limit, limit);
        let image_rect = Rect::from_center_size(canvas.center() + self.pan, display_size);
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ui.painter()
            .with_clip_rect(canvas)
            .image(texture.id(), image_rect, uv, Color32::WHITE);
        let response = ui.interact(
            image_rect.intersect(canvas),
            ui.make_persistent_id("kgen-image-canvas"),
            Sense::click_and_drag(),
        );
        if !self.crop_mode && response.dragged() {
            self.pan += response.drag_delta();
            ctx.request_repaint();
        } else if !self.crop_mode && self.document.is_some() && response.double_clicked() {
            self.zoom = None;
            self.pan = Vec2::ZERO;
            ctx.request_repaint();
        }
        if self.crop_mode && self.document.is_some() {
            if response.drag_started()
                && let Some(position) = response.interact_pointer_pos()
            {
                self.crop_drag = Some((position, position));
            }
            if response.dragged()
                && let (Some((start, _)), Some(position)) =
                    (self.crop_drag, response.interact_pointer_pos())
            {
                self.crop_drag = Some((start, position));
            }
            if let Some((start, end)) = self.crop_drag {
                let selection = Rect::from_two_pos(start, end).intersect(image_rect);
                ui.painter().with_clip_rect(canvas).rect_stroke(
                    selection,
                    0.0,
                    egui::Stroke::new(2.0, Color32::from_rgb(255, 140, 50)),
                    egui::StrokeKind::Inside,
                );
            }
            if response.drag_stopped() {
                if let (Some((start, _)), Some(end)) = (
                    self.crop_drag,
                    ctx.input(|input| input.pointer.latest_pos()),
                ) {
                    let start = start.clamp(image_rect.min, image_rect.max);
                    let end = end.clamp(image_rect.min, image_rect.max);
                    let left = start.x.min(end.x);
                    let right = start.x.max(end.x);
                    let top = start.y.min(end.y);
                    let bottom = start.y.max(end.y);
                    let bounds = (
                        ((left - image_rect.left()) / image_rect.width() * logical_size.0 as f32)
                            .floor()
                            .max(0.0) as u32,
                        ((top - image_rect.top()) / image_rect.height() * logical_size.1 as f32)
                            .floor()
                            .max(0.0) as u32,
                        ((right - image_rect.left()) / image_rect.width() * logical_size.0 as f32)
                            .ceil()
                            .min(logical_size.0 as f32) as u32,
                        ((bottom - image_rect.top()) / image_rect.height() * logical_size.1 as f32)
                            .ceil()
                            .min(logical_size.1 as f32) as u32,
                    );
                    if bounds.2 > bounds.0 && bounds.3 > bounds.1 {
                        self.apply_edit(Edit::Crop {
                            bounds,
                            source_size: logical_size,
                        });
                    }
                }
                self.crop_drag = None;
                self.crop_mode = false;
            }
        }
        self.draw_status(ui);
    }

    fn draw_status(&self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if let Some(document) = &self.document {
                let current_size = document.view_size();
                let index = self
                    .archive
                    .as_ref()
                    .and_then(|archive| {
                        self.archive_index
                            .map(|index| format!(" · {} / {}", index + 1, archive.member_count()))
                    })
                    .or_else(|| {
                        self.catalog
                            .index
                            .map(|index| format!(" · {} / {}", index + 1, self.catalog.files.len()))
                    })
                    .unwrap_or_default();
                let frame = if document.animation_frames.len() > 1 {
                    format!(
                        " · fotograma {} / {}",
                        document.frame_index + 1,
                        document.animation_frames.len()
                    )
                } else {
                    String::new()
                };
                ui.label(format!(
                    "{}{} · {} × {} · {}{}{}",
                    document.format,
                    if document.changed { " *" } else { "" },
                    current_size.0,
                    current_size.1,
                    human_bytes(document.file_size),
                    index,
                    frame,
                ));
                ui.separator();
                ui.label(display_source(document));
            } else if let Some(pdf) = &self.pdf {
                ui.label(format!(
                    "PDF · página {} / {}",
                    pdf.page_index + 1,
                    pdf.page_count
                ));
                ui.separator();
                ui.label(pdf.path.display().to_string());
            } else {
                ui.label("KGen View para Debian");
            }
            if self.loading {
                ui.spinner();
            }
        });
    }

    fn show_information(&mut self, ctx: &egui::Context) {
        if !self.show_information {
            return;
        }
        if self.document.is_none() && self.pdf.is_none() {
            self.show_information = false;
            return;
        }
        let mut open = self.show_information;
        egui::Window::new(if self.pdf.is_some() {
            "Información del PDF"
        } else {
            "Información de imagen"
        })
        .open(&mut open)
        .collapsible(false)
        .show(ctx, |ui| {
            if let Some(pdf) = self.pdf.as_ref() {
                ui.label(format!("Archivo: {}", pdf.path.display()));
                ui.label(format!("Páginas: {}", pdf.page_count));
                ui.label(format!("Página actual: {}", pdf.page_index + 1));
                return;
            }
            let Some(document) = self.document.as_ref() else {
                return;
            };
            ui.label(format!("Archivo: {}", display_source(document)));
            ui.label(format!("Formato: {}", document.format));
            ui.label(format!(
                "Tamaño original: {} × {}",
                document.size.0, document.size.1
            ));
            let current = document.view_size();
            ui.label(format!("Tamaño editado: {} × {}", current.0, current.1));
            ui.label(format!("Peso: {}", human_bytes(document.file_size)));
            if document.changed {
                ui.label("Hay cambios pendientes de guardar.");
            }
            if document.animation_frames.len() > 1 {
                ui.label(format!(
                    "Fotograma: {} / {}",
                    document.frame_index + 1,
                    document.animation_frames.len()
                ));
            }
        });
        self.show_information = open;
    }

    fn show_error(&mut self, ctx: &egui::Context) {
        if self.status.is_empty() || self.loading {
            return;
        }
        if self.status.starts_with("No se pudo") || self.status.starts_with("El archivo") {
            egui::Window::new("KGen View")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 60.0))
                .show(ctx, |ui| {
                    ui.label(&self.status);
                    if ui.button("Cerrar").clicked() {
                        self.status.clear();
                    }
                });
        }
    }

    fn tick_slideshow(&mut self, ctx: &egui::Context) {
        if !self.slideshow || self.loading {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        if self.last_slideshow_tick.elapsed() >= self.slideshow_interval {
            self.last_slideshow_tick = Instant::now();
            self.step_frame_or_navigate(1, ctx);
        }
    }

    fn tick_animation(&mut self, ctx: &egui::Context) {
        if !self.animation_playing {
            return;
        }
        let Some(document) = &self.document else {
            return;
        };
        if document.animation_frames.len() < 2 {
            return;
        }
        let delay = document.frame_delay();
        ctx.request_repaint_after(delay);
        if self.last_animation_tick.elapsed() >= delay {
            self.step_frame(1);
        }
    }
}

impl eframe::App for LinuxViewer {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(path) = self.startup_path.take() {
            self.start_open(path, &ctx);
        }
        self.poll_workers(&ctx);
        if ctx.input(|i| i.viewport().close_requested())
            && (self.saving || self.document.as_ref().is_some_and(|d| d.changed))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request(Transition::Close, &ctx);
        }
        if self.pending.is_some() {
            egui::Modal::new(egui::Id::unique("leave")).show(&ctx, |ui| {
                let trash = matches!(self.pending, Some(Transition::Trash));
                if trash {
                    ui.heading("¿Enviar esta imagen a la Papelera?");
                    if let Some(doc) = &self.document {
                        ui.label(display_source(doc));
                    }
                } else {
                    ui.heading("Hay cambios sin guardar");
                }
                if self.document.as_ref().is_some_and(|doc| doc.changed) {
                    ui.label("Si continúas se perderán las ediciones de esta imagen.");
                }
                ui.horizontal(|ui| {
                    if ui.button("Volver a la imagen").clicked() {
                        self.pending = None;
                    }
                    if ui
                        .button(if trash {
                            "Enviar a la Papelera"
                        } else {
                            "Descartar y continuar"
                        })
                        .clicked()
                        && let Some(action) = self.pending.take()
                    {
                        self.proceed(action, &ctx);
                    }
                });
            });
            if self.pending.is_none() {
                ctx.request_repaint();
            }
            return;
        }
        if !self.loading {
            self.handle_shortcuts(&ctx);
        }
        self.tick_slideshow(&ctx);
        self.tick_animation(&ctx);

        ui.vertical(|ui| {
            if self.loading {
                ui.disable();
            }
            self.draw_toolbar(ui, &ctx);
            ui.separator();
            self.draw_canvas(ui, &ctx);
        });
        if self.loading {
            return;
        }
        self.show_information(&ctx);
        self.show_resize_dialog(&ctx);
        self.show_canvas_dialog(&ctx);
        self.show_error(&ctx);

        let dropped_files = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect::<Vec<_>>()
        });
        if let Some(path) = dropped_files.into_iter().next() {
            self.request(Transition::Open(path), &ctx);
        }
    }
}

enum ImageFormatChoice {}

impl ImageFormatChoice {
    fn extensions() -> Vec<String> {
        image::writable_extensions()
    }
}

fn ensure_image_extension(path: PathBuf) -> PathBuf {
    if path.extension().is_some() {
        return path;
    }
    path.with_extension("png")
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn display_source(document: &Document) -> String {
    match &document.member_name {
        Some(member) => format!("{} · {member}", document.display_path.display()),
        None => document.display_path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_requires_confirmation_and_excludes_archive_members() -> Result<(), String> {
        let ctx = egui::Context::default();
        let mut viewer = LinuxViewer::new(None);
        viewer.document = Some(Document::load(Path::new("resources/kgen-view-logo.png"))?);
        viewer.slideshow = true;
        viewer.confirm_trash(&ctx);
        assert!(matches!(viewer.pending.take(), Some(Transition::Trash)));
        assert!(!viewer.slideshow);
        viewer.document.as_mut().unwrap().member_name = Some("image.png".into());
        viewer.confirm_trash(&ctx);
        assert!(viewer.pending.is_none());
        Ok(())
    }

    #[test]
    fn navigating_or_closing_requires_a_decision_after_editing() -> Result<(), String> {
        let ctx = egui::Context::default();
        let mut viewer = LinuxViewer::new(None);
        viewer.document = Some(Document::load(Path::new("resources/kgen-view-logo.png"))?);
        viewer.apply_edit(Edit::FlipHorizontal);
        viewer.slideshow = true;
        viewer.request(Transition::Open("next.pdf".into()), &ctx);
        assert!(matches!(viewer.pending.take(), Some(Transition::Open(_))));
        assert!(!viewer.slideshow && !viewer.loading);
        viewer.request(Transition::Close, &ctx);
        assert!(matches!(viewer.pending, Some(Transition::Close)));
        assert!(viewer.document.as_ref().is_some_and(|doc| doc.changed));
        Ok(())
    }
}

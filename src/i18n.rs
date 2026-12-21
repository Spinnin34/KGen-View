#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Language {
    Spanish,
    English,
}

impl Language {
    pub fn detect() -> Self {
        let language = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        if language & 0x03ff == 0x000a {
            Self::Spanish
        } else {
            Self::English
        }
    }

    /// Text used in a single place, next to the code that shows it.
    pub fn pick<'a>(self, spanish: &'a str, english: &'a str) -> &'a str {
        match self {
            Self::Spanish => spanish,
            Self::English => english,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Spanish => Self::English,
            Self::English => Self::Spanish,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Text {
    AppTitle,
    File,
    Edit,
    Image,
    View,
    Options,
    Help,
    Open,
    SaveAs,
    Exit,
    Undo,
    Redo,
    Copy,
    Crop,
    Histogram,
    CanvasSize,
    ResizeImage,
    Delete,
    RotateLeft,
    RotateRight,
    FlipHorizontal,
    FlipVertical,
    Previous,
    Next,
    AutoAdvance,
    AlwaysOnTop,
    ActualSize,
    Fit,
    FitWidth,
    Fullscreen,
    Slideshow,
    PauseAnimation,
    PreviousPage,
    NextPage,
    Reload,
    Information,
    OpenFolder,
    CopyPath,
    LanguageMenu,
    Theme,
    About,
    Loading,
    NoImage,
    Unsupported,
    CodecMissing,
    DownloadUpdate,
    CheckUpdate,
    CheckingUpdate,
    DownloadingUpdate,
    InstallingUpdate,
    SaveChanges,
    ConfirmDelete,
    Error,
    ToolbarOpen,
    ToolbarSaveAs,
    ToolbarPrevious,
    ToolbarNext,
    ToolbarInformation,
    ToolbarCopy,
    ToolbarOpenRemote,
    ToolbarRotateLeft,
    ToolbarRotateRight,
    ToolbarFullscreen,
    RemoteWait,
    RemoteNeedUrl,
    RemoteReading,
    RemoteDownloading,
    RemoteDownloadingPreview,
    RemotePreviewBeforeEdit,
    RemoteCatalogEmpty,
    RemoteManifestFailed,
    RemotePreviewUnavailable,
    RemoteStartFailed,
    RemoteDownloadStartFailed,
    ConvertingCopy,
}

pub fn tr(lang: Language, key: Text) -> &'static str {
    use Text::*;
    match (lang, key) {
        (Language::Spanish, AppTitle) => "KGen View",
        (Language::Spanish, File) => "Archivo",
        (Language::Spanish, Edit) => "Editar",
        (Language::Spanish, Image) => "Imagen",
        (Language::Spanish, View) => "Ver",
        (Language::Spanish, Options) => "Opciones",
        (Language::Spanish, Help) => "Ayuda",
        (Language::Spanish, Open) => "Abrir...\tCtrl+O",
        (Language::Spanish, SaveAs) => "Guardar como...\tCtrl+Mayús+S",
        (Language::Spanish, Exit) => "Salir",
        (Language::Spanish, Undo) => "Deshacer\tCtrl+Z",
        (Language::Spanish, Redo) => "Rehacer\tCtrl+Y",
        (Language::Spanish, Copy) => "Copiar imagen\tCtrl+C",
        (Language::Spanish, Crop) => "Recortar selección\tCtrl+Mayús+X",
        (Language::Spanish, Histogram) => "Histograma…",
        (Language::Spanish, CanvasSize) => "Cambiar tamaño del lienzo…",
        (Language::Spanish, ResizeImage) => "Redimensionar imagen…",
        (Language::Spanish, Delete) => "Enviar a la Papelera\tSupr",
        (Language::Spanish, RotateLeft) => "Girar 90° a la izquierda",
        (Language::Spanish, RotateRight) => "Girar 90° a la derecha",
        (Language::Spanish, FlipHorizontal) => "Voltear horizontalmente",
        (Language::Spanish, FlipVertical) => "Voltear verticalmente",
        (Language::Spanish, Previous) => "Anterior",
        (Language::Spanish, Next) => "Siguiente",
        (Language::Spanish, AutoAdvance) => "Avance automático",
        (Language::Spanish, AlwaysOnTop) => "Siempre encima",
        (Language::Spanish, ActualSize) => "Tamaño real\t1",
        (Language::Spanish, Fit) => "Encajar\tF",
        (Language::Spanish, FitWidth) => "Ajustar al ancho",
        (Language::Spanish, Fullscreen) => "Pantalla completa\tF11",
        (Language::Spanish, Slideshow) => "Presentación\tF5",
        (Language::Spanish, PauseAnimation) => "Pausar/reanudar animación\tEspacio",
        (Language::Spanish, PreviousPage) => "Página/fotograma anterior\tRePág",
        (Language::Spanish, NextPage) => "Página/fotograma siguiente\tAvPág",
        (Language::Spanish, Reload) => "Recargar\tF9",
        (Language::Spanish, Information) => "Información de imagen\tI",
        (Language::Spanish, OpenFolder) => "Abrir carpeta contenedora",
        (Language::Spanish, CopyPath) => "Copiar ruta",
        (Language::Spanish, LanguageMenu) => "Idioma: Español / English",
        (Language::Spanish, Theme) => "Alternar tema claro/oscuro",
        (Language::Spanish, About) => "Acerca de KGen View",
        (Language::Spanish, Loading) => "Cargando…",
        (Language::Spanish, NoImage) => "Abre o arrastra una imagen",
        (Language::Spanish, Unsupported) => "No se pudo abrir la imagen.",
        (Language::Spanish, CodecMissing) => "Puede faltar el codec de Windows para este formato.",
        (Language::Spanish, DownloadUpdate) => "Descargar actualización",
        (Language::Spanish, CheckUpdate) => "Buscar actualizaciones…",
        (Language::Spanish, CheckingUpdate) => "Buscando actualizaciones…",
        (Language::Spanish, DownloadingUpdate) => "Descargando actualización…",
        (Language::Spanish, InstallingUpdate) => "Instalando actualización…",
        (Language::Spanish, SaveChanges) => {
            "La imagen tiene cambios sin guardar. ¿Quieres guardarlos?"
        }
        (Language::Spanish, ConfirmDelete) => "¿Enviar esta imagen a la Papelera?",
        (Language::Spanish, Error) => "Error",
        (Language::Spanish, ToolbarOpen) => "Abrir",
        (Language::Spanish, ToolbarSaveAs) => "Guardar como",
        (Language::Spanish, ToolbarPrevious) => "Anterior",
        (Language::Spanish, ToolbarNext) => "Siguiente",
        (Language::Spanish, ToolbarInformation) => "Información",
        (Language::Spanish, ToolbarCopy) => "Copiar imagen",
        (Language::Spanish, ToolbarOpenRemote) => "Abrir enlace remoto",
        (Language::Spanish, ToolbarRotateLeft) => "Girar a la izquierda",
        (Language::Spanish, ToolbarRotateRight) => "Girar a la derecha",
        (Language::Spanish, ToolbarFullscreen) => "Pantalla completa",
        (Language::Spanish, RemoteWait) => "Espera a que termine la solicitud de imágenes.",
        (Language::Spanish, RemoteNeedUrl) => {
            "Copia un enlace HTTPS de imagen o catálogo y vuelve a pulsar Abrir enlace. También puedes configurar un enlace API desde Información de imagen."
        }
        (Language::Spanish, RemoteReading) => "Leyendo el catálogo remoto…",
        (Language::Spanish, RemoteDownloading) => "Descargando imagen remota…",
        (Language::Spanish, RemoteDownloadingPreview) => "Descargando previsualización remota…",
        (Language::Spanish, RemotePreviewBeforeEdit) => {
            "Cargando la imagen original antes de editar…"
        }
        (Language::Spanish, RemoteCatalogEmpty) => {
            "El catálogo remoto no contiene imágenes compatibles."
        }
        (Language::Spanish, RemoteManifestFailed) => {
            "No se pudieron cargar más imágenes del catálogo remoto."
        }
        (Language::Spanish, RemotePreviewUnavailable) => "La previsualización no está disponible.",
        (Language::Spanish, RemoteStartFailed) => "No se pudo iniciar la lectura remota",
        (Language::Spanish, RemoteDownloadStartFailed) => "No se pudo iniciar la descarga",
        (Language::Spanish, ConvertingCopy) => "Convirtiendo una copia en segundo plano…",

        (Language::English, AppTitle) => "KGen View",
        (Language::English, File) => "File",
        (Language::English, Edit) => "Edit",
        (Language::English, Image) => "Image",
        (Language::English, View) => "View",
        (Language::English, Options) => "Options",
        (Language::English, Help) => "Help",
        (Language::English, Open) => "Open...\tCtrl+O",
        (Language::English, SaveAs) => "Save as...\tCtrl+Shift+S",
        (Language::English, Exit) => "Exit",
        (Language::English, Undo) => "Undo\tCtrl+Z",
        (Language::English, Redo) => "Redo\tCtrl+Y",
        (Language::English, Copy) => "Copy image\tCtrl+C",
        (Language::English, Crop) => "Crop selection\tCtrl+Shift+X",
        (Language::English, Histogram) => "Histogram…",
        (Language::English, CanvasSize) => "Canvas size…",
        (Language::English, ResizeImage) => "Resize image…",
        (Language::English, Delete) => "Move to Recycle Bin\tDel",
        (Language::English, RotateLeft) => "Rotate 90° left",
        (Language::English, RotateRight) => "Rotate 90° right",
        (Language::English, FlipHorizontal) => "Flip horizontally",
        (Language::English, FlipVertical) => "Flip vertically",
        (Language::English, Previous) => "Previous",
        (Language::English, Next) => "Next",
        (Language::English, AutoAdvance) => "Auto advance",
        (Language::English, AlwaysOnTop) => "Always on top",
        (Language::English, ActualSize) => "Actual size\t1",
        (Language::English, Fit) => "Fit\tF",
        (Language::English, FitWidth) => "Fit width",
        (Language::English, Fullscreen) => "Fullscreen\tF11",
        (Language::English, Slideshow) => "Slideshow\tF5",
        (Language::English, PauseAnimation) => "Pause/resume animation\tSpace",
        (Language::English, PreviousPage) => "Previous page/frame\tPage Up",
        (Language::English, NextPage) => "Next page/frame\tPage Down",
        (Language::English, Reload) => "Reload\tF9",
        (Language::English, Information) => "Image information\tI",
        (Language::English, OpenFolder) => "Open containing folder",
        (Language::English, CopyPath) => "Copy path",
        (Language::English, LanguageMenu) => "Language: Español / English",
        (Language::English, Theme) => "Toggle light/dark theme",
        (Language::English, About) => "About KGen View",
        (Language::English, Loading) => "Loading…",
        (Language::English, NoImage) => "Open or drop an image",
        (Language::English, Unsupported) => "The image could not be opened.",
        (Language::English, CodecMissing) => "The Windows codec for this format may be missing.",
        (Language::English, DownloadUpdate) => "Download update",
        (Language::English, CheckUpdate) => "Check for updates…",
        (Language::English, CheckingUpdate) => "Checking for updates…",
        (Language::English, DownloadingUpdate) => "Downloading update…",
        (Language::English, InstallingUpdate) => "Installing update…",
        (Language::English, SaveChanges) => {
            "This image has unsaved changes. Do you want to save them?"
        }
        (Language::English, ConfirmDelete) => "Move this image to the Recycle Bin?",
        (Language::English, Error) => "Error",
        (Language::English, ToolbarOpen) => "Open",
        (Language::English, ToolbarSaveAs) => "Save as",
        (Language::English, ToolbarPrevious) => "Previous",
        (Language::English, ToolbarNext) => "Next",
        (Language::English, ToolbarInformation) => "Information",
        (Language::English, ToolbarCopy) => "Copy image",
        (Language::English, ToolbarOpenRemote) => "Open remote link",
        (Language::English, ToolbarRotateLeft) => "Rotate left",
        (Language::English, ToolbarRotateRight) => "Rotate right",
        (Language::English, ToolbarFullscreen) => "Fullscreen",
        (Language::English, RemoteWait) => "Wait for the current image request to finish.",
        (Language::English, RemoteNeedUrl) => {
            "Copy an HTTPS image or catalog link and choose Open link again. You can also configure an API link in Image information."
        }
        (Language::English, RemoteReading) => "Reading remote catalog…",
        (Language::English, RemoteDownloading) => "Downloading remote image…",
        (Language::English, RemoteDownloadingPreview) => "Downloading remote preview…",
        (Language::English, RemotePreviewBeforeEdit) => {
            "Loading the original image before editing…"
        }
        (Language::English, RemoteCatalogEmpty) => {
            "The remote catalog contains no supported images."
        }
        (Language::English, RemoteManifestFailed) => {
            "Could not load more images from the remote catalog."
        }
        (Language::English, RemotePreviewUnavailable) => "The preview is unavailable.",
        (Language::English, RemoteStartFailed) => "Could not start the remote request",
        (Language::English, RemoteDownloadStartFailed) => "Could not start the download",
        (Language::English, ConvertingCopy) => "Converting a copy in the background…",
    }
}

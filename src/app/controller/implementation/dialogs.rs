use super::*;

/// Adds the original extension unless the user typed it too.
fn with_extension(name: &str, extension: Option<&str>) -> String {
    match extension {
        Some(extension)
            if !name.is_empty()
                && !Path::new(name)
                    .extension()
                    .is_some_and(|typed| typed.eq_ignore_ascii_case(extension)) =>
        {
            format!("{name}.{extension}")
        }
        _ => name.to_owned(),
    }
}

#[test]
fn rename_keeps_the_extension_and_dots_in_the_name() {
    assert_eq!(with_extension("playa", Some("jpg")), "playa.jpg");
    assert_eq!(with_extension("playa.JPG", Some("jpg")), "playa.JPG");
    assert_eq!(with_extension("v1.2 final", Some("png")), "v1.2 final.png");
    assert_eq!(with_extension("", Some("png")), "");
    assert_eq!(with_extension("sin", None), "sin");
}

impl AppState {
    pub(super) fn ensure_export_formats(&mut self) -> bool {
        if self.export_formats.is_none() {
            let formats = ImageDocument::available_export_formats().unwrap_or_default();
            self.selected_export_format = formats
                .iter()
                .position(|format| format.accepts_extension("png"))
                .unwrap_or(0);
            self.export_formats = Some(formats);
        }
        self.export_formats
            .as_ref()
            .is_some_and(|formats| !formats.is_empty())
    }

    pub(super) fn open_dialog(&mut self) {
        if let Some(path) = self.choose_file(false) {
            self.open_file(path);
        }
    }

    pub(super) fn choose_file(&self, only_images: bool) -> Option<PathBuf> {
        let mut buffer = vec![0u16; 32768];
        let (media, video, all) = if self.lang() == Language::Spanish {
            (
                "Imágenes, vídeos, PDF y ZIP",
                "Vídeos",
                "Todos los archivos",
            )
        } else {
            ("Images, videos, PDF and ZIP", "Videos", "All files")
        };
        let images = crate::formats::IMAGE_EXTENSIONS
            .iter()
            .chain(crate::formats::ARCHIVE_EXTENSIONS)
            .map(|extension| format!("*.{extension}"))
            .collect::<Vec<_>>()
            .join(";");
        let videos = crate::catalog::VIDEO_EXTENSIONS
            .iter()
            .map(|extension| format!("*.{extension}"))
            .collect::<Vec<_>>()
            .join(";");
        let pdfs = crate::formats::PDF_EXTENSIONS
            .iter()
            .map(|extension| format!("*.{extension}"))
            .collect::<Vec<_>>()
            .join(";");
        let filter = wide_with_nuls(&if only_images {
            let label = self.lang().pick("Imágenes", "Images");
            let images = crate::formats::IMAGE_EXTENSIONS
                .iter()
                .map(|extension| format!("*.{extension}"))
                .collect::<Vec<_>>()
                .join(";");
            format!("{label}\0{images}\0{all}\0*.*\0\0")
        } else {
            format!("{media}\0{images};{videos};{pdfs}\0{video}\0{videos}\0{all}\0*.*\0\0")
        });
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(buffer.as_mut_ptr()),
            nMaxFile: buffer.len() as u32,
            Flags: OFN_EXPLORER
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_HIDEREADONLY
                | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        unsafe { GetOpenFileNameW(&mut dialog) }
            .as_bool()
            .then(|| PathBuf::from(OsString::from_wide(&buffer[..nul_pos(&buffer)])))
    }

    /// Several files of one kind. The list is empty when the user cancels.
    pub(super) fn choose_files(&self, label: &str, patterns: &str, multiple: bool) -> Vec<PathBuf> {
        let all = self.lang().pick("Todos los archivos", "All files");
        let filter = wide_with_nuls(&format!("{label}\0{patterns}\0{all}\0*.*\0\0"));
        let mut buffer = vec![0u16; if multiple { 262_144 } else { 32_768 }];
        let mut flags = OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR;
        if multiple {
            flags |= windows::Win32::UI::Controls::Dialogs::OFN_ALLOWMULTISELECT;
        }
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(buffer.as_mut_ptr()),
            nMaxFile: buffer.len() as u32,
            Flags: flags,
            ..Default::default()
        };
        if unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() {
            chosen_paths(&buffer)
        } else {
            Vec::new()
        }
    }

    pub(super) fn save_as_dialog(&mut self) -> bool {
        if self.pdf.is_some() {
            return self.pdf_save_as();
        }
        if self.document.is_none() || self.file_busy {
            return false;
        }
        if !self.ensure_export_formats() {
            self.show_error(if self.lang() == Language::Spanish {
                "Windows no ofrece ningún codificador de imágenes en este equipo."
            } else {
                "Windows does not provide any image encoders on this computer."
            });
            return false;
        }
        let document = self.document.as_ref().unwrap();
        let export_formats: Vec<_> = self
            .export_formats
            .iter()
            .flatten()
            .filter(|f| f.supports_dimensions(document.view_dimensions()))
            .cloned()
            .collect();
        if export_formats.is_empty() {
            return false;
        }
        let mut buffer = vec![0u16; 32768];
        let extension = document
            .path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let default_format = export_formats
            .iter()
            .position(|format| format.accepts_extension(&extension))
            .unwrap_or(self.selected_export_format.min(export_formats.len() - 1));
        let format = export_formats[default_format].clone();
        let source_name = self
            .active_archive_member(&document.path)
            .map(|(_, member)| member.rsplit('/').next().unwrap_or(member).to_owned())
            .unwrap_or_else(|| {
                document
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let suggested = if format.accepts_extension(&extension) {
            source_name.clone()
        } else {
            format!(
                "{}.{}",
                Path::new(&source_name)
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy(),
                format.extension()
            )
        };
        let suggested_w = wide(&suggested);
        let count = suggested_w.len().min(buffer.len());
        buffer[..count].copy_from_slice(&suggested_w[..count]);
        let mut filter_parts = Vec::with_capacity(export_formats.len() * 2 + 2);
        for format in &export_formats {
            filter_parts.push(format.filter_label());
            filter_parts.push(format.filter_pattern());
        }
        filter_parts.push(if self.lang() == Language::Spanish {
            "Todos los archivos".into()
        } else {
            "All files".into()
        });
        filter_parts.push("*.*".into());
        let filter = wide_with_nuls(&filter_parts.join("\0"));
        let default_extension = wide(format.extension());
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(buffer.as_mut_ptr()),
            nMaxFile: buffer.len() as u32,
            Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR,
            nFilterIndex: default_format as u32 + 1,
            lpstrDefExt: PCWSTR(default_extension.as_ptr()),
            ..Default::default()
        };
        if !unsafe { GetSaveFileNameW(&mut dialog) }.as_bool() {
            return false;
        }
        let mut path = PathBuf::from(OsString::from_wide(&buffer[..nul_pos(&buffer)]));
        let filter_index = dialog.nFilterIndex.saturating_sub(1) as usize;
        let path_extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        let chosen_index = if dialog.nFilterIndex == 0 || filter_index >= export_formats.len() {
            export_formats
                .iter()
                .position(|format| format.accepts_extension(path_extension))
                .unwrap_or(default_format)
        } else {
            filter_index
        };
        let format = export_formats[chosen_index].clone();
        let path_extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if !format.accepts_extension(path_extension) {
            let Some(complete) = crate::platform::save_path::complete(
                self.hwnd,
                path,
                format.extension(),
                self.lang(),
            ) else {
                return false;
            };
            path = complete;
        }
        let Some(mut document) = self.document.as_ref().map(ImageDocument::export_snapshot) else {
            return false;
        };
        document.keep_exif = !Settings::strip_metadata();
        self.file_busy = self.file_service.submit(FileTask::Save {
            document,
            path,
            format,
        });
        if self.file_busy {
            self.update_status(Some(if self.lang() == Language::Spanish {
                "Guardando…"
            } else {
                "Saving…"
            }));
        }
        self.file_busy
    }

    pub(super) fn convert_dialog(&mut self) {
        if unsafe { IsWindow(Some(self.conversion_window)) }.as_bool() {
            unsafe {
                let _ = ShowWindow(self.conversion_window, SW_RESTORE);
                let _ = SetForegroundWindow(self.conversion_window);
            }
            return;
        }
        if self.document.is_none() {
            return;
        }
        if !self.ensure_export_formats() {
            self.show_error(if self.lang() == Language::Spanish {
                "No se encontró ningún formato de salida compatible en este equipo."
            } else {
                "No compatible output formats were found on this computer."
            });
            return;
        }
        let document = self.document.as_ref().unwrap();
        let export_formats = self.export_formats.as_ref().unwrap();
        let source = document
            .path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default();
        // The size can change in the dialog, so every format is available.
        // Suggest one that changes the image as it is.
        let suits = |format: &crate::imaging::ExportFormat| {
            format.supports_dimensions(document.view_dimensions())
                && !format.accepts_extension(source)
        };
        let formats = export_formats.clone();
        let selected = formats
            .get(self.selected_export_format)
            .filter(|chosen| suits(chosen))
            .map(|_| self.selected_export_format)
            .or_else(|| formats.iter().position(suits))
            .unwrap_or(0);
        let window = crate::platform::conversion_dialog::show(
            self.hwnd,
            self.settings.is_dark(),
            self.lang(),
            document,
            formats,
            selected,
        );
        if let Some(window) = window {
            self.conversion_window = window;
        } else {
            self.show_error(if self.lang() == Language::Spanish {
                "No se pudo abrir la ventana de conversión."
            } else {
                "Could not open the conversion window."
            });
        }
    }

    pub(super) fn show_error(&self, text: &str) {
        if self.assistant.is_some() && crate::mcp::viewer::take_error(text) {
            return;
        }
        let text = wide(text);
        let caption = wide(tr(self.lang(), Text::Error));
        unsafe {
            MessageBoxW(
                Some(self.hwnd),
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    pub(super) fn info(&mut self) {
        if unsafe { IsWindow(Some(self.properties_window)) }.as_bool() {
            let _ = unsafe { SetForegroundWindow(self.properties_window) };
            return;
        }
        if self.file_busy {
            return;
        }
        let Some(doc) = &self.document else {
            let data = PropertiesData {
                image_api_url: self.settings.image_api_url.clone(),
                image_api_key: self.settings.image_api_key.clone(),
                ..PropertiesData::default()
            };
            self.open_properties(data);
            return;
        };
        let spanish = self.lang() == Language::Spanish;
        let frame = doc.current_frame();
        let (width, height) = doc.view_dimensions();
        let pixels = u64::from(width) * u64::from(height);
        let unique_colors = if !doc.is_preview && pixels <= 500_000 {
            let count = frame
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| u32::from_le_bytes(*pixel))
                .collect::<HashSet<_>>()
                .len();
            count.to_string()
        } else if spanish {
            "No calculado (imagen grande)".into()
        } else {
            "Not calculated (large image)".into()
        };
        let author = metadata_value(doc, "Autor");
        let description = metadata_value(doc, "Descripción");
        let archive_source = self
            .active_archive_member(&doc.path)
            .map(|(archive, _)| archive.source_path().to_path_buf());
        let archive_member = self
            .active_archive_member(&doc.path)
            .map(|(_, member)| member.to_owned());
        let folder = archive_source
            .as_deref()
            .and_then(Path::parent)
            .or_else(|| doc.path.parent())
            .map(display_path)
            .unwrap_or_default();
        let file_name = archive_member
            .as_deref()
            .map(|member| member.rsplit('/').next().unwrap_or(member).to_owned())
            .unwrap_or_else(|| {
                doc.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let position = self
            .image_position()
            .map(|(index, count)| format!("{index} / {count}"))
            .unwrap_or_else(|| "—".into());
        let ratio = width as f64 / height.max(1) as f64;
        let (dpi_x, dpi_y) = doc.view_resolution();
        let dpi_x = if dpi_x.is_finite() && dpi_x > 0.0 {
            dpi_x
        } else {
            96.0
        };
        let dpi_y = if dpi_y.is_finite() && dpi_y > 0.0 {
            dpi_y
        } else {
            96.0
        };
        let (original_width, original_height) = doc.original_size;
        let memory_bytes = doc.frames.iter().fold(0u64, |total, frame| {
            total.saturating_add(frame.pixels.len() as u64)
        });
        let data = PropertiesData {
            file_name,
            folder,
            full_path: self.display_file_location(&doc.path),
            format: doc.format_name.clone(),
            resolution: format!("{dpi_x:.2} × {dpi_y:.2} DPI"),
            original_size: if spanish {
                format!("{original_width} × {original_height} píxeles")
            } else {
                format!("{original_width} × {original_height} pixels")
            },
            current_size: if spanish {
                format!("{} × {} píxeles ({ratio:.2})", width, height)
            } else {
                format!("{} × {} pixels ({ratio:.2})", width, height)
            },
            print_size: if spanish {
                format!(
                    "{:.2} × {:.2} cm · {:.2} × {:.2} pulgadas",
                    width as f64 / dpi_x * 2.54,
                    height as f64 / dpi_y * 2.54,
                    width as f64 / dpi_x,
                    height as f64 / dpi_y,
                )
            } else {
                format!(
                    "{:.2} × {:.2} cm · {:.2} × {:.2} inches",
                    width as f64 / dpi_x * 2.54,
                    height as f64 / dpi_y * 2.54,
                    width as f64 / dpi_x,
                    height as f64 / dpi_y,
                )
            },
            current_colors: "32 bits BGRA".into(),
            unique_colors,
            disk_size: format!("{} ({} bytes)", format_bytes(doc.file_size), doc.file_size),
            memory_size: format_bytes(memory_bytes),
            folder_index: position,
            file_time: file_timestamp(archive_source.as_deref().unwrap_or(&doc.path)),
            load_time: if spanish {
                format!("{} milisegundos", self.load_time_ms)
            } else {
                format!("{} milliseconds", self.load_time_ms)
            },
            author,
            description,
            image_api_url: self.settings.image_api_url.clone(),
            image_api_key: self.settings.image_api_key.clone(),
            exif: ExifBlock::read(&doc.path)
                .map(|block| block.summary())
                .unwrap_or_default(),
        };
        self.open_properties(data);
    }

    fn open_properties(&mut self, data: PropertiesData) {
        self.properties_document = self.document.as_ref().map(|document| document.id);
        self.properties_window = crate::platform::image_tools::show_properties(
            self.hwnd,
            self.settings.is_dark(),
            self.lang(),
            data,
        );
    }

    pub(super) fn properties_message(&mut self, window: HWND, action: isize) {
        use crate::platform::image_tools;
        if action == image_tools::TOOL_CLOSED {
            self.properties_window = HWND::default();
            self.properties_document = None;
        } else if action == image_tools::APPLY_PROPERTIES
            && let Some(edit) = image_tools::take_properties(window)
        {
            self.properties_window = HWND::default();
            if self.properties_document.take() == self.document.as_ref().map(|doc| doc.id)
                && !self.file_busy
            {
                self.apply_properties(edit);
            } else {
                let message = if self.lang() == Language::Spanish {
                    "La imagen cambió. Vuelve a abrir sus propiedades para editarla."
                } else {
                    "The image changed. Reopen its properties to edit it."
                };
                self.show_error(message);
            }
        }
    }

    pub(super) fn apply_properties(&mut self, edit: PropertiesEdit) {
        let Some(old_path) = self.document.as_ref().map(|document| document.path.clone()) else {
            self.finish_properties(edit);
            return;
        };
        let old_name = self
            .active_archive_member(&old_path)
            .map(|(_, member)| member.rsplit('/').next().unwrap_or(member).to_owned())
            .unwrap_or_else(|| {
                old_path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let new_name = edit.file_name.trim();
        if !new_name.is_empty() && new_name != old_name.as_str() {
            if self.submit_rename(new_name) {
                self.pending_properties = Some(edit);
            }
            return;
        }
        self.finish_properties(edit);
    }

    /// Asks for the name without its extension, which stays the same.
    pub(super) fn rename_dialog(&mut self) {
        if self.file_busy || self.load_started.is_some() || !self.shows_images() {
            return;
        }
        let Some(path) = self.document.as_ref().map(|document| document.path.clone()) else {
            return;
        };
        if self.remote_catalog.is_some() {
            return;
        }
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let title = self.lang().pick("Cambiar nombre", "Rename");
        let Some(name) = crate::platform::text_prompt::prompt(self.hwnd, title, &stem) else {
            return;
        };
        let name = with_extension(name.trim(), path.extension().and_then(|v| v.to_str()));
        let current = path.file_name().unwrap_or_default();
        // The prompt runs a message loop: the image may be another one now.
        if name.is_empty() || current == name.as_str() || self.current_path() != Some(&path) {
            return;
        }
        self.submit_rename(&name);
    }

    /// Shows why a name is not possible. Returns true when the change started.
    pub(super) fn submit_rename(&mut self, new_name: &str) -> bool {
        let spanish = self.lang() == Language::Spanish;
        let Some((id, old_path)) = self
            .document
            .as_ref()
            .map(|document| (document.id, document.path.clone()))
        else {
            return false;
        };
        if self.active_archive_member(&old_path).is_some() {
            self.show_error(if spanish {
                    "No se puede renombrar una imagen dentro de un ZIP. Usa Guardar como para crear una copia."
                } else {
                    "An image inside a ZIP archive cannot be renamed. Use Save As to create a copy."
                });
            return false;
        }
        if new_name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            || new_name.chars().any(char::is_control)
            || new_name.ends_with(['.', ' '])
        {
            self.show_error(if spanish {
                "El nombre contiene caracteres no válidos."
            } else {
                "The file name contains invalid characters."
            });
            return false;
        }
        let old_extension = old_path.extension().map(|value| value.to_string_lossy());
        let new_extension = Path::new(new_name)
            .extension()
            .map(|value| value.to_string_lossy());
        let same_extension = match (old_extension, new_extension) {
            (Some(old), Some(new)) => old.eq_ignore_ascii_case(&new),
            (None, None) => true,
            _ => false,
        };
        if !same_extension {
            self.show_error(if spanish {
                "El renombrado no cambia el formato. Usa Guardar como para convertir la imagen."
            } else {
                "Renaming does not convert the image. Use Save As to change its format."
            });
            return false;
        }
        let target = old_path.with_file_name(new_name);
        self.file_busy = self.file_service.submit(FileTask::Rename {
            id,
            from: old_path,
            to: target,
        });
        if self.file_busy {
            self.update_status(Some(if spanish {
                "Renombrando…"
            } else {
                "Renaming…"
            }));
        }
        self.file_busy
    }

    pub(super) fn finish_properties(&mut self, edit: PropertiesEdit) {
        let image_api_url = edit.image_api_url.trim().to_owned();
        let image_api_key = edit.image_api_key.trim().to_owned();
        if !image_api_url.is_empty()
            && let Err(error) = crate::platform::remote::validate_https_url(&image_api_url)
        {
            self.show_error(&error);
            return;
        }
        if image_api_key.len() > 256
            || image_api_key
                .bytes()
                .any(|byte| !(0x21..=0x7e).contains(&byte))
        {
            self.show_error("La clave de lectura no es válida.");
            return;
        }
        if self.settings.image_api_url != image_api_url
            || self.settings.image_api_key != image_api_key
        {
            self.settings.image_api_url = image_api_url;
            self.settings.image_api_key = image_api_key;
            self.settings.save();
        }
        let Some(document) = &mut self.document else {
            self.update_status(None);
            return;
        };
        let changed = set_metadata_value(document, "Autor", edit.author.trim())
            | set_metadata_value(document, "Descripción", edit.description.trim());
        if changed {
            document.dirty = true;
            document.metadata_dirty = true;
            document.revision = document.revision.wrapping_add(1);
        }
        self.update_title();
        self.update_status(None);
    }
}

/// One full path, or a folder followed by the names of its files.
fn chosen_paths(buffer: &[u16]) -> Vec<PathBuf> {
    let mut parts = buffer
        .split(|unit| *unit == 0)
        .take_while(|part| !part.is_empty())
        .map(|part| PathBuf::from(OsString::from_wide(part)));
    let Some(first) = parts.next() else {
        return Vec::new();
    };
    let names: Vec<_> = parts.map(|name| first.join(name)).collect();
    if names.is_empty() { vec![first] } else { names }
}

#[test]
fn a_dialog_returns_one_path_or_a_folder_with_names() {
    let paths = |text: &str| chosen_paths(&text.encode_utf16().collect::<Vec<_>>());
    assert_eq!(paths("C:\\a.mp4\0\0"), [PathBuf::from("C:\\a.mp4")]);
    assert_eq!(
        paths("C:\\v\0a.mp4\0b.mp4\0\0x"),
        [PathBuf::from("C:\\v\\a.mp4"), PathBuf::from("C:\\v\\b.mp4")]
    );
    assert!(paths("\0").is_empty());
}

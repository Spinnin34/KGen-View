use super::*;
use crate::platform::playback::{Aspect, Framing, SubtitleStyle};
use extras::{SUBTITLE_DELAY_STEP_MS, aspect_label, delay_label, neighbour, video_name};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_BACK, VK_DELETE, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
};

impl AppState {
    fn video_menu_ref(&self) -> Option<&VideoMenu> {
        self.video()?
            .panel
            .as_ref()?
            .menu
            .as_ref()
            .filter(|menu| menu.opened())
    }

    fn video_menu_mut(&mut self) -> Option<&mut VideoMenu> {
        self.video
            .as_deref_mut()
            .filter(|view| view.active)?
            .panel
            .as_mut()?
            .menu
            .as_mut()
    }

    pub(super) fn video_menu_opened(&self) -> bool {
        self.video_menu_ref().is_some()
    }

    pub(super) fn close_video_menu(&mut self) {
        if let Some(menu) = self.video_menu_mut() {
            menu.close();
        }
    }

    pub(super) fn video_menu(&mut self) {
        if self.video_menu_opened() {
            self.close_video_menu();
            self.render_video_panel();
        } else {
            self.show_video_menu(None);
        }
    }

    /// Opens a page. Its back button returns to the first one.
    pub(super) fn open_video_menu_page(&mut self, page: MenuPage) {
        self.show_video_menu(Some(page));
    }

    fn show_video_menu(&mut self, page: Option<MenuPage>) {
        let Some(panel) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active)
            .and_then(|view| view.panel.as_mut())
            .filter(|panel| panel.layout.is_some())
        else {
            return;
        };
        if panel.menu.is_none() {
            panel.menu = VideoMenu::new(self.hwnd, &self.d2d_factory).ok();
        }
        let Some(menu) = &mut panel.menu else { return };
        menu.open();
        if let Some(page) = page {
            menu.enter(page);
        }
        panel.focus = None;
        if let Some(volume) = &mut panel.volume {
            volume.clear_input();
        }
        self.refresh_video_menu();
        self.reveal_video_panel();
    }

    pub(super) fn refresh_video_menu(&mut self) {
        let Some(page) = self.video_menu_ref().and_then(VideoMenu::page) else {
            return;
        };
        let Some(view) = self.video() else { return };
        let status = view.display_status(Instant::now());
        let lang = self.lang();
        let tr = |es, en| lang.pick(es, en);
        let prefs = view.preferences;
        let media = view.media.as_deref();
        let tracks = media.map_or(&[][..], |media| media.audio.as_slice());
        let subtitles = media.map_or(&[][..], |media| media.subtitles.as_slice());
        let chapters = media.map_or(&[][..], |media| media.chapters.as_slice());
        let track_name = |name: &str, index: usize| {
            if name.is_empty() {
                format!("{} {}", tr("Pista", "Track"), index + 1)
            } else {
                name.to_owned()
            }
        };
        let in_link = self
            .active_path
            .as_deref()
            .is_some_and(|path| link(path).is_some());
        let (title, rows) = match page {
            MenuPage::Root => {
                let picture = if !view.look.is_upright() {
                    tr("Girada", "Turned").to_owned()
                } else if view.framing.zoom_percent != 100 {
                    format!("{} %", view.framing.zoom_percent)
                } else {
                    aspect_label(view.framing.aspect, lang).to_owned()
                };
                let mut rows = vec![
                    MenuRow::page(
                        tr("Reproducción", "Playback"),
                        rate_label(prefs.rate, lang),
                        MenuPage::Playback,
                    )
                    .icon(Icon::Play),
                    MenuRow::page(
                        tr("Subtítulos", "Subtitles"),
                        if status.subtitle_track >= 0 {
                            tr("Activos", "On")
                        } else {
                            tr("No", "Off")
                        },
                        MenuPage::Subtitles,
                    )
                    .icon(Icon::Subtitles),
                    MenuRow::page(tr("Imagen", "Picture"), picture, MenuPage::Picture)
                        .icon(Icon::Picture),
                    MenuRow::page(
                        "Audio",
                        if prefs.muted {
                            tr("Silenciado", "Muted").to_owned()
                        } else {
                            format!("{} %", prefs.volume)
                        },
                        MenuPage::Audio,
                    )
                    .icon(Icon::Speaker),
                ];
                if status.seekable && !chapters.is_empty() {
                    rows.push(
                        MenuRow::page(
                            tr("Capítulos", "Chapters"),
                            chapters.len().to_string(),
                            MenuPage::Chapters,
                        )
                        .icon(Icon::Chapters),
                    );
                }
                let count = self.playlist.items().len();
                rows.push(
                    MenuRow::page(
                        tr("Lista", "Playlist"),
                        if count > 0 {
                            count.to_string()
                        } else {
                            String::new()
                        },
                        MenuPage::List,
                    )
                    .icon(Icon::List),
                );
                rows.push(
                    MenuRow::switch(
                        tr("Minirreproductor", "Mini player"),
                        view.mini.is_some(),
                        MenuCommand::Mini,
                    )
                    .icon(Icon::Mini)
                    .divided(),
                );
                rows.push(
                    MenuRow::page(tr("Abrir y archivo", "Open and file"), "", MenuPage::File)
                        .icon(Icon::Folder),
                );
                rows.push(
                    MenuRow::page(tr("Opciones", "Options"), "", MenuPage::Options)
                        .icon(Icon::Settings),
                );
                if self.update_available.is_some() && !self.update_download_busy {
                    rows.push(
                        MenuRow::action(
                            tr("Descargar actualización", "Download update"),
                            "",
                            MenuCommand::Update,
                        )
                        .icon(Icon::Down)
                        .divided(),
                    );
                }
                (tr("Configuración", "Settings"), rows)
            }
            MenuPage::Playback => {
                let rate = |step| neighbour(&RATES, prefs.rate, step).map(MenuCommand::Rate);
                let mut rows = vec![
                    MenuRow::stepper(
                        tr("Velocidad", "Speed"),
                        rate_label(prefs.rate, lang),
                        rate(-1),
                        rate(1),
                    ),
                    MenuRow::switch(
                        tr("Repetir vídeo", "Loop video"),
                        prefs.looping,
                        MenuCommand::Loop,
                    ),
                ];
                if status.seekable {
                    rows.push(match view.section {
                        (Some(start), Some(end)) => MenuRow::action(
                            tr("Dejar de repetir el tramo", "Stop repeating the part"),
                            format!("{}–{}", time_label(start), time_label(end)),
                            MenuCommand::Section,
                        ),
                        (Some(start), None) => MenuRow::action(
                            tr("Marcar el final del tramo", "Mark the end of the part"),
                            format!("{} – …", time_label(start)),
                            MenuCommand::Section,
                        ),
                        _ => MenuRow::action(
                            tr("Repetir un tramo desde aquí", "Repeat a part from here"),
                            "R",
                            MenuCommand::Section,
                        ),
                    });
                    rows.push(
                        MenuRow::action(
                            tr("Ir a un momento…", "Go to a moment…"),
                            "G",
                            MenuCommand::GoTo,
                        )
                        .divided(),
                    );
                    if let Some(position) = view.previous_position {
                        rows.push(MenuRow::action(
                            tr("Volver al punto anterior", "Return to previous position"),
                            time_label(position),
                            MenuCommand::PreviousPosition,
                        ));
                    }
                }
                let frames = view.can_step_frame();
                rows.push(MenuRow::stepper(
                    tr("Fotograma a fotograma", "Frame by frame"),
                    "",
                    (frames && status.seekable).then_some(MenuCommand::PreviousFrame),
                    frames.then_some(MenuCommand::NextFrame),
                ));
                (tr("Reproducción", "Playback"), rows)
            }
            MenuPage::Subtitles => {
                let automatic = prefs.subtitle_track == -2
                    || (prefs.subtitle_track != -1
                        && !subtitles
                            .iter()
                            .any(|track| track.id == prefs.subtitle_track));
                let available = subtitles.iter().any(|track| track.id >= 0);
                let mut rows = vec![MenuRow::choice(
                    tr("Desactivados", "Off"),
                    "",
                    prefs.subtitle_track == -1 || !available,
                    MenuCommand::Subtitle(-1),
                )];
                if available {
                    rows.push(MenuRow::choice(
                        tr("Automático", "Automatic"),
                        "",
                        automatic,
                        MenuCommand::Subtitle(-2),
                    ));
                }
                rows.extend(
                    subtitles
                        .iter()
                        .enumerate()
                        .filter(|(_, track)| track.id >= 0)
                        .map(|(index, track)| {
                            MenuRow::choice(
                                track_name(&track.name, index),
                                "",
                                prefs.subtitle_track == track.id,
                                MenuCommand::Subtitle(track.id),
                            )
                        }),
                );
                rows.push(
                    MenuRow::action(
                        tr("Cargar un archivo…", "Load a file…"),
                        "",
                        MenuCommand::LoadSubtitles,
                    )
                    .divided(),
                );
                if available {
                    rows.push(MenuRow::stepper(
                        tr("Sincronizar", "Synchronize"),
                        delay_label(view.subtitle_delay_ms, lang),
                        Some(MenuCommand::SubtitleDelay(-SUBTITLE_DELAY_STEP_MS)),
                        Some(MenuCommand::SubtitleDelay(SUBTITLE_DELAY_STEP_MS)),
                    ));
                    if view.subtitle_delay_ms != 0 {
                        rows.push(MenuRow::action(
                            tr("Quitar el ajuste de tiempo", "Remove the time change"),
                            "",
                            MenuCommand::SubtitleDelay(0),
                        ));
                    }
                }
                rows.push(MenuRow::page(
                    tr("Tamaño y aspecto", "Size and look"),
                    format!("{} %", view.look.subtitles.size_percent),
                    MenuPage::SubtitleStyle,
                ));
                (tr("Subtítulos", "Subtitles"), rows)
            }
            MenuPage::SubtitleStyle => {
                let style = view.look.subtitles;
                let change = |style| Some(MenuCommand::SubtitleStyle(style));
                let size = |step| {
                    change(SubtitleStyle {
                        size_percent: neighbour(&SubtitleStyle::SIZES, style.size_percent, step)?,
                        ..style
                    })
                };
                // The colors and the backgrounds go around.
                let turn = |value: u32, count: usize, step: u32| {
                    (value + count as u32 + step - 1) % count as u32
                };
                let color = |step| {
                    change(SubtitleStyle {
                        color: turn(style.color, SubtitleStyle::COLORS.len(), step),
                        ..style
                    })
                };
                let background = |step| {
                    change(SubtitleStyle {
                        background: turn(style.background, SubtitleStyle::BACKGROUNDS.len(), step),
                        ..style
                    })
                };
                let raise = |value: Option<u32>| {
                    change(SubtitleStyle {
                        raise: value.filter(|value| *value <= SubtitleStyle::MAX_RAISE)?,
                        ..style
                    })
                };
                let mut rows = vec![
                    MenuRow::stepper(
                        tr("Tamaño", "Size"),
                        format!("{} %", style.size_percent),
                        size(-1),
                        size(1),
                    ),
                    MenuRow::stepper(
                        "Color",
                        match style.color {
                            1 => tr("Amarillo", "Yellow"),
                            2 => tr("Verde", "Green"),
                            3 => tr("Celeste", "Cyan"),
                            _ => tr("Blanco", "White"),
                        },
                        color(0),
                        color(2),
                    ),
                    MenuRow::stepper(
                        tr("Fondo", "Background"),
                        match style.background {
                            1 => tr("Suave", "Soft"),
                            2 => tr("Negro", "Black"),
                            _ => tr("Ninguno", "None"),
                        },
                        background(0),
                        background(2),
                    ),
                    MenuRow::stepper(
                        tr("Altura", "Height"),
                        if style.raise == 0 {
                            tr("Abajo", "Bottom").to_owned()
                        } else {
                            format!("+{}", style.raise)
                        },
                        raise(style.raise.checked_sub(1)),
                        raise(Some(style.raise + 1)),
                    ),
                ];
                if style != SubtitleStyle::default() {
                    rows.push(
                        MenuRow::action(
                            tr("Restablecer", "Reset"),
                            "",
                            MenuCommand::SubtitleStyle(SubtitleStyle::default()),
                        )
                        .divided(),
                    );
                }
                (tr("Tamaño y aspecto", "Size and look"), rows)
            }
            MenuPage::Picture => {
                let framing = view.framing;
                let zoom = |step| {
                    neighbour(&Framing::ZOOMS, framing.zoom_percent, step)
                        .map(|zoom| MenuCommand::Framing(framing.aspect, zoom))
                };
                let mut rows: Vec<_> = Aspect::ALL
                    .into_iter()
                    .map(|aspect| {
                        let detail = match aspect {
                            Aspect::Fill => tr("Sin bandas negras", "No black bars"),
                            _ => "",
                        };
                        MenuRow::choice(
                            aspect_label(aspect, lang),
                            detail,
                            framing.aspect == aspect,
                            MenuCommand::Framing(aspect, framing.zoom_percent),
                        )
                    })
                    .collect();
                rows.push(
                    MenuRow::stepper(
                        "Zoom",
                        format!("{} %", framing.zoom_percent),
                        zoom(-1),
                        zoom(1),
                    )
                    .divided(),
                );
                rows.push(MenuRow::action(
                    tr("Girar 90°", "Rotate 90°"),
                    "",
                    MenuCommand::Rotate,
                ));
                rows.push(MenuRow::action(
                    tr("Voltear en horizontal", "Flip horizontally"),
                    "",
                    MenuCommand::FlipHorizontal,
                ));
                rows.push(MenuRow::action(
                    tr("Voltear en vertical", "Flip vertically"),
                    "",
                    MenuCommand::FlipVertical,
                ));
                if !framing.is_default() || !view.look.is_upright() {
                    rows.push(
                        MenuRow::action(
                            tr("Restablecer la imagen", "Reset the picture"),
                            "",
                            MenuCommand::ResetPicture,
                        )
                        .divided(),
                    );
                }
                (tr("Imagen", "Picture"), rows)
            }
            MenuPage::Audio => {
                let volume = |step: i32| {
                    let wanted = (prefs.volume + step).clamp(0, MAX_VOLUME);
                    (wanted != prefs.volume).then_some(MenuCommand::Volume(step))
                };
                let mut rows = vec![
                    MenuRow::stepper(
                        tr("Volumen", "Volume"),
                        format!("{} %", prefs.volume),
                        volume(-5),
                        volume(5),
                    ),
                    MenuRow::switch(tr("Silenciar", "Mute"), prefs.muted, MenuCommand::Mute),
                ];
                rows.extend(tracks.iter().enumerate().map(|(index, track)| {
                    let label = if track.id < 0 {
                        tr("Sin audio", "Disable audio").to_owned()
                    } else {
                        track_name(&track.name, index)
                    };
                    let row = MenuRow::choice(
                        label,
                        "",
                        status.audio_track == track.id,
                        MenuCommand::Audio(track.id),
                    );
                    if index == 0 { row.divided() } else { row }
                }));
                ("Audio", rows)
            }
            MenuPage::Chapters => {
                let active = chapters
                    .partition_point(|chapter| chapter.start_ms <= status.elapsed_ms)
                    .checked_sub(1);
                let rows = chapters
                    .iter()
                    .enumerate()
                    .map(|(index, chapter)| {
                        let label = if chapter.name.is_empty() {
                            format!("{} {}", tr("Capítulo", "Chapter"), index + 1)
                        } else {
                            chapter.name.clone()
                        };
                        MenuRow::choice(
                            label,
                            time_label(chapter.start_ms),
                            active == Some(index),
                            MenuCommand::Chapter(chapter.start_ms),
                        )
                    })
                    .collect();
                (tr("Capítulos", "Chapters"), rows)
            }
            MenuPage::List => {
                let items = self.playlist.items();
                let mut rows = vec![MenuRow::action(
                    tr("Añadir vídeos…", "Add videos…"),
                    "",
                    MenuCommand::AddVideos,
                )];
                if self.catalog.files.len() > 1 || items.len() > 1 {
                    rows.push(MenuRow::action(
                        tr("Vídeo anterior", "Previous video"),
                        "Alt+←",
                        MenuCommand::Navigate(-1),
                    ));
                    rows.push(MenuRow::action(
                        tr("Vídeo siguiente", "Next video"),
                        "Alt+→",
                        MenuCommand::Navigate(1),
                    ));
                }
                if items.is_empty() {
                    rows.push(
                        MenuRow::text(
                            tr("Sin lista: sigue la carpeta", "No list: follows folder"),
                            "",
                        )
                        .divided(),
                    );
                } else {
                    if items.len() > 2 {
                        rows.push(MenuRow::action(
                            tr("Mezclar al azar", "Shuffle"),
                            "",
                            MenuCommand::Shuffle,
                        ));
                    }
                    rows.push(MenuRow::action(
                        tr("Vaciar la lista", "Clear the list"),
                        "",
                        MenuCommand::ClearList,
                    ));
                    let current = self
                        .active_path
                        .as_deref()
                        .and_then(|path| self.playlist.position(path));
                    rows.extend(items.iter().enumerate().map(|(index, path)| {
                        let label = format!("{}. {}", index + 1, video_name(path));
                        let row = MenuRow::item(label, current == Some(index), index, items.len());
                        if index == 0 { row.divided() } else { row }
                    }));
                }
                (tr("Lista de reproducción", "Playlist"), rows)
            }
            MenuPage::File => {
                let mut rows = vec![
                    MenuRow::action(
                        tr("Abrir archivo…", "Open file…"),
                        "Ctrl+O",
                        MenuCommand::File(cmd::OPEN),
                    ),
                    MenuRow::action(
                        tr("Abrir enlace…", "Open link…"),
                        "Ctrl+U",
                        MenuCommand::OpenLink,
                    ),
                    MenuRow::page(
                        tr("Información técnica", "Technical information"),
                        "",
                        MenuPage::Information,
                    )
                    .divided(),
                ];
                if !in_link {
                    rows.push(MenuRow::action(
                        tr("Mostrar en el Explorador", "Show in Explorer"),
                        "",
                        MenuCommand::File(cmd::OPEN_FOLDER),
                    ));
                }
                rows.push(MenuRow::action(
                    if in_link {
                        tr("Copiar enlace", "Copy link")
                    } else {
                        tr("Copiar ruta", "Copy path")
                    },
                    "",
                    MenuCommand::File(cmd::COPY_PATH),
                ));
                rows.push(
                    MenuRow::action(
                        tr("Menú de KGen View", "KGen View menu"),
                        "F10",
                        MenuCommand::ApplicationMenu,
                    )
                    .divided(),
                );
                (tr("Abrir y archivo", "Open and file"), rows)
            }
            MenuPage::Information => {
                let mut rows: Vec<_> = self
                    .video_information()
                    .into_iter()
                    .map(|(name, value)| MenuRow::text(name, value))
                    .collect();
                rows.push(
                    MenuRow::action(
                        tr("Copiar todo", "Copy all"),
                        "",
                        MenuCommand::CopyInformation,
                    )
                    .divided(),
                );
                (tr("Información técnica", "Technical information"), rows)
            }
            MenuPage::Options => (
                tr("Opciones", "Options"),
                vec![
                    MenuRow::switch(
                        tr("Continuar donde lo dejé", "Continue where I left off"),
                        self.settings.video_resume,
                        MenuCommand::Resume,
                    ),
                    MenuRow::switch(
                        tr(
                            "Pasar al siguiente de la carpeta",
                            "Play the next one in the folder",
                        ),
                        self.settings.video_auto_next,
                        MenuCommand::AutoNext,
                    ),
                    MenuRow::switch(
                        tr("Sonidos de interfaz", "Interface sounds"),
                        self.settings.video_sounds,
                        MenuCommand::Sounds,
                    ),
                ],
            ),
        };
        if let Some(menu) = self.video_menu_mut() {
            menu.set_rows(title, rows);
        }
    }

    pub(in crate::app::controller::implementation) fn video_menu_input(
        &mut self,
        message: u32,
        point: POINT,
    ) {
        let Some(menu) = self.video_menu_mut().filter(|menu| menu.opened()) else {
            return;
        };
        let hit = match message {
            WM_LBUTTONDOWN => {
                menu.press(point);
                None
            }
            WM_LBUTTONUP => menu.release(point),
            WM_CAPTURECHANGED => {
                menu.cancel_press();
                None
            }
            _ => None,
        };
        if let Some(hit) = hit {
            self.activate_menu_hit(hit);
        }
    }

    pub(super) fn video_menu_wheel_at(&mut self, mut screen: POINT, delta: i16) -> bool {
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut screen);
        }
        let Some(menu) = self
            .video_menu_mut()
            .filter(|menu| menu.local(screen).is_some())
        else {
            return false;
        };
        menu.scroll(if delta > 0 { -2 } else { 2 });
        self.render_video_panel();
        true
    }

    pub(in crate::app::controller::implementation) fn video_menu_key(
        &mut self,
        key: u32,
        shift: bool,
    ) -> bool {
        let Some(menu) = self.video_menu_mut().filter(|menu| menu.opened()) else {
            return false;
        };
        if key == VK_ESCAPE.0 as u32 {
            menu.close();
        } else if key == VK_BACK.0 as u32 {
            menu.back();
            self.refresh_video_menu();
        } else if key == VK_TAB.0 as u32 || key == VK_UP.0 as u32 || key == VK_DOWN.0 as u32 {
            menu.move_focus(
                if key == VK_UP.0 as u32 || (key == VK_TAB.0 as u32 && shift) {
                    -1
                } else {
                    1
                },
            );
        } else if let Some(control) = match key {
            _ if key == u32::from(VK_LEFT.0) => menu.focused_control(0),
            _ if key == u32::from(VK_RIGHT.0) => menu.focused_control(1),
            _ if key == u32::from(VK_DELETE.0) => menu.focused_control(2),
            _ => None,
        } {
            self.activate_menu_hit(control);
        } else if key == VK_RETURN.0 as u32 {
            if let Some(hit) = menu.focused() {
                self.activate_menu_hit(hit);
            }
        } else if key == VK_DELETE.0 as u32 {
            // In the menu this key never touches the file.
        } else {
            return false;
        }
        self.render_video_panel();
        true
    }

    fn activate_menu_hit(&mut self, hit: MenuHit) {
        let command = match hit {
            MenuHit::Close => {
                self.close_video_menu();
                self.render_video_panel();
                return;
            }
            MenuHit::Back => {
                if let Some(menu) = self.video_menu_mut() {
                    menu.back();
                }
                self.refresh_video_menu();
                self.render_video_panel();
                return;
            }
            MenuHit::Row(_) | MenuHit::Control(..) => self
                .video_menu_mut()
                .and_then(|menu| menu.take_command_at(hit)),
        };
        if let Some(command) = command {
            self.activate_video_command(command);
        }
    }

    pub(super) fn activate_video_command(&mut self, command: MenuCommand) {
        if self.settings.video_sounds
            && !matches!(
                command,
                MenuCommand::Sounds | MenuCommand::Mute | MenuCommand::Volume(_)
            )
        {
            sounds::play(Sound::Click);
        }
        match command {
            MenuCommand::Sounds => {
                self.settings.video_sounds = !self.settings.video_sounds;
                self.settings.save_video_preferences();
                sounds::play(if self.settings.video_sounds {
                    Sound::Enable
                } else {
                    Sound::Disable
                });
            }
            MenuCommand::Page(page) => {
                if page == MenuPage::Information {
                    self.begin_video_information();
                }
                if let Some(menu) = self.video_menu_mut() {
                    menu.enter(page);
                }
            }
            MenuCommand::Rate(rate) => self.video_rate(rate),
            MenuCommand::Loop => self.video_loop(),
            MenuCommand::AutoNext => {
                self.settings.video_auto_next = !self.settings.video_auto_next;
                if self.settings.video_auto_next
                    && self.video().is_some_and(|v| v.preferences.looping)
                {
                    self.video_loop();
                }
                self.settings.save_video_preferences();
            }
            MenuCommand::Resume => {
                self.settings.video_resume = !self.settings.video_resume;
                self.settings.save_video_preferences();
            }
            MenuCommand::Section => self.video_section(),
            MenuCommand::GoTo => {
                self.close_video_menu();
                self.video_go_to();
            }
            MenuCommand::LoadSubtitles => {
                self.choose_video_subtitles();
                self.open_video_menu_page(MenuPage::Subtitles);
            }
            MenuCommand::SubtitleDelay(step) => self.video_subtitle_delay(step),
            MenuCommand::SubtitleStyle(style) => self.video_subtitle_style(style),
            MenuCommand::Framing(aspect, zoom) => self.video_framing(aspect, zoom),
            MenuCommand::Rotate => self.video_look(Look::rotated),
            MenuCommand::FlipHorizontal => self.video_look(Look::flipped_horizontally),
            MenuCommand::FlipVertical => self.video_look(Look::flipped_vertically),
            MenuCommand::ResetPicture => {
                self.video_look(Look::upright);
                self.video_framing(Aspect::Original, 100);
            }
            MenuCommand::Mini => {
                self.close_video_menu();
                self.toggle_mini_video();
            }
            MenuCommand::PlayItem(index) => {
                if let Some(path) = self.playlist.items().get(index).cloned() {
                    self.close_video_menu();
                    self.request_leave(PendingAction::Load(path));
                }
            }
            MenuCommand::MoveItem(index, offset) => {
                self.playlist.shift(index, offset);
                self.show_media_keys();
            }
            MenuCommand::RemoveItem(index) => {
                self.playlist.remove(index);
                self.show_media_keys();
            }
            MenuCommand::AddVideos => {
                self.choose_playlist_videos();
                self.show_media_keys();
            }
            MenuCommand::Shuffle => self.shuffle_playlist(),
            MenuCommand::ClearList => {
                self.playlist.clear();
                self.show_media_keys();
            }
            MenuCommand::OpenLink => {
                self.close_video_menu();
                self.open_video_link();
            }
            MenuCommand::CopyInformation => self.copy_video_information(),
            MenuCommand::PreviousFrame => self.video_previous_frame(),
            MenuCommand::NextFrame => self.video_next_frame(),
            MenuCommand::Navigate(offset) => {
                self.close_video_menu();
                self.navigate(offset);
            }
            MenuCommand::Update => {
                self.close_video_menu();
                self.begin_update_install();
            }
            MenuCommand::PreviousPosition => {
                if let Some(position) = self.video().and_then(|view| view.previous_position) {
                    self.close_video_menu();
                    self.video_seek_to(position);
                }
            }
            MenuCommand::Volume(delta) => self.video_audio(delta, false),
            MenuCommand::Mute => self.video_audio(0, true),
            MenuCommand::Audio(id) => self.send_video_control(Control::AudioTrack(id)),
            MenuCommand::Subtitle(id) => self.video_subtitle(id),
            MenuCommand::Chapter(position) => {
                self.close_video_menu();
                self.video_seek_to(position);
            }
            MenuCommand::File(command) => {
                self.close_video_menu();
                self.handle_command(command);
            }
            MenuCommand::ApplicationMenu => {
                self.close_video_menu();
                let _ = unsafe {
                    PostMessageW(
                        Some(self.hwnd),
                        WM_OPEN_APPLICATION_MENU,
                        WPARAM(MENU_AT_CURSOR),
                        LPARAM(0),
                    )
                };
            }
        }
        self.refresh_video_menu();
        self.render_video_panel();
    }
}

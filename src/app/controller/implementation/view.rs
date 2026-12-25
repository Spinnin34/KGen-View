use super::*;
use crate::settings::ViewMemory;
use aux_render::AuxKind;
use history::{Item, SavedView, ViewKind};

/// The pixels of an image that a part of the window shows, and their size on
/// screen.
pub(super) fn visible_region(
    area: RECT,
    destination: D2D_RECT_F,
    zoom: f32,
    (width, height): (u32, u32),
) -> ((u32, u32, u32, u32), (u32, u32)) {
    let first = |edge: i32, origin: f32| ((edge as f32 - origin) / zoom).floor().max(0.0) as u32;
    let last = |edge: i32, origin: f32| ((edge as f32 - origin) / zoom).ceil().max(0.0) as u32;
    let l = first(area.left, destination.left).min(width - 1);
    let t = first(area.top, destination.top).min(height - 1);
    let r = last(area.right, destination.left).clamp(l + 1, width);
    let b = last(area.bottom, destination.top).clamp(t + 1, height);
    let shown = |pixels: u32| (pixels as f32 * zoom).ceil().max(1.0) as u32;
    ((l, t, r, b), (shown(r - l), shown(b - t)))
}

/// Whether decoding the file again would give the pixels that are already here.
/// Smaller sizes are decoded again, since the codec reduces better than the screen.
fn shows_every_pixel(document: &ImageDocument, zoom: f32) -> bool {
    let (width, height) = document.view_dimensions();
    let frame = document.current_frame();
    let enough = |have: u32, full: u32| {
        let shown = (full as f32 * zoom.min(1.0)).ceil() as u32;
        have.abs_diff(shown) <= 1
    };
    document.revision == 0
        && !document.dirty
        && document.rendered_region == (0, 0, width, height)
        && enough(frame.width, width)
        && enough(frame.height, height)
}

impl AppState {
    /// How the history names an image. Remote images only have temporary files.
    fn history_item(&self, path: &Path) -> Option<Item> {
        if self.remote_catalog.is_some() {
            return None;
        }
        match self.active_archive_member(path) {
            Some((archive, member)) => Item::new(archive.source_path(), Some(member)),
            None => Item::new(path, None),
        }
    }

    /// Notes the zoom and position before the open image goes away.
    pub(super) fn remember_view(&mut self) {
        let memory = Settings::view_memory();
        if memory == ViewMemory::None || self.load_started.is_some() || !self.shows_images() {
            return;
        }
        let Some(document) = &self.document else {
            return;
        };
        let (width, height) = document.view_dimensions();
        let view = SavedView {
            kind: match self.zoom_mode {
                ZoomMode::Fit => ViewKind::Fit,
                ZoomMode::FitWidth => ViewKind::Width,
                ZoomMode::Actual => ViewKind::Actual,
                ZoomMode::Custom => ViewKind::Custom,
            },
            zoom: self.zoom,
            center: (
                self.center.0 / width.max(1) as f32,
                self.center.1 / height.max(1) as f32,
            ),
        };
        self.session_view = Some(view);
        if memory == ViewMemory::Image
            && let Some(item) = self.history_item(&document.path)
        {
            self.history.set_view(item, view);
        }
    }

    /// Chooses the zoom and position of the image that has just opened.
    pub(super) fn restore_view(&mut self) {
        self.zoom_mode = ZoomMode::Fit;
        let Some(document) = &self.document else {
            return;
        };
        let (width, height) = document.view_dimensions();
        let view = match Settings::view_memory() {
            ViewMemory::None => None,
            ViewMemory::Session => self.session_view,
            ViewMemory::Image => self
                .history_item(&document.path)
                .and_then(|item| self.history.view(&item)),
        };
        if let Some(view) = view {
            self.zoom_mode = match view.kind {
                ViewKind::Fit => ZoomMode::Fit,
                ViewKind::Width => ZoomMode::FitWidth,
                ViewKind::Actual => ZoomMode::Actual,
                ViewKind::Custom => ZoomMode::Custom,
            };
            self.zoom = view.zoom;
            self.center = (view.center.0 * width as f32, view.center.1 * height as f32);
        }
    }

    pub(super) fn set_view_memory(&mut self, memory: ViewMemory) {
        Settings::set_view_memory(memory);
        self.session_view = None;
        if memory != ViewMemory::Image {
            self.history.forget_views();
        }
        let language = self.lang();
        self.update_status(Some(match memory {
            ViewMemory::None => language.pick(
                "Cada imagen se abre ajustada a la ventana.",
                "Every image opens fitted to the window.",
            ),
            ViewMemory::Image => language.pick(
                "Cada imagen se abre con el último zoom y posición que tenía.",
                "Every image opens with its last zoom and position.",
            ),
            ViewMemory::Session => language.pick(
                "El zoom y la posición se mantienen al cambiar de imagen.",
                "Zoom and position stay the same in the next image.",
            ),
        }));
    }

    pub(super) fn schedule_view(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_VIEW);
            if !IsIconic(self.hwnd).as_bool() {
                let _ = SetTimer(Some(self.hwnd), TIMER_VIEW, 80, None);
            }
        }
    }

    pub(super) fn accept_aux_renders(&mut self) {
        for result in self.aux.take() {
            match result.kind {
                AuxKind::Compare => self.accept_compare(result),
                AuxKind::Loupe => self.accept_loupe(result),
                AuxKind::Facing => self.accept_facing(result),
                AuxKind::Pixel => self.accept_pixel(result),
            }
        }
    }

    pub(super) fn request_view(&mut self) {
        if self.load_started.is_some() || unsafe { IsIconic(self.hwnd).as_bool() } {
            return;
        }
        self.request_compare_view();
        self.request_facing_view();
        let Some(destination) = self.calculate_view() else {
            return;
        };
        let area = self.image_area();
        let document = self.document.as_ref().expect("document view");
        let ((l, t, r, b), target) =
            visible_region(area, destination, self.zoom, document.view_dimensions());
        let key = (
            self.generation,
            document.revision,
            self.requested_page,
            (l, t, r, b),
            target,
        );
        if self.view_key == Some(key) {
            return;
        }
        self.view_key = Some(key);
        if self.requested_page == document.frame_index && shows_every_pixel(document, self.zoom) {
            // A result still on its way is for a view that is no longer on screen.
            self.view_request = self.view_request.wrapping_add(1);
            self.view_pending = false;
            return;
        }
        let mut request = DecodeRequest::preview(target);
        request.page = self.requested_page;
        request.region = Some((l, t, r, b));
        self.view_request = self.view_request.wrapping_add(1);
        self.view_pending = true;
        self.loader.submit_view(
            self.generation,
            self.view_request,
            document.clone(),
            request,
            self.hwnd,
        );
    }

    pub(super) fn change_frame(&mut self, offset: isize) {
        let Some(document) = &self.document else {
            return;
        };
        if document.frame_count() <= 1 || self.load_started.is_some() || self.file_busy {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ANIMATION);
        }
        self.requested_page = (self.requested_page as isize + offset)
            .rem_euclid(document.frame_count() as isize) as usize;
        self.request_view();
    }

    pub(super) fn accept_view(&mut self, payload: ViewPayload) {
        if payload.generation != self.generation || payload.request_id != self.view_request {
            return;
        }
        self.view_pending = false;
        if payload.result.as_ref().is_ok_and(|rendered| {
            self.document.as_ref().is_none_or(|current| {
                current.id != rendered.id || current.revision != rendered.revision
            })
        }) {
            self.view_key = None;
            self.schedule_view();
            return;
        }
        match payload.result {
            Ok(document) => {
                let size_changed = self
                    .document
                    .as_ref()
                    .is_some_and(|current| current.original_size != document.original_size);
                // Keep the already uploaded whole frame when switching to a detail.
                // Move ownership so a later CopyFromMemory cannot overwrite it.
                let (w, h) = document.view_dimensions();
                if document.rendered_region == (0, 0, w, h) {
                    self.overview = None;
                } else if let Some(old) = &self.document
                    && old.rendered_region == (0, 0, w, h)
                    && old.frame_index == document.frame_index
                    && !self.bitmap_dirty
                    && !self.bitmaps.is_empty()
                    && self.adjust_preview.is_none()
                {
                    self.overview = Some(Overview {
                        id: old.id,
                        revision: old.revision,
                        page: old.frame_index,
                        epoch: self.target_epoch,
                        size: self.bitmap_size,
                        tiles: std::mem::take(&mut self.bitmaps),
                    });
                }
                self.document = Some(document);
                if self.adjust_window.0.is_null() {
                    // The new pixels already carry the applied change.
                    self.adjust_preview = None;
                }
                if size_changed {
                    self.view_key = None;
                    self.schedule_view();
                }
                self.invalidate_image();
                self.set_animation_timer();
                if self.prefetch_enabled {
                    self.start_prefetch();
                }
            }
            Err(error) => {
                self.view_key = None;
                self.requested_page = self
                    .document
                    .as_ref()
                    .map(|doc| doc.frame_index)
                    .unwrap_or(0);
                self.animation_playing = false;
                self.update_status(Some(&error.to_string()));
            }
        }
    }
}

#[test]
fn pixels_already_in_memory_are_not_decoded_again() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/kgen-view-logo.png");
    let mut full = ImageDocument::decode(&path).unwrap();
    assert!(shows_every_pixel(&full, 1.0) && shows_every_pixel(&full, 4.0));
    assert!(!shows_every_pixel(&full, 0.25), "reducing needs the codec");
    let request = DecodeRequest::preview((64, 64));
    let small = ImageDocument::decode_request(&path, &|| false, None, &request).unwrap();
    let zoom = 64.0 / small.view_dimensions().0.max(small.view_dimensions().1) as f32;
    assert!(shows_every_pixel(&small, zoom) && !shows_every_pixel(&small, 1.0));
    full.revision = 1;
    assert!(!shows_every_pixel(&full, 1.0));
}

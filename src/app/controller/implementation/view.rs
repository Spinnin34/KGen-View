use super::*;
use aux_render::AuxKind;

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

impl AppState {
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
            }
        }
    }

    pub(super) fn request_view(&mut self) {
        if self.load_started.is_some() || unsafe { IsIconic(self.hwnd).as_bool() } {
            return;
        }
        self.request_compare_view();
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

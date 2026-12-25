use super::*;

const SKIP_NOTICE_TIME: Duration = Duration::from_secs(10);

impl AppState {
    pub(super) fn invalidate_image(&mut self) {
        self.bitmap_dirty = true;
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.update_status(None);
    }

    pub(super) fn update_status(&mut self, temporary: Option<&str>) {
        if self.video_notice(temporary) {
            return;
        }
        if temporary.is_none() && self.pdf_is_active() {
            return self.update_pdf_status();
        }
        let library = self.library_status();
        self.status_model = if let Some(value) = temporary {
            StatusModel::message(value)
        } else if let Some((_, notice)) = self
            .skip_notice
            .as_ref()
            .filter(|(since, _)| since.elapsed() < SKIP_NOTICE_TIME)
        {
            StatusModel::message(notice)
        } else if let Some(document) = &self.document {
            let frame = document.current_frame();
            let (width, height) = document.view_dimensions();
            let folder = self
                .spread_label()
                .or_else(|| {
                    self.image_position()
                        .map(|(index, count)| format!("{index}/{count}"))
                })
                .unwrap_or_else(|| "—".into());
            let disk_size = crate::platform::text::format_bytes_decimal(document.file_size);
            let ram_size = crate::platform::text::format_bytes_decimal(frame.pixels.len() as u64);
            let file_time = file_timestamp_short(&document.path);
            StatusModel {
                primary: format!("{} x {} x 32 BPP", width, height),
                position: Some(folder),
                zoom: Some(format!("{:.0} %", self.zoom * 100.0)),
                size: Some(format!("{} / {}", disk_size, ram_size)),
                date: Some(file_time),
                message: library,
            }
        } else {
            StatusModel::message(tr(self.lang(), Text::NoImage))
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
}

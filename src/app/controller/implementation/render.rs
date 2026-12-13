use super::*;

impl AppState {
    pub(super) unsafe fn create_controls(&mut self) {
        let _ = std::thread::Builder::new()
            .name("resize-animation".into())
            .spawn(|| {
                loading_gif();
            });
        self.pdf_service.start(self.hwnd);
        self.file_service.start(self.hwnd);
        self.folder_watcher.start(self.hwnd);
        unsafe { DragAcceptFiles(self.hwnd, true) };
        unsafe {
            self.apply_theme();
        }
        self.update_status(None);
    }

    pub(super) unsafe fn apply_theme(&self) {
        unsafe { apply_window_theme(self.hwnd, self.settings.is_dark()) };
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    pub(super) fn chrome_layout(&self) -> ChromeLayout {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        ChromeLayout::calculate(
            self.hwnd,
            rect,
            self.fullscreen || self.video().is_some(),
            self.pdf.is_some(),
            self.update_available.is_some(),
        )
    }

    pub(super) fn keeps_window_size(&self) -> bool {
        self.fullscreen || unsafe { IsZoomed(self.hwnd).as_bool() }
    }

    pub(super) unsafe fn ensure_target(&mut self) -> Result<(), WinError> {
        if self.target.is_none() {
            let mut client = RECT::default();
            unsafe { GetClientRect(self.hwnd, &mut client)? };
            let hwnd_properties = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U {
                    width: client.right.max(1) as u32,
                    height: client.bottom.max(1) as u32,
                },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            // The app's layout and input coordinates use physical client pixels
            // and apply the window DPI scale explicitly. Keep Direct2D in that
            // same coordinate space instead of also scaling through system DPI.
            let render_properties = D2D1_RENDER_TARGET_PROPERTIES {
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            self.target = Some(unsafe {
                self.d2d_factory
                    .CreateHwndRenderTarget(&render_properties, &hwnd_properties)?
            });
        }
        Ok(())
    }

    pub(super) unsafe fn ensure_bitmap(&mut self) -> Result<(), WinError> {
        if let Some((width, height, pixels)) = self.fast_preview.as_ref().map(|payload| {
            (
                payload.preview.width,
                payload.preview.height,
                payload.preview.pixels.clone(),
            )
        }) {
            unsafe {
                self.ensure_target()?;
            }
            self.bitmaps.clear();
            if self
                .fast_preview_bitmap
                .as_ref()
                .is_some_and(|bitmap| bitmap.width == width && bitmap.height == height)
                && !self.bitmap_dirty
            {
                return Ok(());
            }
            self.fast_preview_bitmap = None;
            let bytes = pixels.len();
            let memory = crate::resources::gpu_budget()
                .reserve(bytes)
                .map_err(|message| {
                    WinError::new(windows::core::HRESULT(0x8007000Eu32 as i32), message)
                })?;
            let properties = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let target = self.target.as_ref().ok_or_else(WinError::empty)?;
            let bitmap = unsafe {
                target.CreateBitmap(
                    D2D_SIZE_U { width, height },
                    Some(pixels.as_ptr().cast()),
                    width * 4,
                    &properties,
                )?
            };
            self.fast_preview_bitmap = Some(FastPreviewBitmap {
                bitmap,
                width,
                height,
                _memory: memory,
            });
            self.bitmap_dirty = false;
            return Ok(());
        }
        self.fast_preview_bitmap = None;
        if self.document.is_none() {
            self.bitmaps.clear();
            return Ok(());
        }
        unsafe {
            self.ensure_target()?;
        }
        let frame = self.document.as_ref().unwrap().current_frame();
        let target = self.target.as_ref().unwrap();
        let tile_size = unsafe { target.GetMaximumBitmapSize() }.clamp(1, 2048);
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let reuse = !self.bitmaps.is_empty() && self.bitmap_size == (frame.width, frame.height);
        if reuse && !self.bitmap_dirty {
            return Ok(());
        }
        let _span = crate::diagnostics::Span::new("gpu_upload");
        if !reuse {
            self.bitmaps.clear();
            for top in (0..frame.height).step_by(tile_size as usize) {
                for left in (0..frame.width).step_by(tile_size as usize) {
                    let width = tile_size.min(frame.width - left);
                    let height = tile_size.min(frame.height - top);
                    let memory = crate::resources::gpu_budget()
                        .reserve(width as usize * height as usize * 4)
                        .map_err(|message| {
                            WinError::new(windows::core::HRESULT(0x8007000Eu32 as i32), message)
                        })?;
                    let offset = (top as usize * frame.width as usize + left as usize) * 4;
                    let bitmap = unsafe {
                        target.CreateBitmap(
                            D2D_SIZE_U { width, height },
                            Some(frame.pixels[offset..].as_ptr().cast()),
                            frame.width * 4,
                            &properties,
                        )?
                    };
                    self.bitmaps.push(BitmapTile {
                        bitmap,
                        left,
                        top,
                        width,
                        height,
                        _memory: memory,
                    });
                }
            }
        } else {
            for tile in &self.bitmaps {
                let offset = (tile.top as usize * frame.width as usize + tile.left as usize) * 4;
                unsafe {
                    tile.bitmap.CopyFromMemory(
                        None,
                        frame.pixels[offset..].as_ptr().cast(),
                        frame.width * 4,
                    )?;
                }
            }
        }
        self.bitmap_size = (frame.width, frame.height);
        self.bitmap_dirty = false;
        Ok(())
    }

    pub(super) fn image_area(&self) -> RECT {
        let image = self.chrome_layout().image;
        RECT {
            left: image.left.round() as i32,
            top: image.top.round() as i32,
            right: image.right.round() as i32,
            bottom: image.bottom.round() as i32,
        }
    }

    pub(super) fn calculate_view(&mut self) -> Option<D2D_RECT_F> {
        let (width, height) = self.document.as_ref()?.view_dimensions();
        let area = self.image_area();
        let aw = (area.right - area.left).max(1) as f32;
        let ah = (area.bottom - area.top).max(1) as f32;
        let iw = width as f32;
        let ih = height as f32;
        self.zoom = match self.zoom_mode {
            ZoomMode::Fit => (aw / iw).min(ah / ih),
            ZoomMode::FitWidth => (aw / iw).max(0.001),
            ZoomMode::Actual => 1.0,
            ZoomMode::Custom => self.zoom.clamp(0.01, 64.0),
        };
        if !matches!(self.zoom_mode, ZoomMode::Custom) {
            self.center = (iw / 2.0, ih / 2.0);
        }
        let cx = (area.left + area.right) as f32 / 2.0;
        let cy = (area.top + area.bottom) as f32 / 2.0;
        Some(D2D_RECT_F {
            left: cx - self.center.0 * self.zoom,
            top: cy - self.center.1 * self.zoom,
            right: cx + (iw - self.center.0) * self.zoom,
            bottom: cy + (ih - self.center.1) * self.zoom,
        })
    }

    pub(super) unsafe fn paint(&mut self, hdc: windows::Win32::Graphics::Gdi::HDC) {
        if self.video().is_some() {
            use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, FillRect, GetStockObject, HBRUSH};
            let mut client = RECT::default();
            unsafe {
                let _ = GetClientRect(self.hwnd, &mut client);
                FillRect(hdc, &client, HBRUSH(GetStockObject(BLACK_BRUSH).0));
            }
            return;
        }
        if unsafe { self.ensure_target() }.is_err() {
            return;
        }
        if let Err(error) = unsafe { self.ensure_bitmap() } {
            eprintln!("KGen View Direct2D bitmap error: {error:?}");
        }
        let palette = Palette::for_dark(self.settings.is_dark());
        let Some(target) = self.target.clone() else {
            return;
        };
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&palette.canvas));
        }
        let layout = self.chrome_layout();
        let mut fast_preview_drawn = false;
        let mut document_drawn = false;
        if self.pdf.is_some() {
            document_drawn = self.draw_pdf(&target, layout.image);
        } else if self.fast_preview.is_some() {
            if let (Some(preview), Some(bitmap)) = (
                self.fast_preview.as_ref(),
                self.fast_preview_bitmap.as_ref(),
            ) {
                let area = layout.image;
                let area_width = (area.right - area.left).max(1.0);
                let area_height = (area.bottom - area.top).max(1.0);
                let scale = (area_width / preview.preview.width as f32)
                    .min(area_height / preview.preview.height as f32);
                let width = preview.preview.width as f32 * scale;
                let height = preview.preview.height as f32 * scale;
                let region = D2D_RECT_F {
                    left: area.left + (area_width - width) / 2.0,
                    top: area.top + (area_height - height) / 2.0,
                    right: area.left + (area_width + width) / 2.0,
                    bottom: area.top + (area_height + height) / 2.0,
                };
                unsafe {
                    target.DrawBitmap(
                        &bitmap.bitmap,
                        Some(&region),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
                fast_preview_drawn = true;
            }
        } else {
            let destination = self.calculate_view();
            if let (Some(document), Some(destination)) = (self.document.as_ref(), destination) {
                let frame = document.current_frame();
                let (l, t, r, b) = document.rendered_region;
                let sx = (r - l) as f32 / frame.width as f32 * self.zoom;
                let sy = (b - t) as f32 / frame.height as f32 * self.zoom;
                for tile in &self.bitmaps {
                    let region = D2D_RECT_F {
                        left: destination.left + l as f32 * self.zoom + tile.left as f32 * sx,
                        top: destination.top + t as f32 * self.zoom + tile.top as f32 * sy,
                        right: destination.left
                            + l as f32 * self.zoom
                            + (tile.left + tile.width) as f32 * sx,
                        bottom: destination.top
                            + t as f32 * self.zoom
                            + (tile.top + tile.height) as f32 * sy,
                    };
                    unsafe {
                        target.DrawBitmap(
                            &tile.bitmap,
                            Some(&region),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                }
                document_drawn = !self.bitmaps.is_empty();
            }
        }
        if let Some(start) = self.resize_started {
            let area = layout.image;
            let rect = D2D_RECT_F {
                left: area.left,
                top: area.top,
                right: area.right,
                bottom: area.bottom,
            };
            let opacity = self.resize_finished.map_or_else(
                || (start.elapsed().as_secs_f32() * 5.).min(1.),
                |end| {
                    (end.saturating_duration_since(start).as_secs_f32() * 5.).min(1.)
                        * (1. - end.elapsed().as_secs_f32() / 0.18).max(0.)
                },
            );
            resize_overlay(&target, rect, start.elapsed().as_secs_f32(), opacity);
        }
        let mut status = self.status_model.clone();
        if let Some(label) = self.pdf_hover_label() {
            status.primary = label.to_owned();
        }
        if self.pdf.is_none()
            && let Some(label) = self.chrome.label_for_hover(self.lang())
        {
            status.primary = label.to_string();
        }
        let active_command = match self.zoom_mode {
            ZoomMode::Fit => Some(cmd::FIT),
            ZoomMode::FitWidth => Some(cmd::FIT_WIDTH),
            ZoomMode::Actual => Some(cmd::ACTUAL),
            ZoomMode::Custom => None,
        };
        if self.pdf.is_none() {
            unsafe {
                self.chrome.draw(
                    &target,
                    &layout,
                    palette,
                    active_command,
                    self.lang(),
                    self.settings.is_dark(),
                );
            }
        } else {
            unsafe {
                self.chrome.draw_menu_only(
                    &target,
                    &layout,
                    palette,
                    self.lang(),
                    self.settings.is_dark(),
                );
            }
        }
        if let (Some(start), Some(end)) = (self.selection_start, self.selection_end) {
            let rect = D2D_RECT_F {
                left: start.x.min(end.x) as f32,
                top: start.y.min(end.y) as f32,
                right: start.x.max(end.x) as f32,
                bottom: start.y.max(end.y) as f32,
            };
            if let Some(brush) = self.chrome.accent_brush() {
                unsafe { target.DrawRectangle(&rect, brush, 2.0, None) };
            }
        }
        if let Some(fonts) = self.chrome.fonts(layout.scale) {
            if self.pdf.is_some() {
                self.draw_pdf_chrome(&target, &fonts);
                self.draw_pdf_sidebar_labels(&target, layout.image, &fonts);
            }
            crate::ui::status::draw(&target, &layout, &status, self.settings.is_dark(), &fonts);
        }
        if unsafe { target.EndDraw(None, None) }.is_err() {
            self.target = None;
            self.bitmaps.clear();
            self.fast_preview_bitmap = None;
            if let Some(view) = self.pdf.as_mut() {
                view.device_lost();
            }
            self.chrome.reset_render_resources();
        } else {
            if fast_preview_drawn {
                if let Some(started) = self.fast_preview_started.take() {
                    crate::diagnostics::elapsed("fast_preview_visible", started.elapsed());
                }
                if self.fast_preview_ack_pending
                    && let Some(preview) = self.fast_preview.as_ref()
                {
                    self.loader
                        .ack_fast_preview(preview.generation, &preview.path);
                    self.fast_preview_ack_pending = false;
                }
            }
            if document_drawn
                && self.final_preview_generation == Some(self.generation)
                && let Some(started) = self.final_preview_started.take()
            {
                crate::diagnostics::elapsed("final_preview_ready", started.elapsed());
            }
            if (fast_preview_drawn || document_drawn)
                && let Some(started) = self.first_visible.take()
            {
                self.first_visible_recorded = true;
                let stage = if self.first_visible_cache_hit {
                    "first_visible_cache_hit"
                } else {
                    "first_visible_cold"
                };
                crate::diagnostics::elapsed(stage, started.elapsed());
            }
        }
    }
}

fn overlay_size(width: f32, height: f32) -> f32 {
    width.min(height).max(0.) * 0.62
}

#[test]
fn resize_indicator_tracks_the_shorter_side() {
    assert_eq!(overlay_size(800., 500.), 310.);
    assert_eq!(overlay_size(1000., 1600.), 620.);
    assert_eq!(overlay_size(-1., 50.), 0.);
}

fn resize_overlay(target: &ID2D1HwndRenderTarget, area: D2D_RECT_F, t: f32, fade: f32) {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.,
        dpiY: 96.,
    };
    let draw = |bytes: &[u8], width, height, rect: &D2D_RECT_F, opacity| unsafe {
        if let Ok(bitmap) = target.CreateBitmap(
            D2D_SIZE_U { width, height },
            Some(bytes.as_ptr().cast()),
            width * 4,
            &props,
        ) {
            target.DrawBitmap(
                &bitmap,
                Some(rect),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    };
    let mut wave = [0u8; 144 * 90 * 4];
    let center = (t / 3.2).fract() * 1.9 - 0.45;
    let mut intensity = [0u8; 257];
    for (i, v) in intensity.iter_mut().enumerate() {
        let x = (i as f32 / 256. - center) * 5.;
        *v = (164. - 32. * (-x * x).exp()) as u8;
    }
    for (y, row) in wave.as_chunks_mut::<576>().0.iter_mut().enumerate() {
        let offset = (y as f32 / 89. * 112. + 5. * (y as f32 * 0.058 + t * 1.6).sin()) as usize;
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p.copy_from_slice(&[16, 9, 10, intensity[(x + offset).min(256)]]);
        }
    }
    draw(&wave, 144, 90, &area, fade);
    let Some(animation) = GIF.get().and_then(Option::as_ref) else {
        return;
    };
    let now = (t * 1000.) % animation.duration;
    let index = animation
        .frames
        .partition_point(|(end, _)| *end <= now)
        .min(animation.frames.len() - 1);
    let start = if index == 0 {
        0.
    } else {
        animation.frames[index - 1].0
    };
    let (end, current) = &animation.frames[index];
    let next = &animation.frames[(index + 1) % animation.frames.len()].1;
    let mix = ((now - start) / (end - start)).clamp(0., 1.);
    let size = overlay_size(area.right - area.left, area.bottom - area.top);
    let x = (area.left + area.right - size) * 0.5;
    let y = (area.top + area.bottom - size) * 0.5;
    let rect = D2D_RECT_F {
        left: x,
        top: y,
        right: x + size,
        bottom: y + size,
    };
    let mut pixels = vec![0u8; current.len()];
    let weight = (mix * 256.) as u16;
    for ((dst, &a), &b) in pixels.iter_mut().zip(current).zip(next) {
        *dst = ((u16::from(a) * (256 - weight) + u16::from(b) * weight) >> 8) as u8;
    }
    draw(&pixels, animation.width, animation.height, &rect, fade);
}

static GIF: std::sync::OnceLock<Option<LoadingGif>> = std::sync::OnceLock::new();
struct LoadingGif {
    width: u32,
    height: u32,
    frames: Vec<(f32, Vec<u8>)>,
    duration: f32,
}
fn loading_gif() -> Option<&'static LoadingGif> {
    use image::{AnimationDecoder, ImageDecoder};

    GIF.get_or_init(|| {
        let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(include_bytes!(
            "../../../../resources/resize.gif"
        )))
        .ok()?;
        let (width, height) = decoder.dimensions();
        let mut frames = Vec::new();
        let mut duration = 0.;
        for frame in decoder.into_frames() {
            let frame = frame.ok()?;
            let (num, den) = frame.delay().numer_denom_ms();
            duration += (num as f32 / den as f32).max(10.);
            let mut pixels = frame.into_buffer();
            for p in pixels.pixels_mut() {
                let [r, g, b, a] = p.0;
                let mul = |v: u8| ((v as u16 * a as u16) / 255) as u8;
                p.0 = [mul(b), mul(g), mul(r), a];
            }
            frames.push((duration, pixels.into_raw()));
        }
        (!frames.is_empty()).then_some(LoadingGif {
            width,
            height,
            frames,
            duration,
        })
    })
    .as_ref()
}
#[test]
fn loading_animation_decodes() {
    let gif = loading_gif().unwrap();
    assert!(gif.frames.len() > 1 && gif.duration > 0.);
    eprintln!("{} frames / {} ms", gif.frames.len(), gif.duration);
}

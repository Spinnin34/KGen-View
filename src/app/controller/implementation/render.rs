use super::*;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;

impl AppState {
    pub(super) unsafe fn create_controls(&mut self) {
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

    pub(super) fn invalidate(&self) {
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    pub(super) fn chrome_layout(&self) -> ChromeLayout {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        let mut layout = ChromeLayout::calculate(
            self.hwnd,
            rect,
            self.fullscreen || self.video().is_some(),
            self.pdf.is_some(),
            self.update_available.is_some(),
        );
        // The filmstrip sits below the image or the comparison legend.
        layout.image.bottom =
            (layout.image.bottom - self.strip_height(layout.scale)).max(layout.image.top);
        layout
    }

    pub(super) fn keeps_window_size(&self) -> bool {
        self.fullscreen || self.video_is_mini() || unsafe { IsZoomed(self.hwnd).as_bool() }
    }

    pub(super) unsafe fn ensure_target(&mut self) -> Result<(), WinError> {
        if self.target.is_none() {
            let _span = crate::diagnostics::Span::new("target_create");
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
            self.target_epoch += 1;
        }
        Ok(())
    }

    /// Gives back everything that lives on the graphics card. The next frame
    /// creates what it needs again.
    pub(super) fn release_graphics(&mut self) {
        self.end_fade();
        self.bitmaps.clear();
        self.overview = None;
        self.fast_preview_bitmap = None;
        self.gallery.release_bitmaps();
        if let Some(compare) = &mut self.compare {
            compare.release_bitmap();
        }
        if let Some(loupe) = &mut self.loupe {
            loupe.release_bitmap();
        }
        self.comic.release_bitmap();
        if let Some(view) = self.pdf.as_mut() {
            view.device_lost();
        }
        self.chrome.reset_render_resources();
        self.target = None;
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
        let mut frame = self.document.as_ref().unwrap().current_frame();
        let mut adjusted = None;
        if self.bitmap_dirty
            && let Some(adjust) = self.adjust_preview
        {
            let mut copy = frame.clone();
            if copy
                .pixels
                .try_make_mut()
                .is_ok_and(|pixels| adjust.apply(pixels, &|| false).is_ok())
            {
                adjusted = Some(copy);
            }
        }
        if let Some(adjusted) = &adjusted {
            frame = adjusted;
        }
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
                        memory: Arc::new(memory),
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

    pub(super) fn whole_image_area(&self) -> RECT {
        let layout = self.chrome_layout();
        let mut image = layout.image;
        if self.compare.is_some() {
            image.bottom -= compare::legend_height(image, layout.scale);
        }
        RECT {
            left: image.left.round() as i32,
            top: image.top.round() as i32,
            right: image.right.round() as i32,
            bottom: image.bottom.round() as i32,
        }
    }

    // Paint only newly exposed bands. Drawing behind translucent detail
    // would apply its alpha twice.
    fn draw_exposed(&self, target: &ID2D1HwndRenderTarget, d: D2D_RECT_F, canvas: D2D_RECT_F) {
        let (Some(base), Some(doc)) = (&self.overview, &self.document) else {
            return;
        };
        if base.id != doc.id
            || base.revision != doc.revision
            || base.page != doc.frame_index
            || base.epoch != self.target_epoch
        {
            return;
        }
        let (l, t, r, b) = doc.rendered_region;
        let detail = D2D_RECT_F {
            left: d.left + l as f32 * self.zoom,
            top: d.top + t as f32 * self.zoom,
            right: d.left + r as f32 * self.zoom,
            bottom: d.top + b as f32 * self.zoom,
        };
        let sx = (d.right - d.left) / base.size.0 as f32;
        let sy = (d.bottom - d.top) / base.size.1 as f32;
        for band in exposed_bands(d, detail) {
            let Some(clip) = visible_image(band, canvas) else {
                continue;
            };
            unsafe { target.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED) };
            for tile in &base.tiles {
                let rect = D2D_RECT_F {
                    left: d.left + tile.left as f32 * sx,
                    top: d.top + tile.top as f32 * sy,
                    right: d.left + (tile.left + tile.width) as f32 * sx,
                    bottom: d.top + (tile.top + tile.height) as f32 * sy,
                };
                if visible_image(rect, clip).is_some() {
                    unsafe {
                        target.DrawBitmap(
                            &tile.bitmap,
                            Some(&rect),
                            1.,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        )
                    };
                }
            }
            unsafe { target.PopAxisAlignedClip() };
        }
    }

    /// Where each part of the open image goes on screen.
    pub(super) fn tile_places(
        &self,
        destination: D2D_RECT_F,
    ) -> impl Iterator<Item = (&BitmapTile, D2D_RECT_F)> {
        let zoom = self.zoom;
        self.document.iter().flat_map(move |document| {
            let frame = document.current_frame();
            let (l, t, r, b) = document.rendered_region;
            let sx = (r - l) as f32 / frame.width as f32 * zoom;
            let sy = (b - t) as f32 / frame.height as f32 * zoom;
            let (left, top) = (
                destination.left + l as f32 * zoom,
                destination.top + t as f32 * zoom,
            );
            self.bitmaps.iter().map(move |tile| {
                let place = D2D_RECT_F {
                    left: left + tile.left as f32 * sx,
                    top: top + tile.top as f32 * sy,
                    right: left + (tile.left + tile.width) as f32 * sx,
                    bottom: top + (tile.top + tile.height) as f32 * sy,
                };
                (tile, place)
            })
        })
    }

    pub(super) fn calculate_view(&mut self) -> Option<D2D_RECT_F> {
        let (width, height) = self.document.as_ref()?.view_dimensions();
        let area = self.image_area();
        let aw = (area.right - area.left).max(1) as f32;
        let ah = (area.bottom - area.top).max(1) as f32;
        let iw = width as f32;
        let ih = height as f32;
        // Two pages of a comic share the window.
        let (left, span) = self.view_span((width, height));
        self.zoom = match self.zoom_mode {
            ZoomMode::Fit => (aw / span).min(ah / ih),
            ZoomMode::FitWidth => (aw / span).max(0.001),
            ZoomMode::Actual => 1.0,
            ZoomMode::Custom => self.zoom.clamp(0.01, 64.0),
        };
        if !matches!(self.zoom_mode, ZoomMode::Custom) {
            self.center = (left + span / 2.0, ih / 2.0);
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

    /// Windows believes that a failed frame was painted, so another one has to be
    /// asked for. A graphics card that takes long to come back is not insisted on.
    fn retry_frame(&mut self) {
        const AT_ONCE: u32 = 3;
        const WAIT_MS: u32 = 250;
        self.failed_frames = self.failed_frames.saturating_add(1);
        if self.failed_frames <= AT_ONCE {
            self.invalidate();
        } else {
            unsafe { SetTimer(Some(self.hwnd), TIMER_REDRAW, WAIT_MS, None) };
        }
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
            self.retry_frame();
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
        let mut image_bounds = None;
        let mut fast_preview_drawn = false;
        let mut document_drawn = false;
        if self.pdf.is_some() {
            document_drawn = self.draw_pdf(&target);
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
                image_bounds = Some(region);
                fast_preview_drawn = true;
            }
        } else {
            let destination = self.calculate_view();
            if let Some(destination) = destination {
                let clip = self.compare_clip();
                if let Some(clip) = &clip {
                    unsafe { target.PushAxisAlignedClip(clip, D2D1_ANTIALIAS_MODE_ALIASED) };
                }
                let fading = clip.is_none() && self.push_fade(&target);
                self.draw_exposed(&target, destination, layout.image.as_d2d());
                for (tile, region) in self.tile_places(destination) {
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
                if fading {
                    unsafe { target.PopLayer() };
                }
                self.draw_facing(&target, destination);
                if clip.is_some() {
                    unsafe { target.PopAxisAlignedClip() };
                    self.draw_compare(&target, destination, &layout);
                }
                self.draw_loupe(&target, destination, layout.scale);
                document_drawn = !self.bitmaps.is_empty();
                image_bounds = document_drawn.then_some(destination);
            }
        }
        if let (Some(start), Some(bounds)) = (self.resize_started, image_bounds)
            && let Some(rect) = visible_image(bounds, layout.image.as_d2d())
        {
            let opacity = self.resize_finished.map_or_else(
                || (start.elapsed().as_secs_f32() * 5.).min(1.),
                |end| {
                    (end.saturating_duration_since(start).as_secs_f32() * 5.).min(1.)
                        * (1. - end.elapsed().as_secs_f32() / 0.18).max(0.)
                },
            );
            resize_overlay(&target, rect, start.elapsed().as_secs_f32(), opacity);
        }
        self.draw_hovered_color(&target, layout.scale);
        self.draw_open_mark(&target, layout.scale);
        self.draw_gallery(&target, &layout);
        let mut status =
            if self.gallery.open && !self.fullscreen && self.status_model.position.is_some() {
                self.gallery_status(&layout)
            } else {
                self.status_model.clone()
            };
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
        let chrome_started = crate::diagnostics::enabled().then(Instant::now);
        if self.pdf.is_none() {
            unsafe {
                if self.chrome.beta_icons != self.settings.beta_icons {
                    self.chrome.beta_icons = self.settings.beta_icons;
                    self.chrome.reset_render_resources();
                }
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
            crate::ui::status::draw(&target, &layout, &status, self.settings.is_dark(), &fonts);
        }
        if let Some(started) = chrome_started {
            crate::diagnostics::elapsed("paint_chrome", started.elapsed());
        }
        let presented = {
            let _span = crate::diagnostics::Span::new("paint_present");
            unsafe { target.EndDraw(None, None) }
        };
        if presented.is_err() {
            self.target = None;
            self.end_fade();
            self.bitmaps.clear();
            self.fast_preview_bitmap = None;
            if let Some(view) = self.pdf.as_mut() {
                view.device_lost();
            }
            self.chrome.reset_render_resources();
            self.retry_frame();
        } else {
            self.failed_frames = 0;
            // The screen sets the pace of the movement.
            if self.pdf_is_moving() {
                self.invalidate();
            }
            if fast_preview_drawn && let Some(started) = self.fast_preview_started.take() {
                crate::diagnostics::elapsed("fast_preview_visible", started.elapsed());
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
    width.min(height).max(0.) * 0.54
}

#[test]
fn resize_indicator_tracks_the_shorter_side() {
    assert_eq!(overlay_size(800., 500.), 270.);
    assert_eq!(overlay_size(1000., 1600.), 540.);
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
        *v = (178. - 51. * (-x * x).exp()) as u8;
    }
    for (y, row) in wave.as_chunks_mut::<576>().0.iter_mut().enumerate() {
        let offset = (y as f32 / 89. * 112. + 5. * (y as f32 * 0.058 + t * 1.6).sin()) as usize;
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p.copy_from_slice(&[16, 9, 10, intensity[(x + offset).min(256)]]);
        }
    }
    draw(&wave, 144, 90, &area, fade);

    let size = overlay_size(area.right - area.left, area.bottom - area.top);
    let scale = size / 256.;
    let x = (area.left + area.right - size) * 0.5;
    let y = (area.top + area.bottom - size) * 0.5;
    let mut color = crate::ui::theme::rgb(0xb59aff);
    color.a = fade;
    let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&color, None) }) else {
        return;
    };
    for (top, bottom) in indicator_bands(t) {
        let radius = if top == 32. || bottom == 224. {
            8.
        } else {
            20.
        };
        let rect = crate::ui::layout::PxRect::new(
            x + 32. * scale,
            y + top * scale,
            x + 224. * scale,
            y + bottom * scale,
        );
        unsafe { target.FillRoundedRectangle(&rect.as_rounded(radius * scale), &brush) };
    }
}

fn exposed_bands(full: D2D_RECT_F, detail: D2D_RECT_F) -> [D2D_RECT_F; 4] {
    [
        D2D_RECT_F {
            bottom: detail.top,
            ..full
        },
        D2D_RECT_F {
            top: detail.bottom,
            ..full
        },
        D2D_RECT_F {
            left: full.left,
            right: detail.left,
            ..detail
        },
        D2D_RECT_F {
            left: detail.right,
            right: full.right,
            ..detail
        },
    ]
}

#[test]
fn overview_fills_only_missing_pixels() {
    let full = D2D_RECT_F {
        left: 0.,
        top: 0.,
        right: 100.,
        bottom: 100.,
    };
    let crop = D2D_RECT_F {
        left: 5.,
        top: 10.,
        right: 95.,
        bottom: 70.,
    };
    let bands = exposed_bands(full, crop);
    assert!(bands.iter().all(|b| visible_image(*b, crop).is_none()));
    assert_eq!(
        bands
            .iter()
            .map(|b| (b.right - b.left) * (b.bottom - b.top))
            .sum::<f32>(),
        4600.
    );
}

fn visible_image(image: D2D_RECT_F, canvas: D2D_RECT_F) -> Option<D2D_RECT_F> {
    let rect = D2D_RECT_F {
        left: image.left.max(canvas.left),
        top: image.top.max(canvas.top),
        right: image.right.min(canvas.right),
        bottom: image.bottom.min(canvas.bottom),
    };
    (rect.left < rect.right && rect.top < rect.bottom).then_some(rect)
}

// Vertical positions from resize.gif (30 ms steps and a one-second hold).
fn indicator_bands(seconds: f32) -> impl Iterator<Item = (f32, f32)> {
    const Y: [f32; 41] = [
        69., 69., 68., 66., 63., 59., 54., 48., 39., 30., 20., 9., -1., -10., -19., -27., -34.,
        -41., -47., -52., -57., -61., -65., -68., -72., -75., -77., -79., -81., -83., -84., -86.,
        -87., -88., -89., -89., -90., -90., -90., -90., -91.,
    ];
    let frame = ((seconds % 2.2) / 0.03).min(40.);
    let i = (frame as usize).min(39);
    let top = Y[i] + (Y[i + 1] - Y[i]) * (frame - i as f32);
    let mut bands = [(32., 48.), (top, top + 117.5), (208., 224.)];
    if top <= 48. {
        bands[0].1 = (top + 117.5).max(48.);
        bands[1] = (top + 160., (top + 277.5).min(208.));
        if bands[1].1 >= 208. {
            bands[2].0 = bands[1].0.min(208.);
            bands[1] = (0., 0.);
        }
    }
    bands.into_iter().filter(|(a, b)| b > a)
}

#[test]
fn overlay_clips_to_visible_image_and_loops() {
    let rect = |left, right| D2D_RECT_F {
        left,
        right,
        top: 10.,
        bottom: 60.,
    };
    let clipped = visible_image(rect(-50., 75.), rect(0., 100.)).unwrap();
    assert_eq!((clipped.left, clipped.right), (0., 75.));
    assert!(visible_image(rect(130., 150.), rect(0., 100.)).is_none());
    for step in 0..220 {
        let bands = indicator_bands(step as f32 / 100.).collect::<Vec<_>>();
        assert!(bands.iter().all(|&(a, b)| a >= 32. && b <= 224. && a < b));
        assert!(bands.windows(2).all(|pair| pair[0].1 <= pair[1].0));
    }
    assert!(indicator_bands(0.).eq(indicator_bands(1.8)));
}

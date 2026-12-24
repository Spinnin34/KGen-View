//! Images of the pages: what to ask PDFium for and what to keep in graphics memory.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use windows::Win32::Graphics::{
    Direct2D::{
        Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        D2D1_BITMAP_PROPERTIES, ID2D1Bitmap, ID2D1HwndRenderTarget,
    },
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};

use crate::{
    pdf::{MAX_RASTER_PIXELS, MAX_RASTER_SIDE, Pixels, RasterRegion, RasterRequest},
    resources::{MIB, Reservation, gpu_budget},
    ui::layout::PxRect,
};

/// Pages with more pixels than this are drawn from their visible part.
const WHOLE_PAGE_PIXELS: f32 = 6_000_000.0;
/// Page behind the detail, for the moment before it arrives.
const BASE_PIXELS: f32 = 1_200_000.0;
/// Images waiting to be used and images on the graphics card.
const CACHE_BYTES: usize = 96 * MIB;
const GPU_BYTES: usize = 44 * MIB;

/// Time that a page takes to appear.
const FADE_TIME: Duration = Duration::from_millis(170);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Layer {
    Page,
    Detail,
    Thumbnail,
}

impl Layer {
    pub fn of(request: &RasterRequest) -> Self {
        if request.thumbnail {
            Self::Thumbnail
        } else if request.region.is_some() {
            Self::Detail
        } else {
            Self::Page
        }
    }
}

struct Raster {
    request: RasterRequest,
    pixels: Option<Pixels>,
    bitmap: Option<(ID2D1Bitmap, Reservation)>,
    bytes: usize,
    used: u64,
    /// The same image with the other colors, while the new one covers it.
    previous: Option<(ID2D1Bitmap, Reservation)>,
    /// It came to a place that was empty.
    appeared: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Rasters {
    /// New images appear little by little.
    fade: bool,
    items: HashMap<(Layer, usize), Raster>,
    clock: u64,
    /// Images that were missing in the last frame.
    missing: HashSet<(Layer, usize)>,
}

/// Size of the image of a whole page. Very large pages get a smaller one.
pub(super) fn page_raster(width: f32, height: f32) -> ((u32, u32), bool) {
    let pixels = (width * height).max(1.0);
    let whole = pixels <= WHOLE_PAGE_PIXELS && width.max(height) <= MAX_RASTER_SIDE;
    let scale = if whole {
        1.0
    } else {
        (BASE_PIXELS / pixels)
            .sqrt()
            .min(MAX_RASTER_SIDE / width.max(height))
            .min(1.0)
    };
    let side = |value: f32| (value * scale).round().max(1.0) as u32;
    ((side(width), side(height)), whole)
}

fn contains(outer: RasterRegion, inner: RasterRegion) -> bool {
    outer.0 <= inner.0
        && outer.1 <= inner.1
        && outer.0 + outer.2 >= inner.0 + inner.2
        && outer.1 + outer.3 >= inner.1 + inner.3
}

/// Visible part of a page in its own pixels, with some space around when `spare` is not zero.
pub(super) fn visible_region(page: PxRect, view: PxRect, spare: f32) -> Option<RasterRegion> {
    let left = page.left.max(view.left) - page.left;
    let top = page.top.max(view.top) - page.top;
    let right = page.right.min(view.right) - page.left;
    let bottom = page.bottom.min(view.bottom) - page.top;
    if right <= left || bottom <= top {
        return None;
    }
    let (x, y) = ((right - left) * spare, (bottom - top) * spare);
    let (width, height) = (page.right - page.left, page.bottom - page.top);
    let (left, top) = ((left - x).max(0.0).floor(), (top - y).max(0.0).floor());
    let (right, bottom) = (
        (right + x).min(width).ceil(),
        (bottom + y).min(height).ceil(),
    );
    Some((
        left as u32,
        top as u32,
        (right - left) as u32,
        (bottom - top) as u32,
    ))
}

impl Rasters {
    pub fn new(fade: bool) -> Self {
        Self {
            fade,
            ..Default::default()
        }
    }

    /// Images that only exist on the lost device have to be drawn again.
    pub fn device_lost(&mut self) {
        self.items.retain(|_, raster| {
            raster.bitmap = None;
            raster.previous = None;
            raster.pixels.is_some()
        });
    }

    pub fn has(&self, request: &RasterRequest) -> bool {
        self.items
            .get(&(Layer::of(request), request.page))
            .is_some_and(|raster| raster.request == *request)
    }

    /// There is some image of this page, even if a better one is on its way.
    pub fn any(&self, layer: Layer, page: usize, quarters: u16) -> bool {
        self.items
            .get(&(layer, page))
            .is_some_and(|raster| raster.request.quarters == quarters)
    }

    /// The image on screen already has this edit.
    pub fn is_fresh(&self, layer: Layer, page: usize, revision: u32) -> bool {
        self.items
            .get(&(layer, page))
            .is_some_and(|raster| raster.request.revision == revision)
    }

    /// How much of this image can be seen in this frame.
    pub fn opacity(&self, layer: Layer, page: usize, quarters: u16) -> f32 {
        self.items
            .get(&(layer, page))
            .filter(|raster| raster.request.quarters == quarters)
            .map_or(0.0, |raster| {
                raster.appeared.map_or(1.0, |start| {
                    (start.elapsed().as_secs_f32() / FADE_TIME.as_secs_f32()).min(1.0)
                })
            })
    }

    /// A detail that already covers this part, or the one to ask for.
    pub fn detail(
        &self,
        whole: RasterRequest,
        page: PxRect,
        view: PxRect,
    ) -> Option<RasterRequest> {
        let needed = visible_region(page, view, 0.0)?;
        if let Some(raster) = self.items.get(&(Layer::Detail, whole.page))
            && let Some(region) = raster.request.region
            && contains(region, needed)
            && raster.request
                == (RasterRequest {
                    region: Some(region),
                    ..whole
                })
        {
            return Some(raster.request);
        }
        let mut region = needed;
        for spare in [0.2, 0.08] {
            let wider = visible_region(page, view, spare)?;
            if wider.2 as f32 * wider.3 as f32 <= WHOLE_PAGE_PIXELS
                && wider.2.max(wider.3) as f32 <= MAX_RASTER_SIDE
            {
                region = wider;
                break;
            }
        }
        (region.2 as f32 * region.3 as f32 <= MAX_RASTER_PIXELS).then_some(RasterRequest {
            region: Some(region),
            ..whole
        })
    }

    pub fn insert(&mut self, request: RasterRequest, pixels: Pixels) -> Result<(), String> {
        let bytes = pixels.width as usize * pixels.height as usize * 4;
        if bytes == 0 || pixels.bgra.len() != bytes {
            return Err("PDFium devolvió una página con datos incompletos.".into());
        }
        self.clock += 1;
        let key = (Layer::of(&request), request.page);
        let previous = self
            .items
            .remove(&key)
            .filter(|old| {
                self.fade
                    && old.request.colors != request.colors
                    && RasterRequest {
                        colors: request.colors,
                        ..old.request
                    } == request
            })
            .and_then(|old| old.bitmap);
        let missing = self.missing.remove(&key) && self.fade;
        let appeared = (missing || previous.is_some()).then(Instant::now);
        self.items.insert(
            key,
            Raster {
                request,
                pixels: Some(pixels),
                bitmap: None,
                bytes,
                used: self.clock,
                previous,
                appeared,
            },
        );
        while self
            .items
            .values()
            .map(|raster| raster.bytes)
            .sum::<usize>()
            > CACHE_BYTES
            && self.items.len() > 1
        {
            self.evict(|_| true);
        }
        Ok(())
    }

    /// Forgets the image that has been unused for longest.
    fn evict(&mut self, filter: impl Fn(&Raster) -> bool) -> bool {
        let oldest = self
            .items
            .iter()
            .filter(|(_, raster)| raster.used < self.clock && filter(raster))
            .min_by_key(|(_, raster)| raster.used)
            .map(|(key, _)| *key);
        oldest.is_some_and(|key| self.items.remove(&key).is_some())
    }

    /// Images drawn from now on are in use until the next frame.
    pub fn begin_frame(&mut self) {
        self.missing.clear();
        self.clock += 1;
    }

    fn upload(&mut self, key: (Layer, usize), target: &ID2D1HwndRenderTarget) -> Option<()> {
        let bytes = self.items.get(&key)?.bytes;
        let on_card = |raster: &Raster| raster.bitmap.is_some();
        let used = |items: &HashMap<_, Raster>| {
            items
                .values()
                .filter(|raster| on_card(raster))
                .map(|raster| raster.bytes)
                .sum::<usize>()
        };
        while used(&self.items) + bytes > GPU_BYTES && self.evict(on_card) {}
        let memory = loop {
            match gpu_budget().reserve(bytes) {
                Ok(memory) => break memory,
                Err(_) if self.evict(on_card) => {}
                Err(_) => return None,
            }
        };
        let raster = self.items.get_mut(&key)?;
        let pixels = raster.pixels.as_ref()?;
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bitmap = unsafe {
            target.CreateBitmap(
                D2D_SIZE_U {
                    width: pixels.width,
                    height: pixels.height,
                },
                Some(pixels.bgra.as_ptr().cast()),
                pixels.width * 4,
                &properties,
            )
        }
        .ok()?;
        raster.bitmap = Some((bitmap, memory));
        // One copy is enough.
        raster.pixels = None;
        Some(())
    }

    /// Draws the newest image of this page over `area`, also while a better one is on its way.
    /// Returns how much of what is behind it cannot be seen.
    pub fn draw(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        layer: Layer,
        page: usize,
        area: PxRect,
        quarters: u16,
    ) -> f32 {
        let opacity = self.opacity(layer, page, quarters);
        let key = (layer, page);
        let clock = self.clock;
        let Some(raster) = self
            .items
            .get_mut(&key)
            .filter(|raster| raster.request.quarters == quarters)
        else {
            self.missing.insert(key);
            return 0.0;
        };
        raster.used = clock;
        if raster.bitmap.is_none() && self.upload(key, target).is_none() {
            return 0.0;
        }
        let Some(raster) = self.items.get_mut(&key) else {
            return 0.0;
        };
        if opacity >= 1.0 {
            raster.previous = None;
        }
        let Some((bitmap, _)) = &raster.bitmap else {
            return 0.0;
        };
        let size = raster.request.size;
        let (x, y) = (
            (area.right - area.left) / size.0 as f32,
            (area.bottom - area.top) / size.1 as f32,
        );
        let place = raster.request.region.map_or(area, |region| {
            PxRect::new(
                area.left + region.0 as f32 * x,
                area.top + region.1 as f32 * y,
                area.left + (region.0 + region.2) as f32 * x,
                area.top + (region.1 + region.3) as f32 * y,
            )
        });
        let exact = (x - 1.0).abs() < 1e-4 && (y - 1.0).abs() < 1e-4;
        let mode = if exact {
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        } else {
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
        };
        let place = place.as_d2d();
        unsafe {
            if let Some((previous, _)) = &raster.previous {
                target.DrawBitmap(previous, Some(&place), 1.0, mode, None);
            }
            target.DrawBitmap(bitmap, Some(&place), opacity, mode, None);
        }
        opacity
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::PageColors;

    fn request(page: usize, size: (u32, u32)) -> RasterRequest {
        RasterRequest {
            page,
            thumbnail: false,
            size,
            region: None,
            quarters: 0,
            colors: PageColors::Original,
            revision: 0,
        }
    }

    fn pixels(width: u32, height: u32) -> Pixels {
        Pixels {
            width,
            height,
            bgra: vec![0; width as usize * height as usize * 4],
        }
    }

    #[test]
    fn large_pages_are_drawn_by_parts() {
        assert_eq!(page_raster(800.0, 1000.0), ((800, 1000), true));
        let ((width, height), whole) = page_raster(8000.0, 11_000.0);
        assert!(!whole && width as f32 * height as f32 <= BASE_PIXELS * 1.01);
        let page = PxRect::new(-3000.0, -5000.0, 5000.0, 6000.0);
        let view = PxRect::new(0.0, 50.0, 1500.0, 950.0);
        assert_eq!(
            visible_region(page, view, 0.0),
            Some((3000, 5050, 1500, 900))
        );
        let mut cache = Rasters::default();
        let whole = request(4, (8000, 11_000));
        let detail = cache.detail(whole, page, view).unwrap();
        let region = detail.region.unwrap();
        assert!(contains(region, (3000, 5050, 1500, 900)));
        cache.insert(detail, pixels(region.2, region.3)).unwrap();
        // Small movements reuse it and large ones do not.
        let moved = |by: f32| PxRect::new(page.left, page.top + by, page.right, page.bottom + by);
        assert_eq!(cache.detail(whole, moved(-60.0), view), Some(detail));
        assert_ne!(cache.detail(whole, moved(-900.0), view), Some(detail));
        let zoomed = request(4, (8001, 11_000));
        assert_ne!(cache.detail(zoomed, page, view), Some(detail));
    }

    #[test]
    fn the_cache_forgets_the_oldest_pages() {
        let mut cache = Rasters::new(true);
        let size = (2000, 2000);
        for page in 0..10 {
            cache
                .insert(request(page, size), pixels(2000, 2000))
                .unwrap();
        }
        assert!(cache.has(&request(9, size)) && !cache.has(&request(0, size)));
        let kept = cache
            .items
            .values()
            .map(|raster| raster.bytes)
            .sum::<usize>();
        assert!(kept <= CACHE_BYTES);
        // Only what the reader was waiting for appears little by little.
        let key = (Layer::Page, 9);
        assert!(cache.items[&key].appeared.is_none());
        cache.missing.insert(key);
        cache.insert(request(9, size), pixels(2000, 2000)).unwrap();
        assert!(cache.items[&key].appeared.is_some() && cache.missing.is_empty());
        assert!(cache.insert(request(1, size), pixels(3, 0)).is_err());
        assert!(!cache.has(&RasterRequest {
            revision: 1,
            ..request(9, size)
        }));
    }
}

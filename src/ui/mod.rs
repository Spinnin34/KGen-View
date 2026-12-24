//! GPU-rendered application chrome. There are deliberately no Win32 `BUTTON`
//! children: the toolbar, status line and their interaction states share one
//! compact visual system and follow the same DPI scale as the image viewport.

pub mod color_text;
pub mod icons;
pub mod layout;
pub(crate) mod line_edit;
pub mod menu_bar;
pub(crate) mod music;
pub mod overlay;
pub mod pdf;
pub(crate) mod recording;
pub(crate) mod screenshot;
pub mod status;
pub mod theme;
pub mod toolbar;
pub mod video;

use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};

use self::{
    layout::{ChromeLayout, PxRect},
    menu_bar::MenuBarState,
    theme::Palette,
    toolbar::{ToolbarState, toolbar_items},
};

pub struct Chrome {
    pub menu: MenuBarState,
    pub toolbar: ToolbarState,
    pub beta_icons: bool,
    icon_atlas: Option<ID2D1Bitmap>,
    brushes: Option<ChromeBrushes>,
    fonts: Option<status::Fonts>,
}

#[derive(Clone)]
struct ChromeBrushes {
    dark: bool,
    chrome: ID2D1SolidColorBrush,
    raised: ID2D1SolidColorBrush,
    hover: ID2D1SolidColorBrush,
    divider: ID2D1SolidColorBrush,
    accent: ID2D1SolidColorBrush,
}

impl Chrome {
    pub fn new() -> Self {
        Self {
            menu: MenuBarState::default(),
            toolbar: ToolbarState::default(),
            beta_icons: false,
            icon_atlas: None,
            brushes: None,
            fonts: None,
        }
    }

    pub fn fonts(&mut self, scale: f32) -> Option<status::Fonts> {
        if self.fonts.as_ref().is_none_or(|fonts| fonts.scale != scale) {
            self.fonts = status::Fonts::new(scale).ok();
        }
        self.fonts.clone()
    }

    pub unsafe fn draw(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        layout: &ChromeLayout,
        palette: Palette,
        active_command: Option<usize>,
        language: crate::i18n::Language,
        dark: bool,
    ) {
        unsafe {
            self.draw_inner(
                target,
                layout,
                palette,
                active_command,
                language,
                dark,
                true,
            );
        }
    }

    pub unsafe fn draw_menu_only(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        layout: &ChromeLayout,
        palette: Palette,
        language: crate::i18n::Language,
        dark: bool,
    ) {
        unsafe {
            self.draw_inner(target, layout, palette, None, language, dark, false);
        }
    }

    unsafe fn draw_inner(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        layout: &ChromeLayout,
        palette: Palette,
        active_command: Option<usize>,
        language: crate::i18n::Language,
        dark: bool,
        include_toolbar: bool,
    ) {
        let size = icons::cell_size(layout.scale);
        if self
            .icon_atlas
            .as_ref()
            .is_none_or(|atlas| unsafe { atlas.GetPixelSize() }.height != size)
        {
            self.icon_atlas = unsafe { icons::create_atlas(size, target, self.beta_icons) }.ok();
        }
        let brushes = if self
            .brushes
            .as_ref()
            .is_some_and(|value| value.dark == dark)
        {
            self.brushes.as_ref().unwrap().clone()
        } else {
            let brush = |color| unsafe { target.CreateSolidColorBrush(&color, None) };
            let Ok(chrome) = brush(palette.chrome) else {
                return;
            };
            let Ok(raised) = brush(palette.raised) else {
                return;
            };
            let Ok(hover) = brush(palette.hover) else {
                return;
            };
            let Ok(divider) = brush(palette.divider) else {
                return;
            };
            let Ok(accent) = brush(palette.accent) else {
                return;
            };
            let brushes = ChromeBrushes {
                dark,
                chrome,
                raised,
                hover,
                divider,
                accent,
            };
            self.brushes = Some(brushes.clone());
            brushes
        };

        unsafe {
            if include_toolbar {
                target.FillRectangle(&layout.toolbar.as_d2d(), &brushes.chrome);
                target.FillRectangle(&layout.toolbar_bottom_rule.as_d2d(), &brushes.divider);
            }
            target.FillRectangle(&layout.menu.as_d2d(), &brushes.chrome);
            target.FillRectangle(&layout.status.as_d2d(), &brushes.chrome);
            target.FillRectangle(&layout.menu_bottom_rule.as_d2d(), &brushes.divider);
            target.FillRectangle(&layout.status_top_rule.as_d2d(), &brushes.divider);
        }

        for item in &layout.menu_items {
            let open = self.menu.open == Some(item.index);
            if open
                || self.menu.hovered == Some(item.index)
                || self.menu.pressed == Some(item.index)
            {
                unsafe {
                    target.FillRoundedRectangle(
                        &item.rect.inset(layout.scale).as_rounded(4.0 * layout.scale),
                        &brushes.hover,
                    )
                };
            }
            if open {
                let center = (item.rect.left + item.rect.right) / 2.0;
                let bottom = item.rect.bottom - layout.scale;
                let marker = PxRect::new(
                    center - 7.0 * layout.scale,
                    bottom - 2.0 * layout.scale,
                    center + 7.0 * layout.scale,
                    bottom,
                );
                unsafe {
                    target.FillRoundedRectangle(&marker.as_rounded(layout.scale), &brushes.accent)
                };
            }
        }

        unsafe {
            self.menu.draw_d2d(target, layout, language, dark);
        }

        if !include_toolbar {
            return;
        }

        let mut previous_group = None;
        for placed in layout.toolbar_items.iter() {
            let item = &toolbar_items()[placed.index];
            if previous_group != Some(item.group) {
                unsafe {
                    target.FillRoundedRectangle(&placed.group_rect.as_rounded(3.0), &brushes.raised)
                };
                previous_group = Some(item.group);
            }
            if self.toolbar.hovered == Some(item.command)
                || self.toolbar.pressed == Some(item.command)
            {
                unsafe {
                    target.FillRoundedRectangle(
                        &placed.rect.inset(2.0).as_rounded(3.0),
                        &brushes.hover,
                    )
                };
            }
            if active_command == Some(item.command) {
                let marker = PxRect::new(
                    placed.rect.left + 6.0,
                    placed.rect.bottom - 2.0,
                    placed.rect.right - 6.0,
                    placed.rect.bottom,
                );
                unsafe { target.FillRectangle(&marker.as_d2d(), &brushes.accent) };
            }
            if let Some(atlas) = &self.icon_atlas {
                unsafe { icons::draw(target, item.icon, placed.rect, atlas) };
            }
        }
    }

    pub fn reset_render_resources(&mut self) {
        self.icon_atlas = None;
        self.brushes = None;
        self.menu.reset_render_resources();
    }

    pub fn label_for_hover(&self, language: crate::i18n::Language) -> Option<&'static str> {
        let command = self.toolbar.hovered?;
        toolbar_items()
            .iter()
            .find(|item| item.command == command)
            .map(|item| crate::i18n::tr(language, item.text))
    }

    pub fn accent_brush(&self) -> Option<&ID2D1SolidColorBrush> {
        self.brushes.as_ref().map(|b| &b.accent)
    }
}

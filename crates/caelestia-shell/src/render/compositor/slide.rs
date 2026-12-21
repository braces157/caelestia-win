use super::{Capsule, GraphicsEngine, MonitorVisualTree};
use crate::render::{dashboard::Dashboard, draw::PanelHitRegion};
use caelestia_core::color::Rgba;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionStretch, CompositionSurfaceBrush, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::core::Result;
use windows_numerics::Vector2;
use windows_numerics::Vector3;

/// Pages live only for the current sequence of tab switches. The header
/// samples the selected page. Each body samples the portion below the header.
struct Page {
    body: SpriteVisual,
    brush: CompositionSurfaceBrush,
    hits: Vec<PanelHitRegion>,
}

pub(super) struct Slide {
    viewport: ContainerVisual,
    header: SpriteVisual,
    underline: Capsule,
    pages: [Option<Page>; 4],
}

impl Slide {
    pub(super) fn new(gfx: &GraphicsEngine, parent: &SpriteVisual, color: Rgba) -> Result<Self> {
        let c = &gfx.compositor;
        let viewport = c.CreateContainerVisual()?;
        let header = c.CreateSpriteVisual()?;
        viewport.Children()?.InsertAtTop(&header)?;
        let underline = Capsule::new(c, &viewport)?;
        underline
            .visual
            .SetBrush(&c.CreateColorBrushWithColor(Color {
                R: color.r,
                G: color.g,
                B: color.b,
                A: color.a,
            })?)?;
        parent.Children()?.InsertAtTop(&viewport)?;
        parent.SetClip(&c.CreateInsetClip()?)?;
        parent.SetBrush(None)?;
        Ok(Self {
            viewport,
            header,
            underline,
            pages: Default::default(),
        })
    }

    pub(super) fn position(&self, dy: f32) -> Result<()> {
        self.viewport.SetOffset(Vector3::new(0., dy, 0.))
    }

    pub(super) fn update(
        &mut self,
        gfx: &GraphicsEngine,
        dashboard: &Dashboard,
        hits: &mut Vec<PanelHitRegion>,
        mut paint: impl FnMut(
            &ID2D1DeviceContext,
            POINT,
            &Dashboard,
            &mut Vec<PanelHitRegion>,
        ) -> Result<()>,
    ) -> Result<()> {
        let (w, h) = dashboard.size();
        if !w.is_finite() || !h.is_finite() || w < 1.0 || h < 1.0 {
            return Ok(());
        }
        let split = dashboard.body_top();
        let selected = dashboard.tab() as usize;
        let frame = dashboard.frame();
        let c = &gfx.compositor;
        for (i, dx) in frame.left.iter().enumerate() {
            // A third click can put the destination beyond the current viewport.
            // Prepare it now so revealing its first pixel requires no new paint.
            if self.pages[i].is_none() && (dx.is_some() || i == selected) {
                let surface = gfx.gfx_device.CreateDrawingSurface2(
                    SizeInt32 {
                        Width: w as i32,
                        Height: h as i32,
                    },
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    DirectXAlphaMode::Premultiplied,
                )?;
                let mut regions = Vec::new();
                MonitorVisualTree::paint_surface(&surface, |dc, off| {
                    paint(dc, off, &dashboard.snapshot(i as u8), &mut regions)
                })?;
                regions.truncate(4);
                let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
                brush.SetStretch(CompositionStretch::None)?;
                brush.SetHorizontalAlignmentRatio(0.)?;
                brush.SetVerticalAlignmentRatio(0.)?;
                let body = c.CreateSpriteVisual()?;
                body.SetSize(Vector2::new(w, (h - split).max(1.0)))?;
                let body_brush = c.CreateSurfaceBrushWithSurface(&surface)?;
                body_brush.SetStretch(CompositionStretch::None)?;
                body_brush.SetHorizontalAlignmentRatio(0.)?;
                body_brush.SetVerticalAlignmentRatio(0.)?;
                body_brush.SetOffset(Vector2::new(0., -split))?;
                body.SetBrush(&body_brush)?;
                self.viewport.Children()?.InsertAtBottom(&body)?;
                self.pages[i] = Some(Page {
                    body,
                    brush,
                    hits: regions,
                });
            }
            if let Some(page) = &self.pages[i] {
                page.body.SetIsVisible(dx.is_some())?;
                if let Some(dx) = dx {
                    page.body.SetOffset(Vector3::new(*dx, split, 0.))?;
                }
                if i == selected {
                    hits.clone_from(&page.hits);
                    self.header.SetSize(Vector2::new(w, split))?;
                    self.header.SetBrush(&page.brush)?;
                }
            }
        }
        let r = dashboard.underline();
        self.underline.visual.SetSize(Vector2::new(w, split))?;
        self.underline.reveal(r)
    }
}

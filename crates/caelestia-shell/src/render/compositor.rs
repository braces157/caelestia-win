//! Windows.UI.Composition + Direct3D 11 + Direct2D 1.1 compositor engine.
//!
//! Uses the Phase-0-verified pipeline:
//! - `CreateHostBackdropBrush` + `CLSID_D2D1GaussianBlur` (`IGraphicsEffectD2D1Interop`)
//!   + `ACCENT_ENABLE_HOSTBACKDROP(5)` + `CompositionGeometricClip` (`IGeometrySource2DInterop`)
//! - Zero full-screen offscreen surfaces: UI content is drawn ONLY into tight
//!   `bar_surface` (`bar_w x H`) and a reusable, grow-on-demand `panel_surface`.

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;

use windows::core::{implement, s, w, GUID, HSTRING, Interface, Result, HRESULT, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
};
use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl, SizeInt32};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionDrawingSurface, CompositionEffectBrush,
    CompositionEffectSourceParameter, CompositionGraphicsDevice,
    CompositionPath, CompositionPathGeometry, CompositionStretch, CompositionSurfaceBrush,
    Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FILL_MODE_ALTERNATE, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1Geometry, ID2D1PathGeometry, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_DEBUG_LEVEL_NONE,
    D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGeometrySource2DInterop, IGeometrySource2DInterop_Impl, IGraphicsEffectD2D1Interop,
    IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
    GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
};
use windows_numerics::Vector2;

use caelestia_core::color::Rgba;
use caelestia_core::geometry::{build_frame_path, FrameGeometrySpec, PathCmd, RectF};

// ============================================================================
// WinRT Interop COM implementations
// ============================================================================

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct GaussianBlurEffect {
    name: RefCell<HSTRING>,
    sigma: f32,
    source: IGraphicsEffectSource,
}

impl GaussianBlurEffect {
    fn new(sigma: f32) -> Result<Self> {
        let param = CompositionEffectSourceParameter::Create(&HSTRING::from("backdrop"))?;
        Ok(Self {
            name: RefCell::new(HSTRING::from("CaelestiaBlur")),
            sigma,
            source: param.cast()?,
        })
    }
}

impl IGraphicsEffect_Impl for GaussianBlurEffect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.borrow().clone())
    }
    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self.name.borrow_mut() = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for GaussianBlurEffect_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for GaussianBlurEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if unsafe { name.to_string()? } == "BlurAmount" {
            unsafe {
                *index = D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32;
                *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
            }
            Ok(())
        } else {
            Err(HRESULT(0x8007_0057u32 as i32).into())
        }
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        let val = match index {
            0 => PropertyValue::CreateSingle(self.sigma)?,
            1 => PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?,
            2 => PropertyValue::CreateUInt32(1u32)?, // D2D1_BORDER_MODE_HARD
            _ => return Err(HRESULT(0x8007_0057u32 as i32).into()),
        };
        val.cast()
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(HRESULT(0x8007_0057u32 as i32).into())
        }
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct D2DGeometrySource {
    geometry: ID2D1Geometry,
}

impl IGeometrySource2D_Impl for D2DGeometrySource_Impl {}

impl IGeometrySource2DInterop_Impl for D2DGeometrySource_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.geometry.clone())
    }

    fn TryGetGeometryUsingFactory(
        &self,
        _factory: windows_core::Ref<'_, windows::Win32::Graphics::Direct2D::ID2D1Factory>,
    ) -> Result<ID2D1Geometry> {
        Ok(self.geometry.clone())
    }
}

// ============================================================================
// Windows 11 DWM HostBackdrop policy enablement (Phase 0 discovery!)
// ============================================================================

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

pub fn enable_host_backdrop(hwnd: HWND) -> bool {
    unsafe {
        if let Ok(dll) = LoadLibraryW(w!("user32.dll")) {
            if let Some(p) = GetProcAddress(dll, s!("SetWindowCompositionAttribute")) {
                let func: extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32 =
                    std::mem::transmute(p);
                let mut policy = AccentPolicy {
                    accent_state: 5, // ACCENT_ENABLE_HOSTBACKDROP
                    accent_flags: 0,
                    gradient_color: 0,
                    animation_id: 0,
                };
                let mut data = WindowCompositionAttribData {
                    attrib: 19, // WCA_ACCENT_POLICY
                    pv_data: &mut policy as *mut _ as *mut c_void,
                    cb_data: size_of::<AccentPolicy>(),
                };
                return func(hwnd, &mut data) != 0;
            }
        }
    }
    false
}

// ============================================================================
// Shared Graphics Engine & Per-Monitor Composition Tree
// ============================================================================

pub struct GraphicsEngine {
    pub d3d_device: ID3D11Device,
    pub d2d_factory: ID2D1Factory1,
    pub _d2d_device: ID2D1Device,
    pub compositor: Compositor,
    pub gfx_device: CompositionGraphicsDevice,
}

impl GraphicsEngine {
    pub fn new() -> Result<Self> {
        let mut d3d_device: Option<ID3D11Device> = None;
        let feature_levels = [D3D_FEATURE_LEVEL_11_0];
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )?;
        }
        let d3d_device = d3d_device.unwrap();
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        let d2d_factory: ID2D1Factory1 = unsafe {
            D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS { debugLevel: D2D1_DEBUG_LEVEL_NONE }),
            )?
        };
        let d2d_device: ID2D1Device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };

        let compositor = Compositor::new()?;
        let interop: ICompositorInterop = compositor.cast()?;
        let gfx_device = unsafe { interop.CreateGraphicsDevice(&d2d_device)? };

        Ok(Self {
            d3d_device,
            d2d_factory,
            _d2d_device: d2d_device,
            compositor,
            gfx_device,
        })
    }

    pub fn adapter_name(&self) -> String {
        unsafe {
            if let Ok(dxgi_dev) = self.d3d_device.cast::<IDXGIDevice>() {
                if let Ok(adapter) = dxgi_dev.GetAdapter() {
                    if let Ok(desc) = adapter.GetDesc() {
                        let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
                        return String::from_utf16_lossy(&desc.Description[..end]).trim().to_string();
                    }
                }
            }
        }
        "Hardware GPU".into()
    }

    pub fn trim_gpu(&self) {
        if let Ok(dxgi3) = self.d3d_device.cast::<windows::Win32::Graphics::Dxgi::IDXGIDevice3>() {
            unsafe {
                dxgi3.Trim();
            }
        }
    }

    pub fn is_device_lost(&self) -> bool {
        let hr = unsafe { self.d3d_device.GetDeviceRemovedReason() };
        hr.is_err()
    }

    pub fn build_d2d_path(&self, spec: &FrameGeometrySpec) -> Result<ID2D1PathGeometry> {
        let cmds = build_frame_path(spec);
        let path = unsafe { self.d2d_factory.CreatePathGeometry()? };
        let sink = unsafe { path.Open()? };
        unsafe {
            sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);
            for cmd in cmds {
                match cmd {
                    PathCmd::BeginOuter(p) | PathCmd::BeginCutout(p) => {
                        sink.BeginFigure(Vector2::new(p.x, p.y), D2D1_FIGURE_BEGIN_FILLED);
                    }
                    PathCmd::LineTo(p) => {
                        sink.AddLine(Vector2::new(p.x, p.y));
                    }
                    PathCmd::ArcTo { end, radius, clockwise } => {
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: Vector2::new(end.x, end.y),
                            size: D2D_SIZE_F { width: radius, height: radius },
                            rotationAngle: 0.0,
                            sweepDirection: if clockwise {
                                D2D1_SWEEP_DIRECTION_CLOCKWISE
                            } else {
                                D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                            },
                            arcSize: D2D1_ARC_SIZE_SMALL,
                        });
                    }
                    PathCmd::EndClosed => {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                }
            }
            sink.Close()?;
        }
        Ok(path.into())
    }
}

pub fn is_device_lost_err(err: &windows::core::Error) -> bool {
    let code = err.code();
    code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET
}

/// Per-monitor Windows.UI.Composition visual tree:
/// `root` ->
///   1. `clipped_backdrop` (clipped by `CompositionGeometricClip` to exact Caelestia frame+concave panels)
///      -> `blur_visual` (`HostBackdropBrush` + `CLSID_D2D1GaussianBlur`)
///      -> `tint_visual` (`CompositionColorBrush` dark surface tint)
///   2. `bar_visual` (tight `bar_w x H` Direct2D `CompositionDrawingSurface` — < 0.8 MB!)
///   3. `panel_visual` (hidden when closed, with its backing surface retained)
pub struct MonitorVisualTree {
    _target: DesktopWindowTarget,
    pub root: ContainerVisual,
    _clipped_backdrop: ContainerVisual,
    frame_path: CompositionPathGeometry,
    panel_brush: CompositionSurfaceBrush,
    _blur_visual: SpriteVisual,
    _blur_brush: CompositionEffectBrush,
    _tint_visual: SpriteVisual,
    pub tint_brush: CompositionColorBrush,
    pub bar_visual: SpriteVisual,
    pub bar_surface: CompositionDrawingSurface,
    pub bar_size: (i32, i32),
    pub panel_visual: SpriteVisual,
    pub panel_surface: CompositionDrawingSurface,
    pub panel_size: (i32, i32),
    panel_initialized: bool,
}

impl MonitorVisualTree {
    pub fn new(
        gfx: &GraphicsEngine,
        visual_hwnd: HWND,
        mon_w: i32,
        mon_h: i32,
        bar_w: i32,
        blur_sigma_px: f32,
        tint: Rgba,
        initial_spec: &FrameGeometrySpec,
    ) -> Result<Self> {
        enable_host_backdrop(visual_hwnd);

        let desktop_interop: ICompositorDesktopInterop = gfx.compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(visual_hwnd, true)? };

        let root = gfx.compositor.CreateContainerVisual()?;
        root.SetSize(Vector2::new(mon_w as f32, mon_h as f32))?;
        target.SetRoot(&root)?;

        // Clipped backdrop group (blur + tint)
        let d2d_path = gfx.build_d2d_path(initial_spec)?;
        let geom_src: IGeometrySource2D = D2DGeometrySource { geometry: d2d_path.cast()? }.into();
        let comp_path = CompositionPath::Create(&geom_src)?;
        let path_geom: CompositionPathGeometry = gfx.compositor.CreatePathGeometryWithPath(&comp_path)?;
        let clip = gfx.compositor.CreateGeometricClipWithGeometry(&path_geom)?;

        let clipped_backdrop = gfx.compositor.CreateContainerVisual()?;
        clipped_backdrop.SetSize(Vector2::new(mon_w as f32, mon_h as f32))?;
        clipped_backdrop.SetClip(&clip)?;

        let blur_fx: IGraphicsEffect = GaussianBlurEffect::new(blur_sigma_px)?.into();
        let factory = gfx.compositor.CreateEffectFactory(&blur_fx)?;
        let blur_brush = factory.CreateBrush()?;
        let host_backdrop = gfx.compositor.CreateHostBackdropBrush()?;
        blur_brush.SetSourceParameter(&HSTRING::from("backdrop"), &host_backdrop)?;

        let blur_visual = gfx.compositor.CreateSpriteVisual()?;
        blur_visual.SetSize(Vector2::new(mon_w as f32, mon_h as f32))?;
        blur_visual.SetBrush(&blur_brush)?;

        let tint_brush = gfx.compositor.CreateColorBrushWithColor(Color {
            A: tint.a,
            R: tint.r,
            G: tint.g,
            B: tint.b,
        })?;
        let tint_visual = gfx.compositor.CreateSpriteVisual()?;
        tint_visual.SetSize(Vector2::new(mon_w as f32, mon_h as f32))?;
        tint_visual.SetBrush(&tint_brush)?;

        clipped_backdrop.Children()?.InsertAtTop(&blur_visual)?;
        clipped_backdrop.Children()?.InsertAtTop(&tint_visual)?;
        root.Children()?.InsertAtTop(&clipped_backdrop)?;

        // Tight left-bar surface (bar_w x mon_h ONLY!)
        let bw = bar_w.max(1);
        let bh = mon_h.max(1);
        let bar_surface = gfx.gfx_device.CreateDrawingSurface2(
            SizeInt32 { Width: bw, Height: bh },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let bar_brush: CompositionSurfaceBrush = gfx.compositor.CreateSurfaceBrushWithSurface(&bar_surface)?;
        bar_brush.SetStretch(CompositionStretch::None)?;
        bar_brush.SetHorizontalAlignmentRatio(0.0)?;
        bar_brush.SetVerticalAlignmentRatio(0.0)?;
        let bar_visual = gfx.compositor.CreateSpriteVisual()?;
        bar_visual.SetSize(Vector2::new(bw as f32, bh as f32))?;
        bar_visual.SetBrush(&bar_brush)?;
        root.Children()?.InsertAtTop(&bar_visual)?;

        // Tight on-demand active-panel surface (1x1 = 4 bytes when all panels are closed!)
        let panel_surface = gfx.gfx_device.CreateDrawingSurface2(
            SizeInt32 { Width: 1, Height: 1 },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let panel_brush: CompositionSurfaceBrush = gfx.compositor.CreateSurfaceBrushWithSurface(&panel_surface)?;
        panel_brush.SetStretch(CompositionStretch::None)?;
        panel_brush.SetHorizontalAlignmentRatio(0.0)?;
        panel_brush.SetVerticalAlignmentRatio(0.0)?;
        let panel_visual = gfx.compositor.CreateSpriteVisual()?;
        panel_visual.SetSize(Vector2::new(1.0, 1.0))?;
        panel_visual.SetBrush(&panel_brush)?;
        panel_visual.SetIsVisible(false)?;
        root.Children()?.InsertAtTop(&panel_visual)?;

        Ok(Self {
            _target: target,
            root,
            _clipped_backdrop: clipped_backdrop,
            frame_path: path_geom,
            panel_brush,
            _blur_visual: blur_visual,
            _blur_brush: blur_brush,
            _tint_visual: tint_visual,
            tint_brush,
            bar_visual,
            bar_surface,
            bar_size: (bw, bh),
            panel_visual,
            panel_surface,
            panel_size: (1, 1),
            panel_initialized: false,
        })
    }

    pub fn update_clip(&self, gfx: &GraphicsEngine, spec: &FrameGeometrySpec) -> Result<()> {
        let d2d_path = gfx.build_d2d_path(spec)?;
        let geom_src: IGeometrySource2D = D2DGeometrySource { geometry: d2d_path.cast()? }.into();
        let comp_path = CompositionPath::Create(&geom_src)?;
        self.frame_path.SetPath(&comp_path)?;
        Ok(())
    }

    pub fn set_tint(&self, tint: Rgba) -> Result<()> {
        self.tint_brush.SetColor(Color { A: tint.a, R: tint.r, G: tint.g, B: tint.b })
    }

    pub fn set_visible(&self, visible: bool) -> Result<()> {
        self.root.SetIsVisible(visible)
    }

    pub fn ensure_bar_size(&mut self, w: i32, h: i32) -> Result<()> {
        let w = w.max(1);
        let h = h.max(1);
        if self.bar_size != (w, h) {
            self.bar_surface.Resize(SizeInt32 { Width: w, Height: h })?;
            self.bar_visual.SetSize(Vector2::new(w as f32, h as f32))?;
            self.bar_size = (w, h);
        }
        Ok(())
    }

    pub fn draw_bar_with<F>(&self, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT) -> Result<()>,
    {
        let interop: ICompositionDrawingSurfaceInterop = self.bar_surface.cast()?;
        let mut offset = POINT::default();
        let res = {
            let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
            f(&dc, offset)
            // `dc` MUST be dropped BEFORE `interop.EndDraw()`!
        };
        unsafe { interop.EndDraw()? };
        res
    }

    /// Grow only when a panel exceeds the existing surface.
    fn reserve_panel(&mut self, (tw, th): (f32, f32)) -> Result<()> {
        let aligned = |size: f32| (size.ceil() as i32 + 63) / 64 * 64;
        let size = (aligned(tw).max(self.panel_size.0), aligned(th).max(self.panel_size.1));
        if size != self.panel_size {
            self.panel_surface.Resize(SizeInt32 { Width: size.0, Height: size.1 })?;
            self.panel_size = size;
            self.panel_initialized = false;
        }
        Ok(())
    }

    pub fn set_panel_bounds(
        &mut self,
        reveal_rect: Option<RectF>,
        target_size: Option<(f32, f32)>,
        opacity: f32,
        slide_progress: f32,
        slide_from_right: bool,
        slide_from_top: bool,
    ) -> Result<()> {
        match (reveal_rect, target_size) {
            (Some(r), Some((tw, th))) if r.w >= 1.0 && r.h >= 1.0 => {
                self.reserve_panel((tw, th))?;
                // Subpixel-accurate glide in lockstep with the geometric clip + smooth opacity fade!
                // Using `slide_progress` (not `clip_w - tw`) ensures morphing width between two
                // already-open popouts keeps the left edge cleanly anchored with ZERO text chopping!
                let clip_w = r.w.min(tw).max(1.0);
                let clip_h = r.h.min(th).max(1.0);
                let sp = slide_progress.clamp(0.0, 1.0);
                self.panel_visual.SetSize(Vector2::new(clip_w, clip_h))?;
                self.panel_visual.SetOffset(windows_numerics::Vector3::new(r.x, r.y, 0.0))?;
                self.panel_visual.SetOpacity(opacity.clamp(0.0, 1.0))?;
                let dx = if slide_from_right || slide_from_top { 0.0 } else { tw * (sp - 1.0) };
                let dy = if slide_from_top { th * (sp - 1.0) } else { 0.0 };
                self.panel_brush.SetOffset(Vector2::new(dx, dy))?;
                self.panel_visual.SetIsVisible(true)?;
            }
            _ => {
                self.panel_visual.SetIsVisible(false)?;
            }
        }
        Ok(())
    }

    pub(super) fn panel_update_rect(&self, (tw, th): (f32, f32), left: i32) -> Option<RECT> {
        // Initialize the whole surface on creation/resize. Later, repaint the
        // full target (including unrevealed content), plus a filtering margin.
        // A small popout can share a much larger previous dashboard allocation.
        let (w, h) = self.panel_size;
        let right = (tw.ceil() as i32 + 2).min(w);
        let bottom = (th.ceil() as i32 + 2).min(h);
        let left = if left > 0 && left < right { left } else { 0 };
        (self.panel_initialized && (left > 0 || right < w || bottom < h))
            .then_some(RECT { left, top: 0, right, bottom })
    }

    pub fn draw_panel_from<F>(&mut self, target_size: (f32, f32), left: i32, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT, i32) -> Result<()>,
    {
        let interop: ICompositionDrawingSurfaceInterop = self.panel_surface.cast()?;
        let update = self.panel_update_rect(target_size, left);
        let origin = update.map_or(0, |rect| rect.left);
        let mut offset = POINT::default();
        let res = {
            let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(update.as_ref().map(std::ptr::from_ref), &mut offset)? };
            // BeginDraw returns the atlas position of the update rectangle.
            // All panel painters use coordinates relative to the entire panel.
            offset.x -= origin;
            // Submit the completed batch here. Deferring it to the composition
            // dispatcher can stall the next animation frame on a visible surface.
            // Always release the context and pair BeginDraw with EndDraw on error.
            f(&dc, offset, origin).and_then(|()| unsafe { dc.Flush(None, None) })
        };
        self.panel_initialized = false;
        unsafe { interop.EndDraw()? };
        self.panel_initialized = res.is_ok();
        res
    }
}

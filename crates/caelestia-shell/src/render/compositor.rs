//! Windows.UI.Composition + Direct3D 11 + Direct2D 1.1 compositor engine.
//!
//! Edge strips, corners and the active panel have bounded glass effects.
//! The bar, workspace ink and live panel use retained Direct2D surfaces.
//! Page snapshots are owned by the current dashboard transition.

mod slide;

use super::dashboard::Dashboard;
use super::draw::{BarLayers, PanelHitRegion};
use super::fonts::FontEngine;
use caelestia_core::anim::{TimedAnim, WorkspaceTrailAnim};
use windows::UI::Composition::CompositionRoundedRectangleGeometry;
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
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, POINT, RECT};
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
    controller: windows::UI::Composition::Core::CompositorController,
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

        let controller = windows::UI::Composition::Core::CompositorController::new()?;
        let compositor = controller.Compositor()?;
        let interop: ICompositorInterop = compositor.cast()?;
        let gfx_device = unsafe { interop.CreateGraphicsDevice(&d2d_device)? };

        Ok(Self {
            d3d_device,
            d2d_factory,
            _d2d_device: d2d_device,
            compositor,
            controller,
            gfx_device,
        })
    }

    pub fn commit(&self) -> Result<()> {
        self.controller.Commit()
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
    code == DXGI_ERROR_DEVICE_REMOVED
        || code == DXGI_ERROR_DEVICE_RESET
        || code == D2DERR_RECREATE_TARGET
}

struct Capsule {
    visual: SpriteVisual,
    clip: CompositionRoundedRectangleGeometry,
}

impl Capsule {
    fn new(compositor: &Compositor, root: &ContainerVisual) -> Result<Self> {
        let visual = compositor.CreateSpriteVisual()?;
        let clip = compositor.CreateRoundedRectangleGeometry()?;
        visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;
        visual.SetIsVisible(false)?;
        root.Children()?.InsertAtTop(&visual)?;
        Ok(Self { visual, clip })
    }

    fn reveal(&self, r: RectF) -> Result<()> {
        let radius = r.w.min(r.h) * 0.5;
        self.clip.SetOffset(Vector2::new(r.x, r.y))?;
        self.clip.SetSize(Vector2::new(r.w, r.h))?;
        self.clip.SetCornerRadius(Vector2::new(radius, radius))?;
        self.visual.SetIsVisible(true)
    }
}

/// Crop in geometry space before handing the path to Windows. Otherwise
/// a single moving corner can invalidate a mask the size of the monitor.
fn local_path(gfx: &GraphicsEngine, frame: &ID2D1PathGeometry, r: RectF) -> Result<CompositionPath> {
    use windows::Win32::Graphics::Direct2D::{Common::D2D_RECT_F, D2D1_COMBINE_MODE_INTERSECT};
    let path = unsafe {
        let bounds = gfx.d2d_factory.CreateRectangleGeometry(&D2D_RECT_F {
            left: 0., top: 0., right: r.w, bottom: r.h,
        })?;
        let path = gfx.d2d_factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let shift = windows_numerics::Matrix3x2::translation(-r.x, -r.y);
        bounds.CombineWithGeometry(frame, D2D1_COMBINE_MODE_INTERSECT, Some(&shift), 0.1, &sink)?;
        sink.Close()?;
        path
    };
    let src: IGeometrySource2D = D2DGeometrySource { geometry: path.cast()? }.into();
    CompositionPath::Create(&src)
}

struct Glass {
    group: ContainerVisual,
    blur: SpriteVisual,
    tint: SpriteVisual,
}

impl Glass {
    fn new(gfx: &GraphicsEngine, root: &ContainerVisual, blur_brush: &CompositionEffectBrush,
           tint_brush: &CompositionColorBrush, path: Option<&CompositionPathGeometry>) -> Result<Self> {
        let c = &gfx.compositor;
        let group = c.CreateContainerVisual()?;
        if let Some(path) = path {
            group.SetClip(&c.CreateGeometricClipWithGeometry(path)?)?;
        }
        let blur = c.CreateSpriteVisual()?;
        blur.SetBrush(blur_brush)?;
        let tint = c.CreateSpriteVisual()?;
        tint.SetBrush(tint_brush)?;
        group.Children()?.InsertAtTop(&blur)?;
        group.Children()?.InsertAtTop(&tint)?;
        root.Children()?.InsertAtTop(&group)?;
        Ok(Self { group, blur, tint })
    }

    fn place(&self, r: RectF) -> Result<()> {
        let size = Vector2::new(r.w, r.h);
        self.group.SetOffset(windows_numerics::Vector3::new(r.x, r.y, 0.))?;
        self.group.SetSize(size)?;
        self.blur.SetSize(size)?;
        self.tint.SetSize(size)?;
        self.group.SetIsVisible(true)
    }
}

pub struct MonitorVisualTree {
    _target: DesktopWindowTarget,
    pub root: ContainerVisual,
    panel_glass: Glass,
    frame_path: CompositionPathGeometry,
    panel_brush: CompositionSurfaceBrush,
    pub tint_brush: CompositionColorBrush,
    pub bar_visual: SpriteVisual,
    pub bar_surface: CompositionDrawingSurface,
    pub bar_size: (i32, i32),
    layers: BarLayers,
    indicator: Capsule,
    indicator_target: Option<RectF>,
    ink_surface: CompositionDrawingSurface,
    highlights: Vec<(Capsule, CompositionColorBrush)>,
    pub panel_visual: SpriteVisual,
    pub panel_surface: CompositionDrawingSurface,
    pub panel_size: (i32, i32),
    panel_initialized: bool,
    slide: Option<slide::Slide>,
    tray_highlight: Capsule,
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

        // Reuse the same effect and tint for every section of glass.
        let d2d_path = gfx.build_d2d_path(initial_spec)?;
        let blur_fx: IGraphicsEffect = GaussianBlurEffect::new(blur_sigma_px)?.into();
        let factory = gfx.compositor.CreateEffectFactory(&blur_fx)?;
        let blur_brush = factory.CreateBrush()?;
        let host_backdrop = gfx.compositor.CreateHostBackdropBrush()?;
        blur_brush.SetSourceParameter(&HSTRING::from("backdrop"), &host_backdrop)?;

        let tint_brush = gfx.compositor.CreateColorBrushWithColor(Color {
            A: tint.a, R: tint.r, G: tint.g, B: tint.b,
        })?;
        let inner = initial_spec.inner_rect();
        let top = initial_spec.border_t;
        let (w, h) = (mon_w as f32, mon_h as f32);
        // Rectangular edges need no mask. Only the four small corner tiles
        // and the moving panel need a geometric clip.
        for r in [
            RectF::new(0., 0., inner.x, h),
            RectF::new(inner.right(), 0., top, h),
            RectF::new(inner.x, 0., inner.w, top),
            RectF::new(inner.x, h - top, inner.w, top),
        ] {
            if r.w > 0. && r.h > 0. {
                Glass::new(gfx, &root, &blur_brush, &tint_brush, None)?.place(r)?;
            }
        }
        let edge = initial_spec.inner_r.ceil().min(inner.w * 0.5).min(inner.h * 0.5);
        if edge > 0. {
            for x in [inner.x, w - top - edge] {
                for y in [inner.y, h - top - edge] {
                    let r = RectF::new(x, y, edge, edge);
                    let path = gfx.compositor.CreatePathGeometryWithPath(&local_path(gfx, &d2d_path, r)?)?;
                    Glass::new(gfx, &root, &blur_brush, &tint_brush, Some(&path))?.place(r)?;
                }
            }
        }
        let frame_path = gfx.compositor.CreatePathGeometry()?;
        let panel_glass = Glass::new(gfx, &root, &blur_brush, &tint_brush, Some(&frame_path))?;
        panel_glass.group.SetIsVisible(false)?;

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

        let indicator = Capsule::new(&gfx.compositor, &root)?;
        let ink_surface = gfx.gfx_device.CreateDrawingSurface2(
            SizeInt32 { Width: bw, Height: bh },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        indicator.visual.SetSize(Vector2::new(bw as f32, bh as f32))?;
        indicator.visual.SetBrush(&gfx.compositor.CreateSurfaceBrushWithSurface(&ink_surface)?)?;

        // Allocate on first use and retain the largest panel while hidden.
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
        let tray_highlight = Capsule::new(&gfx.compositor, &root)?;

        Ok(Self {
            _target: target,
            root,
            panel_glass,
            frame_path,
            panel_brush,
            tint_brush,
            bar_visual,
            bar_surface,
            bar_size: (bw, bh),
            layers: BarLayers::default(),
            indicator,
            indicator_target: None,
            ink_surface,
            highlights: Vec::new(),
            panel_visual,
            panel_surface,
            panel_size: (1, 1),
            panel_initialized: false,
            slide: None,
            tray_highlight,
        })
    }

    pub fn update_clip(&self, gfx: &GraphicsEngine, spec: &FrameGeometrySpec) -> Result<()> {
        let inner = spec.inner_rect();
        let f = spec.fillet_r;
        let top = spec.top_dashboard;
        let left = spec.left_popout;
        let right = spec.right_panel;
        let r = if top.depth > 0. {
            RectF::new(top.span_start - f, inner.y, top.span_end - top.span_start + 2. * f, top.depth)
        } else if left.depth > 0. {
            RectF::new(inner.x, left.span_start - f, left.depth, left.span_end - left.span_start + 2. * f)
        } else if right.depth > 0. {
            RectF::new(inner.right() - right.depth, right.span_start - f, right.depth, right.span_end - right.span_start + 2. * f)
        } else {
            return self.panel_glass.group.SetIsVisible(false);
        };
        let x = r.x.floor().max(inner.x);
        let y = r.y.floor().max(inner.y);
        let w = r.right().ceil().min(inner.right()) - x;
        let h = r.bottom().ceil().min(inner.bottom()) - y;
        if w < 1. || h < 1. {
            return self.panel_glass.group.SetIsVisible(false);
        }
        let bounds = RectF::new(x, y, w, h);
        let frame = gfx.build_d2d_path(spec)?;
        self.frame_path.SetPath(&local_path(gfx, &frame, bounds)?)?;
        self.panel_glass.place(bounds)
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
            self.ink_surface.Resize(SizeInt32 { Width: w, Height: h })?;
            self.indicator.visual.SetSize(Vector2::new(w as f32, h as f32))?;
            self.layers.workspace = None;
            self.indicator_target = None;
            for (highlight, _) in &self.highlights {
                highlight.visual.SetSize(self.bar_visual.Size()?)?;
            }
            self.bar_size = (w, h);
        }
        Ok(())
    }

    pub fn draw_bar_with<F>(&mut self, fonts: &FontEngine, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT, &mut BarLayers) -> Result<()>,
    {
        let mut layers = BarLayers::default();
        Self::paint_surface(&self.bar_surface, |dc, off| f(dc, off, &mut layers))?;
        if layers.workspace != self.layers.workspace {
            if let Some(ink) = &layers.workspace {
                Self::paint_surface(&self.ink_surface, |dc, off| ink.paint(dc, off, fonts))?;
            } else {
                self.indicator.visual.SetIsVisible(false)?;
                self.indicator_target = None;
            }
        }
        self.layers = layers;
        Ok(())
    }

    // Motion-only frames update retained shapes. They never submit a D2D
    // surface or re-upload the tray, title or app icons.
    pub fn move_bar(&mut self, gfx: &GraphicsEngine, trail: &WorkspaceTrailAnim, feedback: &[TimedAnim]) -> Result<()> {
        if let Some(ink) = &self.layers.workspace {
            let r = ink.bounds;
            let min = 16. * ink.scale;
            let rect = |motion: &WorkspaceTrailAnim| {
                let top = motion.start.value.clamp(0., r.h - min);
                let bottom = motion.end.value.clamp(top + min, r.h.max(top + min));
                RectF::new(r.x, r.y + top, r.w, bottom - top)
            };
            let mut settled = *trail;
            settled.step(1.);
            let target = rect(&settled);
            if self.indicator_target != Some(target) {
                self.indicator.reveal(rect(trail))?;
                let radius = r.w * 0.5;
                self.indicator.clip.SetCornerRadius(Vector2::new(radius, radius))?;
                if trail.is_active() {
                    // Schedule both edges in one composition batch. DWM can
                    // interpolate them even while the UI thread is painting a panel.
                    let c = &gfx.compositor;
                    let offset = c.CreateVector2KeyFrameAnimation()?;
                    let size = c.CreateVector2KeyFrameAnimation()?;
                    let linear = c.CreateLinearEasingFunction()?;
                    let duration = [trail.start, trail.end].iter().filter(|a| a.active)
                        .map(|a| a.duration - a.elapsed).fold(0.001_f32, f32::max);
                    let time = windows::Foundation::TimeSpan { Duration: (duration * 10_000_000.) as i64 };
                    offset.SetDuration(time)?;
                    size.SetDuration(time)?;
                    // Subdivide at 240 Hz to preserve the two independent easings.
                    let samples = (duration * 240.).ceil() as u32;
                    for i in 0..=samples {
                        let t = i as f32 / samples as f32;
                        let mut sample = *trail;
                        sample.step(t * duration);
                        let p = rect(&sample);
                        offset.InsertKeyFrameWithEasingFunction(t, Vector2::new(p.x, p.y), &linear)?;
                        size.InsertKeyFrameWithEasingFunction(t, Vector2::new(p.w, p.h), &linear)?;
                    }
                    self.indicator.clip.StartAnimation(&HSTRING::from("Offset"), &offset)?;
                    self.indicator.clip.StartAnimation(&HSTRING::from("Size"), &size)?;
                }
                self.indicator_target = Some(target);
            }
        }
        let mut used = 0;
        for (&(r, color), a) in self.layers.highlights.iter().zip(feedback) {
            let t = a.value;
            if t <= 0.001 { continue; }
            if self.highlights.len() == used {
                let highlight = Capsule::new(&gfx.compositor, &self.root)?;
                let brush = gfx.compositor.CreateColorBrush()?;
                highlight.visual.SetBrush(&brush)?;
                highlight.visual.SetSize(self.bar_visual.Size()?)?;
                self.highlights.push((highlight, brush));
            }
            let (highlight, brush) = &self.highlights[used];
            let inset = 0.1 * r.w.min(r.h) * (1. - t);
            brush.SetColor(Color { R: color.r, G: color.g, B: color.b, A: 41 })?;
            highlight.visual.SetOpacity(t)?;
            highlight.reveal(RectF::new(r.x + inset, r.y + inset, r.w - 2. * inset, r.h - 2. * inset))?;
            used += 1;
        }
        for (highlight, _) in &self.highlights[used..] {
            highlight.visual.SetIsVisible(false)?;
        }
        Ok(())
    }

    fn paint_surface<F>(surface: &CompositionDrawingSurface, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT) -> Result<()>,
    {
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        let res = {
            let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
            f(&dc, offset).and_then(|()| unsafe { dc.Flush(None, None) })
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
                if let Some(slide) = &self.slide {
                    slide.position(dy)?;
                }
                self.panel_visual.SetIsVisible(true)?;
            }
            _ => {
                self.end_slide()?;
                self.panel_visual.SetIsVisible(false)?;
            }
        }
        Ok(())
    }

    // Only the tooltip needs painting when the pointer enters a tray cell.
    // Keep its highlight in panel coordinates throughout a popout morph.
    pub fn highlight_tray(&self, gfx: &GraphicsEngine, tile: Option<RectF>, color: Rgba, strength: f32) -> Result<()> {
        let layer = &self.tray_highlight;
        let Some(tile) = tile else {
            return layer.visual.SetIsVisible(false);
        };
        if !layer.visual.IsVisible()? {
            let brush = gfx.compositor.CreateColorBrushWithColor(Color { R: color.r, G: color.g, B: color.b, A: 46 })?;
            layer.visual.SetBrush(&brush)?;
        }
        let offset = self.panel_brush.Offset()?;
        layer.visual.SetOffset(self.panel_visual.Offset()?)?;
        layer.visual.SetSize(self.panel_visual.Size()?)?;
        layer.visual.SetOpacity(strength * self.panel_visual.Opacity()?)?;
        layer.reveal(RectF::new(tile.x + offset.X, tile.y + offset.Y, tile.w, tile.h))?;
        let radius = tile.w * 0.3;
        layer.clip.SetCornerRadius(Vector2::new(radius, radius))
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

    pub fn slide_dashboard(
        &mut self, gfx: &GraphicsEngine, dashboard: &Dashboard, color: Rgba,
        hits: &mut Vec<PanelHitRegion>,
        paint: impl FnMut(&ID2D1DeviceContext, POINT, &Dashboard, &mut Vec<PanelHitRegion>) -> Result<()>,
    ) -> Result<()> {
        if self.slide.is_none() {
            let slide = slide::Slide::new(gfx, &self.panel_visual, color)?;
            self.slide = Some(slide);
        }
        let slide = self.slide.as_mut().unwrap();
        slide.position(self.panel_brush.Offset()?.Y)?;
        slide.update(gfx, dashboard, hits, paint)
    }

    fn end_slide(&mut self) -> Result<()> {
        if self.slide.take().is_some() {
            self.panel_visual.Children()?.RemoveAll()?;
            self.panel_visual.SetClip(None)?;
            self.panel_visual.SetBrush(&self.panel_brush)?;
        }
        Ok(())
    }

    pub fn draw_panel_from<F>(&mut self, target_size: (f32, f32), left: i32, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT, i32) -> Result<()>,
    {
        self.end_slide()?;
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

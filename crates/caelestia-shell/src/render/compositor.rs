//! Windows.UI.Composition + Direct3D 11 + Direct2D 1.1 compositor engine.
//!
//! Edge strips, corners and the active panel have bounded glass effects.
//! The bar, workspace ink and live panel use retained Direct2D surfaces.
//! Page snapshots are owned by the current dashboard transition.

mod dock;
mod slide;

pub use dock::DockMotion;

use super::dashboard::Dashboard;
use super::draw::{BarLayers, PanelHitRegion};
use super::fonts::FontEngine;
use caelestia_core::anim::{TimedAnim, WorkspaceTrailAnim};
use windows::UI::Composition::CompositionRoundedRectangleGeometry;
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::OnceLock;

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
    CompositionEffectSourceParameter, CompositionGeometricClip, CompositionGeometry, CompositionGraphicsDevice,
    CompositionPath, CompositionPathGeometry, CompositionStretch, CompositionSurfaceBrush,
    Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FILL_MODE_ALTERNATE,
    D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1Geometry, ID2D1PathGeometry, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_SMALL, D2D1_DEBUG_LEVEL_NONE,
    D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGeometrySource2DInterop, IGeometrySource2DInterop_Impl, IGraphicsEffectD2D1Interop,
    IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
    GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
};
use windows_numerics::{Vector2, Vector3};

use caelestia_core::color::Rgba;
use caelestia_core::config::BarPosition;
use caelestia_core::geometry::{build_attached_path, build_frame_path, FrameGeometrySpec, PathCmd, RectF};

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
        Ok(Self { name: RefCell::new(HSTRING::from("CaelestiaBlur")), sigma, source: param.cast()? })
    }
}
impl IGraphicsEffect_Impl for GaussianBlurEffect_Impl {
    fn Name(&self) -> Result<HSTRING> { Ok(self.name.borrow().clone()) }
    fn SetName(&self, name: &HSTRING) -> Result<()> { *self.name.borrow_mut() = name.clone(); Ok(()) }
}
impl IGraphicsEffectSource_Impl for GaussianBlurEffect_Impl {}
impl IGraphicsEffectD2D1Interop_Impl for GaussianBlurEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> { Ok(CLSID_D2D1GaussianBlur) }
    fn GetNamedPropertyMapping(
        &self, name: &PCWSTR, index: *mut u32, mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if unsafe { name.to_string()? } != "BlurAmount" {
            return Err(HRESULT(0x8007_0057u32 as i32).into());
        }
        unsafe {
            *index = D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }
    fn GetPropertyCount(&self) -> Result<u32> { Ok(3) }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match index {
            0 => PropertyValue::CreateSingle(self.sigma)?.cast(),
            1 => PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED.0 as u32)?.cast(),
            2 => PropertyValue::CreateUInt32(1u32)?.cast(), // D2D1_BORDER_MODE_HARD
            _ => Err(HRESULT(0x8007_0057u32 as i32).into()),
        }
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 { Ok(self.source.clone()) } else { Err(HRESULT(0x8007_0057u32 as i32).into()) }
    }
    fn GetSourceCount(&self) -> Result<u32> { Ok(1) }
}

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct D2DGeometrySource { geometry: ID2D1Geometry }
impl IGeometrySource2D_Impl for D2DGeometrySource_Impl {}
impl IGeometrySource2DInterop_Impl for D2DGeometrySource_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> { Ok(self.geometry.clone()) }
    fn TryGetGeometryUsingFactory(
        &self, _f: windows_core::Ref<'_, windows::Win32::Graphics::Direct2D::ID2D1Factory>,
    ) -> Result<ID2D1Geometry> { Ok(self.geometry.clone()) }
}

#[repr(C)]
struct AccentPolicy { accent_state: u32, accent_flags: u32, gradient_color: u32, animation_id: u32 }
#[repr(C)]
struct WindowCompositionAttribData { attrib: u32, pv_data: *mut c_void, cb_data: usize }
type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;

pub fn enable_host_backdrop(hwnd: HWND) -> bool {
    static SET_WCA: OnceLock<Option<SetWindowCompositionAttributeFn>> = OnceLock::new();
    let Some(func) = *SET_WCA.get_or_init(|| unsafe {
        let dll = GetModuleHandleW(w!("user32.dll"))
            .or_else(|_| LoadLibraryW(w!("user32.dll")))
            .ok()?;
        let p = GetProcAddress(dll, s!("SetWindowCompositionAttribute"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            SetWindowCompositionAttributeFn,
        >(p))
    }) else {
        return false;
    };
    unsafe {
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
        func(hwnd, &mut data) != 0
    }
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
        // DWM still runs HostBackdrop frosted glass and Composition animations on the
        // hardware GPU; using WARP for 2D Direct2D surface painting avoids loading
        // massive hardware UMD/shader-compiler arenas (50-180 MB on UMA iGPUs) and
        // ensures surface/bitmap trims actually reclaim backing memory.
        let mut last_err = None;
        for driver in [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE] {
            let res = unsafe {
                D3D11CreateDevice(
                    None,
                    driver,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&feature_levels),
                    D3D11_SDK_VERSION,
                    Some(&mut d3d_device),
                    None,
                    None,
                )
            };
            match res {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(err) => last_err = Some(err),
            }
        }
        if let Some(err) = last_err {
            return Err(err);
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
        unsafe {
            // Keep D2D's internal glyph/effect texture cache bounded instead of
            // scaling to a large fraction of system RAM.
            d2d_device.SetMaximumTextureMemory(8 * 1024 * 1024);
        }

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
        let decode_desc = |buf: &[u16]| {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end]).trim().to_string()
        };
        unsafe {
            if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
                let mut i = 0u32;
                while let Ok(adapter) = factory.EnumAdapters1(i) {
                    i += 1;
                    if let Ok(desc) = adapter.GetDesc1()
                        && (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0
                    {
                        let name = decode_desc(&desc.Description);
                        if !name.is_empty() {
                            crate::services::gpu::set_adapter(crate::services::gpu::Adapter {
                                luid: desc.AdapterLuid,
                                memory: desc.DedicatedVideoMemory as u64,
                            });
                            return name;
                        }
                    }
                }
            }
            if let Ok(dxgi_dev) = self.d3d_device.cast::<IDXGIDevice>()
                && let Ok(adapter) = dxgi_dev.GetAdapter()
                && let Ok(desc) = adapter.GetDesc()
            {
                return decode_desc(&desc.Description);
            }
        }
        "Hardware GPU".into()
    }

    pub fn trim_gpu(&self) {
        unsafe {
            self._d2d_device.ClearResources(0);
        }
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
        self.path_from(build_frame_path(spec))
    }

    fn path_from(&self, cmds: Vec<PathCmd>) -> Result<ID2D1PathGeometry> {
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
    fn create(c: &Compositor, root: &ContainerVisual, below: Option<&SpriteVisual>) -> Result<Self> {
        let visual = c.CreateSpriteVisual()?;
        let clip = c.CreateRoundedRectangleGeometry()?;
        visual.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        visual.SetIsVisible(false)?;
        match below {
            Some(sibling) => root.Children()?.InsertBelow(&visual, sibling)?,
            None => root.Children()?.InsertAtTop(&visual)?,
        }
        Ok(Self { visual, clip })
    }
    fn new(c: &Compositor, root: &ContainerVisual) -> Result<Self> { Self::create(c, root, None) }
    fn new_below(c: &Compositor, root: &ContainerVisual, sibling: &SpriteVisual) -> Result<Self> {
        Self::create(c, root, Some(sibling))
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

/// How far past its own edges each piece of glass samples, in blur sigmas. A
/// piece that only sees its own area blurs to a different colour from its
/// neighbour, which shows as a join once the tint lets the blur through.
const BLUR_BLEED_SIGMAS: f32 = 2.0;

#[derive(Clone, Copy)]
struct Bleed {
    margin: f32,
    screen: Vector2,
}

impl Bleed {
    fn new(blur_sigma_px: f32, screen: Vector2) -> Self {
        Self { margin: (BLUR_BLEED_SIGMAS * blur_sigma_px).ceil(), screen }
    }

    /// The area to blur for a piece at `r`: wider than `r`, but never off screen.
    fn around(self, r: RectF) -> RectF {
        let x = (r.x - self.margin).max(0.);
        let y = (r.y - self.margin).max(0.);
        let right = (r.right() + self.margin).min(self.screen.X);
        let bottom = (r.bottom() + self.margin).min(self.screen.Y);
        // A bar that has slid off screen has nothing to blur.
        RectF::new(x, y, (right - x).max(0.), (bottom - y).max(0.))
    }
}

pub(crate) fn blur_brush(gfx: &GraphicsEngine, sigma: f32) -> Result<CompositionEffectBrush> {
    let effect: IGraphicsEffect = GaussianBlurEffect::new(sigma)?.into();
    let brush = gfx.compositor.CreateEffectFactory(&effect)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("backdrop"), &gfx.compositor.CreateHostBackdropBrush()?)?;
    Ok(brush)
}

fn rounded_geom(c: &Compositor, w: f32, h: f32, r: f32) -> Result<CompositionRoundedRectangleGeometry> {
    let g = c.CreateRoundedRectangleGeometry()?;
    g.SetSize(Vector2::new(w, h))?;
    g.SetCornerRadius(Vector2::new(r, r))?;
    Ok(g)
}

fn create_surface(gfx: &GraphicsEngine, w: i32, h: i32) -> Result<CompositionDrawingSurface> {
    gfx.gfx_device.CreateDrawingSurface2(
        SizeInt32 { Width: w.max(1), Height: h.max(1) },
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        DirectXAlphaMode::Premultiplied,
    )
}

fn create_layer(
    gfx: &GraphicsEngine, w: i32, h: i32, visible: bool,
) -> Result<(CompositionDrawingSurface, CompositionSurfaceBrush, SpriteVisual)> {
    let surface = create_surface(gfx, w, h)?;
    let brush = top_left_surface_brush(&gfx.compositor, &surface)?;
    let visual = gfx.compositor.CreateSpriteVisual()?;
    visual.SetSize(Vector2::new(w.max(1) as f32, h.max(1) as f32))?;
    visual.SetBrush(&brush)?;
    visual.SetIsVisible(visible)?;
    Ok((surface, brush, visual))
}

fn top_left_surface_brush(c: &Compositor, surface: &CompositionDrawingSurface) -> Result<CompositionSurfaceBrush> {
    let brush = c.CreateSurfaceBrushWithSurface(surface)?;
    brush.SetStretch(CompositionStretch::None)?;
    brush.SetHorizontalAlignmentRatio(0.0)?;
    brush.SetVerticalAlignmentRatio(0.0)?;
    Ok(brush)
}

struct Glass {
    group: ContainerVisual,
    blur: SpriteVisual,
    tint: SpriteVisual,
    bleed: Bleed,
}

impl Glass {
    fn new(gfx: &GraphicsEngine, root: &ContainerVisual, blur_brush: &CompositionEffectBrush,
           tint_brush: &CompositionColorBrush, bleed: Bleed,
           clip: Option<&CompositionGeometry>) -> Result<Self> {
        Self::create(&gfx.compositor, root, None, blur_brush, tint_brush, bleed, clip)
    }

    fn create(
        c: &Compositor,
        root: &ContainerVisual,
        below: Option<&SpriteVisual>,
        blur_brush: &CompositionEffectBrush,
        tint_brush: &CompositionColorBrush,
        bleed: Bleed,
        clip: Option<&CompositionGeometry>,
    ) -> Result<Self> {
        let group = c.CreateContainerVisual()?;
        // The blur is larger than the piece, so something has to cut it back.
        match clip {
            Some(geom) => group.SetClip(&c.CreateGeometricClipWithGeometry(geom)?)?,
            None => group.SetClip(&c.CreateInsetClip()?)?,
        }
        let blur = c.CreateSpriteVisual()?;
        let tint = c.CreateSpriteVisual()?;
        tint.SetBrush(tint_brush)?;
        group.Children()?.InsertAtTop(&blur)?;
        group.Children()?.InsertAtTop(&tint)?;
        match below {
            Some(sibling) => root.Children()?.InsertBelow(&group, sibling)?,
            None => root.Children()?.InsertAtTop(&group)?,
        }
        let mut glass = Self { group, blur, tint, bleed };
        glass.set_blur(blur_brush, bleed)?;
        Ok(glass)
    }

    fn set_blur(&mut self, blur_brush: &CompositionEffectBrush, bleed: Bleed) -> Result<()> {
        self.bleed = bleed;
        self.blur.SetBrush(blur_brush)?;
        // Windows softens the backdrop on its own, so `blur_sigma_dp = 0` has to
        // drop the backdrop altogether to give plain see-through.
        self.blur.SetIsVisible(bleed.margin > 0.)
    }

    fn set_blur_keep_vis(&mut self, blur_brush: &CompositionEffectBrush, bleed: Bleed, rect: RectF) -> Result<()> {
        let was_visible = self.group.IsVisible()?;
        self.set_blur(blur_brush, bleed)?;
        self.place(rect)?;
        if !was_visible {
            self.group.SetIsVisible(false)?;
        }
        Ok(())
    }

    fn shift_keep_vis(&self, rect: &mut RectF, dx: f32, dy: f32) -> Result<()> {
        let shifted = RectF::new(rect.x + dx, rect.y + dy, rect.w, rect.h);
        let was_visible = self.group.IsVisible()?;
        self.place(shifted)?;
        if !was_visible {
            self.group.SetIsVisible(false)?;
        }
        *rect = shifted;
        Ok(())
    }

    fn place_parts(&self, r: RectF) -> Result<Vector2> {
        let size = Vector2::new(r.w, r.h);
        let sample = self.bleed.around(r);
        self.group.SetSize(size)?;
        self.blur.SetOffset(Vector3::new(sample.x - r.x, sample.y - r.y, 0.))?;
        self.blur.SetSize(Vector2::new(sample.w, sample.h))?;
        self.tint.SetSize(size)?;
        Ok(size)
    }

    fn place(&self, r: RectF) -> Result<()> {
        self.group.SetOffset(Vector3::new(r.x, r.y, 0.))?;
        self.place_parts(r)?;
        self.group.SetIsVisible(true)
    }
}

/// A popup that is one piece with a bar on the screen edge `side`, in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttachedPanel {
    pub side: BarPosition,
    /// What has come out of the bar so far. Touches the bar.
    pub region: RectF,
    /// Where the full-size content sits.
    pub content: RectF,
    /// Room from each end of the region to the end of the screen along the bar.
    pub gaps: (f32, f32),
}

/// Grows the surface when needed, and fits it to the panel when that takes under half the area.
/// Resizing drops what was painted, so asking again for the same panel must not resize again.
fn panel_surface_size((cw, ch): (i32, i32), (tw, th): (f32, f32)) -> (i32, i32) {
    let aligned = |s: f32| ((s.ceil() as i32 + 63) / 64 * 64).max(1);
    let (nw, nh) = (aligned(tw), aligned(th));
    let (gw, gh) = (nw.max(cw), nh.max(ch));
    if (nw as i64) * (nh as i64) * 2 < (gw as i64) * (gh as i64) { (nw, nh) } else { (gw, gh) }
}

/// Where the content of a framed panel sits in its reveal while it slides out of
/// `side`. The content hangs on the edge that moves. On the right and bottom that
/// is where the reveal starts, so it needs no offset there.
pub fn framed_content_offset(side: BarPosition, (w, h): (f32, f32), progress: f32) -> (f32, f32) {
    let hidden = 1.0 - progress.clamp(0.0, 1.0);
    match side {
        BarPosition::Left => (-w * hidden, 0.0),
        BarPosition::Top => (0.0, -h * hidden),
        BarPosition::Right | BarPosition::Bottom => (0.0, 0.0),
    }
}

pub struct MonitorVisualTree {
    _target: DesktopWindowTarget,
    pub root: ContainerVisual,
    panel_glass: Glass,
    /// The edge strips and corner tiles (or single floating island pill), with where each sits.
    frame_glass: Vec<(Glass, RectF)>,
    /// Pooled per-pill rounded blur glass for borderless multi-pill styles.
    pill_glass: Vec<(Glass, CompositionRoundedRectangleGeometry, RectF, f32)>,
    blur_brush: CompositionEffectBrush,
    island_round: Option<CompositionRoundedRectangleGeometry>,
    frame_path: CompositionPathGeometry,
    panel_round: Option<CompositionRoundedRectangleGeometry>,
    panel_visual_clip: Option<CompositionRoundedRectangleGeometry>,
    panel_visual_geom_clip: Option<windows::UI::Composition::CompositionGeometricClip>,
    /// Clips of a borderless panel's glass: floating card and joined to the bar.
    panel_clips: Option<(CompositionGeometricClip, CompositionGeometricClip)>,
    panel_attached: bool,
    dock: dock::Dock,
    last_clip: RefCell<Option<(FrameGeometrySpec, RectF)>>,
    panel_brush: CompositionSurfaceBrush,
    pub tint_brush: CompositionColorBrush,
    pub bar_visual: SpriteVisual,
    pub bar_surface: CompositionDrawingSurface,
    pub bar_size: (i32, i32),
    viz_visual: SpriteVisual,
    viz_surface: CompositionDrawingSurface,
    viz_size: (i32, i32),
    bar_origin: Vector2,
    bar_horizontal: bool,
    layers: BarLayers,
    indicator: Capsule,
    indicator_target: Option<RectF>,
    ink_surface: CompositionDrawingSurface,
    ink_size: (i32, i32),
    highlights: Vec<(Capsule, CompositionColorBrush)>,
    highlights_below_bar: bool,
    pub panel_visual: SpriteVisual,
    pub panel_surface: CompositionDrawingSurface,
    pub panel_size: (i32, i32),
    panel_initialized: bool,
    slide: Option<slide::Slide>,
    tray_highlight: Capsule,
    tray_highlight_brush: CompositionColorBrush,
}

impl MonitorVisualTree {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        gfx: &GraphicsEngine, visual_hwnd: HWND, mon_w: i32, mon_h: i32, bar_w: i32,
        blur_sigma_px: f32, tint: Rgba, initial_spec: &FrameGeometrySpec, island_bar: Option<RectF>,
    ) -> Result<Self> {
        enable_host_backdrop(visual_hwnd);
        let c = &gfx.compositor;
        let target = unsafe { c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(visual_hwnd, true)? };
        let (w, h) = (mon_w as f32, mon_h as f32);
        let root = c.CreateContainerVisual()?;
        root.SetSize(Vector2::new(w, h))?;
        target.SetRoot(&root)?;

        let blur_brush = blur_brush(gfx, blur_sigma_px)?;
        let tint_brush = c.CreateColorBrushWithColor(Color { A: tint.a, R: tint.r, G: tint.g, B: tint.b })?;
        let bleed = Bleed::new(blur_sigma_px, Vector2::new(w, h));
        let mut frame_glass = Vec::with_capacity(8);
        let frame_path = c.CreatePathGeometry()?;
        let (panel_glass, panel_round, island_round) = if let Some(pill) = island_bar {
            let bar_round = rounded_geom(c, pill.w, pill.h, pill.w.min(pill.h) * 0.5)?;
            let glass = Glass::new(gfx, &root, &blur_brush, &tint_brush, bleed, Some(&bar_round.cast()?))?;
            glass.place(pill)?;
            frame_glass.push((glass, pill));
            let panel_round = c.CreateRoundedRectangleGeometry()?;
            let pg = Glass::new(gfx, &root, &blur_brush, &tint_brush, bleed, Some(&panel_round.cast()?))?;
            pg.group.SetIsVisible(false)?;
            (pg, Some(panel_round), Some(bar_round))
        } else {
            let d2d_path = gfx.build_d2d_path(initial_spec)?;
            let inner = initial_spec.inner_rect();
            // Rectangular edges need no mask; only corners and the panel need a geometric clip.
            for r in [
                RectF::new(0., 0., inner.x, h), RectF::new(inner.right(), 0., w - inner.right(), h),
                RectF::new(inner.x, 0., inner.w, inner.y), RectF::new(inner.x, inner.bottom(), inner.w, h - inner.bottom()),
            ] {
                if r.w > 0. && r.h > 0. {
                    let g = Glass::new(gfx, &root, &blur_brush, &tint_brush, bleed, None)?;
                    g.place(r)?;
                    frame_glass.push((g, r));
                }
            }
            let edge = initial_spec.inner_r.ceil().min(inner.w * 0.5).min(inner.h * 0.5);
            if edge > 0. {
                for x in [inner.x, inner.right() - edge] {
                    for y in [inner.y, inner.bottom() - edge] {
                        let r = RectF::new(x, y, edge, edge);
                        let geom: CompositionGeometry = c.CreatePathGeometryWithPath(&local_path(gfx, &d2d_path, r)?)?.cast()?;
                        let g = Glass::new(gfx, &root, &blur_brush, &tint_brush, bleed, Some(&geom))?;
                        g.place(r)?;
                        frame_glass.push((g, r));
                    }
                }
            }
            let pg = Glass::new(gfx, &root, &blur_brush, &tint_brush, bleed, Some(&frame_path.cast()?))?;
            pg.group.SetIsVisible(false)?;
            (pg, None, None)
        };

        let (bw, bh) = (bar_w.max(1), mon_h.max(1));
        let children = root.Children()?;
        let (bar_surface, _, bar_visual) = create_layer(gfx, bw, bh, true)?;
        children.InsertAtTop(&bar_visual)?;
        let (viz_surface, _, viz_visual) = create_layer(gfx, 1, 1, false)?;
        children.InsertAbove(&viz_visual, &bar_visual)?;
        let indicator = Capsule::new(c, &root)?;
        let ink_surface = create_surface(gfx, 1, 1)?;
        indicator.visual.SetSize(Vector2::new(1.0, 1.0))?;
        indicator.visual.SetBrush(&c.CreateSurfaceBrushWithSurface(&ink_surface)?)?;

        let (panel_surface, panel_brush, panel_visual) = create_layer(gfx, 1, 1, false)?;
        let (panel_visual_clip, panel_visual_geom_clip) = if panel_round.is_some() {
            let pvc = c.CreateRoundedRectangleGeometry()?;
            let clip = c.CreateGeometricClipWithGeometry(&pvc)?;
            panel_visual.SetClip(&clip)?;
            (Some(pvc), Some(clip))
        } else {
            (None, None)
        };
        children.InsertAtTop(&panel_visual)?;
        let panel_clips = match &panel_round {
            Some(round) => {
                let clips = (c.CreateGeometricClipWithGeometry(round)?, c.CreateGeometricClipWithGeometry(&frame_path)?);
                panel_glass.group.SetClip(&clips.0)?;
                Some(clips)
            }
            None => None,
        };
        // Above the bar and its highlights, below popups.
        let dock_root = c.CreateContainerVisual()?;
        children.InsertBelow(&dock_root, &panel_visual)?;
        let tray_highlight = Capsule::new(c, &root)?;
        let tray_highlight_brush = c.CreateColorBrush()?;
        tray_highlight.visual.SetBrush(&tray_highlight_brush)?;

        Ok(Self {
            _target: target, root, panel_glass, frame_glass, pill_glass: Vec::new(), blur_brush,
            island_round, frame_path, panel_round, panel_visual_clip, panel_visual_geom_clip,
            panel_clips, panel_attached: false, dock: dock::Dock::new(dock_root),
            last_clip: RefCell::new(None), panel_brush, tint_brush, bar_visual, bar_surface,
            bar_size: (bw, bh), viz_visual, viz_surface, viz_size: (1, 1),
            bar_origin: Vector2::new(0.0, 0.0), bar_horizontal: false, layers: BarLayers::default(),
            indicator, indicator_target: None, ink_surface, ink_size: (1, 1),
            highlights: Vec::new(), highlights_below_bar: false, panel_visual, panel_surface,
            panel_size: (1, 1), panel_initialized: false, slide: None, tray_highlight, tray_highlight_brush,
        })
    }

    pub fn update_clip(&self, gfx: &GraphicsEngine, spec: &FrameGeometrySpec, panel_rect: Option<RectF>) -> Result<()> {
        if let Some(round) = &self.panel_round {
            let Some(bounds) = panel_rect.filter(|r| r.w >= 1. && r.h >= 1.) else {
                return self.panel_glass.group.SetIsVisible(false);
            };
            let radius = spec.panel_r.min(bounds.w * 0.5).min(bounds.h * 0.5).max(0.);
            round.SetSize(Vector2::new(bounds.w, bounds.h))?;
            round.SetCornerRadius(Vector2::new(radius, radius))?;
            return self.panel_glass.place(bounds);
        }
        let inner = spec.inner_rect();
        let f = spec.fillet_r;
        let top = spec.top_panel;
        let left = spec.left_panel;
        let right = spec.right_panel;
        let bottom = spec.bottom_panel;
        let r = if top.depth > 0. {
            RectF::new(top.span_start - f, inner.y, top.span_end - top.span_start + 2. * f, top.depth)
        } else if left.depth > 0. {
            RectF::new(inner.x, left.span_start - f, left.depth, left.span_end - left.span_start + 2. * f)
        } else if right.depth > 0. {
            RectF::new(inner.right() - right.depth, right.span_start - f, right.depth, right.span_end - right.span_start + 2. * f)
        } else if bottom.depth > 0. {
            RectF::new(bottom.span_start - f, inner.bottom() - bottom.depth, bottom.span_end - bottom.span_start + 2. * f, bottom.depth)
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
        if self.last_clip.borrow().as_ref().is_some_and(|(s, b)| s == spec && *b == bounds) {
            return self.panel_glass.group.SetIsVisible(true);
        }
        let frame = gfx.build_d2d_path(spec)?;
        self.frame_path.SetPath(&local_path(gfx, &frame, bounds)?)?;
        *self.last_clip.borrow_mut() = Some((*spec, bounds));
        self.panel_glass.place(bounds)
    }

    pub fn set_blur(&mut self, gfx: &GraphicsEngine, blur_sigma_px: f32) -> Result<()> {
        let brush = blur_brush(gfx, blur_sigma_px)?;
        let bleed = Bleed::new(blur_sigma_px, self.panel_glass.bleed.screen);
        for (glass, rect) in &mut self.frame_glass { glass.set_blur_keep_vis(&brush, bleed, *rect)?; }
        for (glass, _, rect, _) in &mut self.pill_glass { glass.set_blur_keep_vis(&brush, bleed, *rect)?; }
        self.blur_brush = brush.clone();
        if let Some((_, bounds)) = self.last_clip.borrow_mut().take() {
            self.panel_glass.set_blur_keep_vis(&brush, bleed, bounds)
        } else {
            self.panel_glass.set_blur(&brush, bleed)
        }
    }

    /// Moves the bar surface, workspace indicator, and highlight capsules to `origin`.
    pub fn set_bar_placement(&mut self, origin: Vector2, horizontal: bool) -> Result<()> {
        let (dx, dy) = (origin.X - self.bar_origin.X, origin.Y - self.bar_origin.Y);
        let orient_changed = self.bar_horizontal != horizontal;
        self.bar_origin = origin;
        self.bar_horizontal = horizontal;
        let offset = Vector3::new(origin.X, origin.Y, 0.0);
        self.bar_visual.SetOffset(offset)?;
        if let Some(vr) = self.layers.visualizer_rect {
            self.viz_visual.SetOffset(Vector3::new(origin.X + vr.x.floor(), origin.Y + vr.y.floor(), 0.0))?;
        }
        self.indicator.visual.SetOffset(offset)?;
        self.dock.root.SetOffset(offset)?;
        for (h, _) in &self.highlights { h.visual.SetOffset(offset)?; }
        if (dx != 0.0 || dy != 0.0) && self.panel_round.is_some() {
            for (g, r) in &mut self.frame_glass { g.shift_keep_vis(r, dx, dy)?; }
            for (g, _, r, _) in &mut self.pill_glass { g.shift_keep_vis(r, dx, dy)?; }
        }
        if orient_changed { self.indicator_target = None; }
        Ok(())
    }

    /// Updates pooled per-pill rounded blur glass visuals in borderless mode.
    pub fn sync_glass_pills(&mut self, pills: &[(RectF, f32)]) -> Result<()> {
        if self.panel_round.is_none() { return Ok(()); }
        let mut used = 0usize;
        for &(local, radius) in pills {
            let rect = RectF::new(local.x + self.bar_origin.X, local.y + self.bar_origin.Y, local.w, local.h);
            if rect.w < 1.0 || rect.h < 1.0 { continue; }
            let rad = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
            if used == self.pill_glass.len() {
                let c = self.root.Compositor()?;
                let round = rounded_geom(&c, rect.w, rect.h, rad)?;
                let glass = Glass::create(&c, &self.root, Some(&self.bar_visual), &self.blur_brush, &self.tint_brush, self.panel_glass.bleed, Some(&round.cast()?))?;
                glass.place(rect)?;
                self.pill_glass.push((glass, round, rect, rad));
            } else {
                let (glass, round, prev_rect, prev_rad) = &mut self.pill_glass[used];
                if *prev_rect != rect || *prev_rad != rad {
                    round.SetSize(Vector2::new(rect.w, rect.h))?;
                    round.SetCornerRadius(Vector2::new(rad, rad))?;
                    glass.place(rect)?;
                    (*prev_rect, *prev_rad) = (rect, rad);
                } else {
                    glass.group.SetIsVisible(true)?;
                }
            }
            used += 1;
        }
        for (g, _, _, _) in &self.pill_glass[used..] { g.group.SetIsVisible(false)?; }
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
            self.release_ink_surface()?;
            self.layers.workspace = None;
            self.layers.visualizer_rect = None;
            let _ = self.release_viz_surface();
            self.indicator_target = None;
            for (highlight, _) in &self.highlights {
                highlight.visual.SetSize(self.bar_visual.Size()?)?;
            }
            self.bar_size = (w, h);
        }
        Ok(())
    }

    fn release_ink_surface(&mut self) -> Result<()> {
        let _ = self.indicator.clip.StopAnimation(&HSTRING::from("Offset"));
        let _ = self.indicator.clip.StopAnimation(&HSTRING::from("Size"));
        self.indicator.visual.SetIsVisible(false)?;
        self.indicator_target = None;
        if self.ink_size != (1, 1) {
            self.ink_surface.Resize(SizeInt32 { Width: 1, Height: 1 })?;
            self.indicator.visual.SetSize(Vector2::new(1.0, 1.0))?;
            self.ink_size = (1, 1);
        }
        Ok(())
    }

    fn ensure_ink_size(&mut self) -> Result<()> {
        if self.ink_size != self.bar_size {
            let (w, h) = self.bar_size;
            self.ink_surface.Resize(SizeInt32 { Width: w, Height: h })?;
            self.indicator.visual.SetSize(Vector2::new(w as f32, h as f32))?;
            self.ink_size = (w, h);
        }
        Ok(())
    }

    /// Drops hidden pooled pill glass and highlight visuals and shrinks idle ink.
    pub fn trim_idle_pools(&mut self) -> Result<()> {
        let children = self.root.Children()?;
        self.pill_glass.retain(|(g, _, _, _)| {
            let keep = g.group.IsVisible().unwrap_or(true);
            if !keep { let _ = children.Remove(&g.group); }
            keep
        });
        self.pill_glass.shrink_to_fit();
        self.highlights.retain(|(cap, _)| {
            let keep = cap.visual.IsVisible().unwrap_or(true);
            if !keep { let _ = children.Remove(&cap.visual); }
            keep
        });
        self.highlights.shrink_to_fit();
        if self.layers.workspace.is_none() {
            self.release_ink_surface()?;
        }
        Ok(())
    }

    pub fn draw_bar_with<F>(&mut self, fonts: &FontEngine, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT, &mut BarLayers) -> Result<()>,
    {
        let mut layers = BarLayers::default();
        Self::paint_surface(&self.bar_surface, |dc, off| f(dc, off, &mut layers))?;
        if self.panel_round.is_some() {
            if !layers.glass_pills.is_empty() {
                for (g, _) in &self.frame_glass { g.group.SetIsVisible(false)?; }
                self.sync_glass_pills(&layers.glass_pills)?;
            } else {
                for (g, _, _, _) in &self.pill_glass { g.group.SetIsVisible(false)?; }
                if let (Some(round), Some(lp)) = (&self.island_round, layers.island_capsule) {
                    let pill = RectF::new(lp.x + self.bar_origin.X, lp.y + self.bar_origin.Y, lp.w, lp.h);
                    if self.frame_glass.first().map(|(_, r)| *r) != Some(pill) {
                        let rad = pill.w.min(pill.h) * 0.5;
                        round.SetSize(Vector2::new(pill.w, pill.h))?;
                        round.SetCornerRadius(Vector2::new(rad, rad))?;
                        if let Some((g, r)) = self.frame_glass.first_mut() { g.place(pill)?; *r = pill; }
                    } else if let Some((g, _)) = self.frame_glass.first() {
                        g.group.SetIsVisible(true)?;
                    }
                } else {
                    for (g, _) in &self.frame_glass { g.group.SetIsVisible(false)?; }
                }
            }
        }
        if layers.workspace != self.layers.workspace {
            if let Some(ink) = &layers.workspace {
                self.ensure_ink_size()?;
                Self::paint_surface(&self.ink_surface, |dc, off| ink.paint(dc, off, fonts))?;
                // Force corner-radius and clip cross-size refresh on style changes.
                self.indicator_target = None;
            } else {
                self.release_ink_surface()?;
            }
        }
        if layers.visualizer_rect.is_none() {
            let _ = self.release_viz_surface();
        } else if let Some(vr) = layers.visualizer_rect {
            self.viz_visual.SetOffset(Vector3::new(
                self.bar_origin.X + vr.x.floor(),
                self.bar_origin.Y + vr.y.floor(),
                0.0,
            ))?;
        }
        if layers.highlights_below_bar != self.highlights_below_bar {
            self.highlights_below_bar = layers.highlights_below_bar;
            let children = self.root.Children()?;
            for (highlight, _) in &self.highlights {
                let _ = children.Remove(&highlight.visual);
                if self.highlights_below_bar {
                    let _ = children.InsertBelow(&highlight.visual, &self.bar_visual);
                } else {
                    let _ = children.InsertAbove(&highlight.visual, &self.viz_visual);
                }
            }
        }
        self.layers = layers;
        Ok(())
    }

    pub fn has_viz_rect(&self) -> bool {
        self.layers.visualizer_rect.is_some()
    }

    pub fn viz_is_horizontal(&self) -> bool {
        self.layers.visualizer_horizontal
    }

    /// Repaints ONLY the tiny bar visualizer overlay surface (zero full-bar redraws).
    pub fn paint_viz<F>(&mut self, f: F) -> Result<bool>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT, RectF) -> Result<()>,
    {
        let Some(rect) = self.layers.visualizer_rect else {
            return Ok(false);
        };
        let frac_x = rect.x - rect.x.floor();
        let frac_y = rect.y - rect.y.floor();
        let w = (rect.w + frac_x).ceil().max(1.0) as i32;
        let h = (rect.h + frac_y).ceil().max(1.0) as i32;
        if self.viz_size != (w, h) {
            self.viz_surface.Resize(SizeInt32 { Width: w, Height: h })?;
            self.viz_visual.SetSize(Vector2::new(w as f32, h as f32))?;
            self.viz_size = (w, h);
        }
        self.viz_visual.SetOffset(Vector3::new(
            self.bar_origin.X + rect.x.floor(),
            self.bar_origin.Y + rect.y.floor(),
            0.0,
        ))?;
        let local = RectF::new(frac_x, frac_y, rect.w, rect.h);
        Self::paint_surface(&self.viz_surface, |dc, off| {
            unsafe {
                dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                dc.SetTransform(&windows_numerics::Matrix3x2::translation(off.x as f32, off.y as f32));
                dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            }
            f(dc, off, local)
        })?;
        self.viz_visual.SetIsVisible(true)?;
        Ok(true)
    }

    /// Hides the visualizer overlay and shrinks its GPU surface to 1x1 (4 bytes).
    pub fn release_viz_surface(&mut self) -> Result<bool> {
        self.viz_visual.SetIsVisible(false)?;
        if self.viz_size != (1, 1) {
            self.viz_surface.Resize(SizeInt32 { Width: 1, Height: 1 })?;
            self.viz_visual.SetSize(Vector2::new(1.0, 1.0))?;
            self.viz_size = (1, 1);
            return Ok(true);
        }
        Ok(false)
    }

    // Motion-only frames update retained shapes. They never submit a D2D
    // surface or re-upload the tray, title or app icons.
    pub fn move_bar(&mut self, gfx: &GraphicsEngine, trail: &WorkspaceTrailAnim, feedback: &[TimedAnim]) -> Result<()> {
        if let Some(ink) = &self.layers.workspace {
            let horizontal = self.bar_horizontal;
            let rect = |motion: &WorkspaceTrailAnim| ink.clipped_indicator_rect(motion, horizontal);
            let mut settled = *trail;
            settled.step(1.);
            let target = rect(&settled);
            if self.indicator_target != Some(target) {
                if !trail.is_active() {
                    let _ = self.indicator.clip.StopAnimation(&HSTRING::from("Offset"));
                    let _ = self.indicator.clip.StopAnimation(&HSTRING::from("Size"));
                }
                if !trail.is_active() && (target.w <= 0.5 || target.h <= 0.5) {
                    self.indicator.visual.SetIsVisible(false)?;
                } else {
                    let start_rect = rect(trail);
                    self.indicator.reveal(start_rect)?;
                    let radius = ink.indicator_corner_radius(target).min(ink.indicator_corner_radius(start_rect));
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
                        // Subdivide at 60 Hz; DWM linearly interpolates between keyframes.
                        let samples = (duration * 60.).ceil().clamp(6., 32.) as u32;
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
                }
                self.indicator_target = Some(target);
            }
        }
        let mut used = 0;
        let highlight_alpha: u8 = if self.highlights_below_bar { 56 } else { 34 };
        for (&(r, color), a) in self.layers.highlights.iter().zip(feedback) {
            let t = a.value;
            if t <= 0.001 { continue; }
            if self.highlights.len() == used {
                let highlight = if self.highlights_below_bar {
                    Capsule::new_below(&gfx.compositor, &self.root, &self.bar_visual)?
                } else {
                    let cap = Capsule::new(&gfx.compositor, &self.root)?;
                    let children = self.root.Children()?;
                    let _ = children.Remove(&cap.visual);
                    let _ = children.InsertAbove(&cap.visual, &self.viz_visual);
                    cap
                };
                let brush = gfx.compositor.CreateColorBrush()?;
                highlight.visual.SetBrush(&brush)?;
                highlight.visual.SetSize(self.bar_visual.Size()?)?;
                highlight.visual.SetOffset(Vector3::new(self.bar_origin.X, self.bar_origin.Y, 0.0))?;
                self.highlights.push((highlight, brush));
            }
            let (highlight, brush) = &self.highlights[used];
            let inset = 0.09 * r.w.min(r.h) * (1. - t);
            brush.SetColor(Color { R: color.r, G: color.g, B: color.b, A: highlight_alpha })?;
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

    fn hide_panel_visuals(&self) -> Result<()> {
        self.panel_visual.SetIsVisible(false)?;
        self.panel_visual.SetScale(Vector3::new(1.0, 1.0, 1.0))?;
        self.panel_glass.group.SetIsVisible(false)?;
        self.panel_glass.group.SetScale(Vector3::new(1.0, 1.0, 1.0))
    }

    /// Shrink the retained panel surface back to 1x1 once all panels are closed.
    pub fn release_panel_surface(&mut self) -> Result<bool> {
        self.end_slide()?;
        self.hide_panel_visuals()?;
        self.tray_highlight.visual.SetIsVisible(false)?;
        *self.last_clip.borrow_mut() = None;
        let _ = self.trim_idle_pools();
        if self.panel_size != (1, 1) {
            self.panel_surface.Resize(SizeInt32 { Width: 1, Height: 1 })?;
            self.panel_size = (1, 1);
            self.panel_initialized = false;
            return Ok(true);
        }
        Ok(false)
    }

    fn reserve_panel(&mut self, size: (f32, f32)) -> Result<()> {
        if size.0 < 1.0 || size.1 < 1.0 {
            return Ok(());
        }
        let target = panel_surface_size(self.panel_size, size);
        if target != self.panel_size {
            self.panel_surface.Resize(SizeInt32 { Width: target.0, Height: target.1 })?;
            self.panel_size = target;
            self.panel_initialized = false;
        }
        Ok(())
    }

    pub fn set_panel_bounds(
        &mut self, reveal_rect: Option<RectF>, target_size: Option<(f32, f32)>,
        opacity: f32, slide_progress: f32, side: BarPosition,
    ) -> Result<()> {
        // The caller paints this frame, also while nothing shows yet.
        if let (Some(_), Some(size)) = (reveal_rect, target_size) {
            self.reserve_panel(size)?;
        }
        match (reveal_rect, target_size) {
            (Some(r), Some((tw, th))) if r.w >= 1.0 && r.h >= 1.0 => {
                self.panel_visual.SetSize(Vector2::new(r.w.min(tw).max(1.0), r.h.min(th).max(1.0)))?;
                self.panel_visual.SetOffset(Vector3::new(r.x, r.y, 0.0))?;
                self.panel_visual.SetOpacity(opacity.clamp(0.0, 1.0))?;
                let (dx, dy) = framed_content_offset(side, (tw, th), slide_progress);
                self.panel_brush.SetOffset(Vector2::new(dx, dy))?;
                if let Some(slide) = &self.slide { slide.position(dy)?; }
                self.panel_visual.SetIsVisible(true)?;
            }
            _ => {
                self.end_slide()?;
                self.panel_visual.SetIsVisible(false)?;
            }
        }
        Ok(())
    }

    /// Animates a borderless floating panel at its full `target_rect` with rounded clip, scale, and fade.
    pub fn set_floating_panel_bounds(
        &mut self, target_rect: Option<RectF>, progress: f32, glass_opacity: f32,
        content_opacity: f32, nudge_dir: (f32, f32), corner_r: f32,
    ) -> Result<()> {
        let Some(r) = target_rect.filter(|r| r.w >= 1.0 && r.h >= 1.0) else {
            self.end_slide()?;
            return self.hide_panel_visuals();
        };
        if self.panel_attached {
            self.panel_attached = false;
            if let Some((floating, _)) = &self.panel_clips { self.panel_glass.group.SetClip(floating)?; }
            if let Some(clip) = &self.panel_visual_clip { clip.SetOffset(Vector2::new(0.0, 0.0))?; }
        }
        self.reserve_panel((r.w, r.h))?;
        let p = progress.clamp(0.0, 1.0);
        let rad = corner_r.min(r.w * 0.5).min(r.h * 0.5).max(0.0);
        let (size, rad_v) = (Vector2::new(r.w, r.h), Vector2::new(rad, rad));
        let center = Vector3::new(r.w * 0.5, r.h * 0.5, 0.0);
        let s = 0.93 + 0.07 * p;
        let scale = Vector3::new(s, s, 1.0);
        let nudge = 8.0 * (1.0 - p);
        let pos = Vector3::new(r.x + nudge_dir.0 * nudge, r.y + nudge_dir.1 * nudge, 0.0);
        for g in [&self.panel_round, &self.panel_visual_clip].into_iter().flatten() {
            g.SetSize(size)?;
            g.SetCornerRadius(rad_v)?;
        }
        self.panel_glass.place_parts(r)?;
        let glass_v: windows::UI::Composition::Visual = self.panel_glass.group.cast()?;
        let panel_v: windows::UI::Composition::Visual = self.panel_visual.cast()?;
        for (v, op) in [(glass_v, glass_opacity), (panel_v, content_opacity)] {
            v.SetOffset(pos)?;
            v.SetCenterPoint(center)?;
            v.SetScale(scale)?;
            v.SetOpacity(op.clamp(0.0, 1.0))?;
            v.SetIsVisible(true)?;
        }
        self.panel_visual.SetSize(size)?;
        self.panel_brush.SetOffset(Vector2::new(0.0, 0.0))?;
        if let Some(slide) = &self.slide { slide.position(0.0)?; }
        Ok(())
    }

    /// Shows a panel that grows out of the bar. The glass covers `panel.region`
    /// plus the curves where it meets the bar; the content keeps its full size
    /// and is uncovered as the region grows.
    pub fn set_attached_panel(
        &mut self, gfx: &GraphicsEngine, panel: &AttachedPanel, content_opacity: f32, fillet_r: f32, corner_r: f32,
    ) -> Result<()> {
        let (r, c, side) = (panel.region, panel.content, panel.side);
        let (span, depth) = if side.is_horizontal() { (r.w, r.h) } else { (r.h, r.w) };
        // Before anything returns: the caller paints this frame, also while nothing shows yet.
        self.reserve_panel((c.w, c.h))?;
        if span < 8.0 || depth < 1.0 || c.w < 1.0 || c.h < 1.0 {
            self.end_slide()?;
            return self.hide_panel_visuals();
        }
        let one = Vector3::new(1.0, 1.0, 1.0);
        if !self.panel_attached {
            self.panel_attached = true;
            if let Some((_, attached)) = &self.panel_clips { self.panel_glass.group.SetClip(attached)?; }
        }
        let outline = build_attached_path(side, span, depth, panel.gaps, fillet_r, corner_r);
        let (before, longer, rise) = (outline.before, outline.before + outline.after, outline.rise);
        let path: IGeometrySource2D = D2DGeometrySource { geometry: gfx.path_from(outline.path)?.cast()? }.into();
        self.frame_path.SetPath(&CompositionPath::Create(&path)?)?;
        self.panel_glass.group.SetScale(one)?;
        self.panel_glass.group.SetOpacity(1.0)?;
        self.panel_glass.place(match side {
            BarPosition::Top => RectF::new(r.x - before, r.y, r.w + longer, r.h + rise),
            BarPosition::Bottom => RectF::new(r.x - before, r.y - rise, r.w + longer, r.h + rise),
            BarPosition::Left => RectF::new(r.x, r.y - before, r.w + rise, r.h + longer),
            BarPosition::Right => RectF::new(r.x - rise, r.y - before, r.w + rise, r.h + longer),
        })?;
        if let Some(clip) = &self.panel_visual_clip {
            let (x0, y0) = (r.x.max(c.x), r.y.max(c.y));
            clip.SetOffset(Vector2::new(x0 - c.x, y0 - c.y))?;
            clip.SetSize(Vector2::new((r.right().min(c.right()) - x0).max(0.0), (r.bottom().min(c.bottom()) - y0).max(0.0)))?;
            clip.SetCornerRadius(Vector2::new(0.0, 0.0))?;
        }
        self.panel_visual.SetScale(one)?;
        self.panel_visual.SetSize(Vector2::new(c.w, c.h))?;
        self.panel_visual.SetOffset(Vector3::new(c.x, c.y, 0.0))?;
        self.panel_visual.SetOpacity(content_opacity.clamp(0.0, 1.0))?;
        self.panel_visual.SetIsVisible(true)?;
        self.panel_brush.SetOffset(Vector2::new(0.0, 0.0))?;
        if let Some(slide) = &self.slide { slide.position(0.0)?; }
        Ok(())
    }

    // Only the tooltip needs painting when the pointer enters a tray cell.
    // Keep its highlight in panel coordinates throughout a popout morph.
    pub fn highlight_tray(&self, _gfx: &GraphicsEngine, tile: Option<RectF>, color: Rgba, strength: f32) -> Result<()> {
        let layer = &self.tray_highlight;
        let Some(tile) = tile else {
            return layer.visual.SetIsVisible(false);
        };
        let next = Color { R: color.r, G: color.g, B: color.b, A: 46 };
        if self.tray_highlight_brush.Color()? != next {
            self.tray_highlight_brush.SetColor(next)?;
        }
        let offset = self.panel_brush.Offset()?;
        layer.visual.SetOffset(self.panel_visual.Offset()?)?;
        layer.visual.SetSize(self.panel_visual.Size()?)?;
        layer.visual.SetCenterPoint(self.panel_visual.CenterPoint()?)?;
        layer.visual.SetScale(self.panel_visual.Scale()?)?;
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
            if let Some(clip) = &self.panel_visual_geom_clip {
                self.panel_visual.SetClip(clip)?;
            }
            self.slide = Some(slide);
        }
        let slide = self.slide.as_mut().unwrap();
        slide.position(self.panel_brush.Offset()?.Y)?;
        slide.update(gfx, dashboard, hits, paint)
    }

    fn end_slide(&mut self) -> Result<()> {
        if self.slide.take().is_some() {
            self.panel_visual.Children()?.RemoveAll()?;
            if let Some(clip) = &self.panel_visual_geom_clip {
                self.panel_visual.SetClip(clip)?;
            } else {
                self.panel_visual.SetClip(None)?;
            }
            self.panel_visual.SetBrush(&self.panel_brush)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn draw_panel_from<F>(&mut self, target_size: (f32, f32), left: i32, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT, i32) -> Result<()>,
    {
        self.draw_panel_part(target_size, left, None, f)
    }

    /// Repaints the panel right of `left`, and only what is inside of `part`.
    pub fn draw_panel_part<F>(&mut self, target_size: (f32, f32), left: i32, part: Option<RECT>, f: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, POINT, i32) -> Result<()>,
    {
        self.end_slide()?;
        let interop: ICompositionDrawingSurfaceInterop = self.panel_surface.cast()?;
        let update = self.panel_update_rect(target_size, left).map(|rect| match part {
            Some(part) if rect.left > 0 => {
                let (right, bottom) = (part.right.min(rect.right), part.bottom.min(rect.bottom));
                if rect.left < right && part.top < bottom { RECT { left: rect.left, top: part.top, right, bottom } } else { rect }
            }
            _ => rect,
        });
        let (origin, top) = update.map_or((0, 0), |rect| (rect.left, rect.top));
        let mut offset = POINT::default();
        let res = {
            let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(update.as_ref().map(std::ptr::from_ref), &mut offset)? };
            // BeginDraw returns the atlas position of the update rectangle.
            // All panel painters use coordinates relative to the entire panel.
            offset.x -= origin;
            offset.y -= top;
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

#[cfg(test)]
mod tests {
    use super::panel_surface_size;

    #[test]
    fn panel_surface_settles_in_one_resize() {
        // Session, toast, volume, Caps Lock, notifications and dashboard.
        let panels = [(216.0, 444.0), (360.0, 116.0), (68.0, 210.0), (212.0, 74.0), (380.0, 480.0), (930.0, 510.0)];
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let px = |(w, h): (f32, f32)| (w * scale, h * scale);
            for from in panels {
                for to in panels {
                    let first = panel_surface_size(panel_surface_size((1, 1), px(from)), px(to));
                    assert!(first.0 as f32 >= px(to).0 && first.1 as f32 >= px(to).1, "{from:?} to {to:?} at {scale}");
                    assert_eq!(panel_surface_size(first, px(to)), first, "{from:?} to {to:?} at {scale}");
                }
            }
        }
    }
}

//! Window of the app launcher. It exists only while the launcher is open.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use windows::core::{w, Interface, Result, HSTRING};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, ContainerVisual};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW, RegisterClassW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, GWLP_USERDATA, IDC_ARROW, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_CLOSE,
    WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SYSCOMMAND, SC_KEYMENU, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::{Vector2, Vector3};

use caelestia_core::color::Rgba;
use caelestia_core::geometry::RectF;

use crate::platform::monitors::MonitorDesc;
use crate::render::compositor::{blur_brush, enable_host_backdrop, GraphicsEngine};
use crate::render::draw::launcher::{LAUNCHER_HEIGHT, LAUNCHER_WIDTH};

const RADIUS: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LauncherInput {
    Char(char),
    Erase,
    EraseWord,
    Clear,
    Step(isize),
    Accept,
    /// The pointer moved onto a row.
    Point(usize),
    Click(usize),
    Close,
}

#[derive(Default)]
struct Input {
    events: Vec<LauncherInput>,
    rows: Vec<(usize, RectF)>,
    /// First half of a character outside the basic plane.
    surrogate: Option<u16>,
    last_pointer: Option<(i32, i32)>,
    ready: bool,
}

impl Input {
    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        self.rows.iter().find(|(_, r)| r.contains(x as f32, y as f32)).map(|(index, _)| *index)
    }
}

/// Keys that act instead of typing. Ctrl with N, P, J and K as in Rofi and terminals.
fn command_key(key: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Option<LauncherInput> {
    Some(match key {
        VK_ESCAPE => LauncherInput::Close,
        VK_RETURN => LauncherInput::Accept,
        VK_DOWN => LauncherInput::Step(1),
        VK_UP => LauncherInput::Step(-1),
        VK_TAB => LauncherInput::Step(if shift { -1 } else { 1 }),
        VK_NEXT => LauncherInput::Step(7),
        VK_PRIOR => LauncherInput::Step(-7),
        VIRTUAL_KEY(k) if ctrl => match k as u8 {
            b'N' | b'J' => LauncherInput::Step(1),
            b'P' | b'K' => LauncherInput::Step(-1),
            b'U' => LauncherInput::Clear,
            b'W' => LauncherInput::EraseWord,
            _ => return None,
        },
        _ => return None,
    })
}

fn typed(input: &mut Input, unit: u16) -> Option<LauncherInput> {
    match unit {
        0x08 => return Some(LauncherInput::Erase),
        0x7F => return Some(LauncherInput::EraseWord), // Ctrl+Backspace
        0xD800..=0xDBFF => {
            input.surrogate = Some(unit);
            return None;
        }
        _ => {}
    }
    let units = match input.surrogate.take() {
        Some(first) if (0xDC00..=0xDFFF).contains(&unit) => vec![first, unit],
        _ => vec![unit],
    };
    char::decode_utf16(units).next()?.ok().filter(|c| !c.is_control()).map(LauncherInput::Char)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<Input>;
    let Some(Ok(mut input)) = (unsafe { ptr.as_ref() }).map(RefCell::try_borrow_mut) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
    let at = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
    let event = match msg {
        WM_KEYDOWN => command_key(VIRTUAL_KEY(wparam.0 as u16), down(VK_CONTROL), down(VK_SHIFT)),
        WM_CHAR => typed(&mut input, wparam.0 as u16),
        // A window that opens under a resting pointer also gets a move; it must not steal the selection.
        WM_MOUSEMOVE => {
            let moved = input.last_pointer.replace(at).is_some_and(|last| last != at);
            if moved { input.row_at(at.0, at.1).map(LauncherInput::Point) } else { None }
        }
        WM_LBUTTONUP => input.row_at(at.0, at.1).map(LauncherInput::Click),
        WM_MOUSEWHEEL => Some(LauncherInput::Step(if ((wparam.0 >> 16) as u16 as i16) > 0 { -1 } else { 1 })),
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE && input.ready => Some(LauncherInput::Close),
        WM_CLOSE => Some(LauncherInput::Close),
        // Letting go of the Alt in the hotkey would otherwise start menu mode and eat a key.
        WM_SYSCOMMAND if wparam.0 & 0xFFF0 == SC_KEYMENU as usize => None,
        _ => {
            drop(input);
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
    };
    if let Some(event) = event {
        input.events.push(event);
        drop(input);
        crate::push_ui(crate::UiMsg::LauncherWake);
    }
    LRESULT(0)
}

pub struct LauncherWindow {
    hwnd: HWND,
    input: Rc<RefCell<Input>>,
    target: Option<DesktopWindowTarget>,
    _root: ContainerVisual,
    surface: CompositionDrawingSurface,
    scale: f32,
    dirty: bool,
}

/// Position and scale for a monitor: centered, a little above the middle.
fn placement(mon: &MonitorDesc) -> (i32, i32, i32, i32, f32) {
    let (mw, mh) = (mon.width() as f32, mon.height() as f32);
    let scale = mon.scale().min((mw - 32.0) / LAUNCHER_WIDTH).min((mh - 32.0) / LAUNCHER_HEIGHT).max(0.4);
    let (w, h) = ((LAUNCHER_WIDTH * scale).round(), (LAUNCHER_HEIGHT * scale).round());
    let (x, y) = ((mw - w) * 0.5, ((mh - h) * 0.42).max(0.0));
    (mon.rect.left + x as i32, mon.rect.top + y as i32, w as i32, h as i32, scale)
}

impl LauncherWindow {
    pub fn open(hinst: HINSTANCE, gfx: &GraphicsEngine, mon: &MonitorDesc, tint: Rgba, blur_sigma_dp: f32, show: bool) -> Result<Self> {
        static CLASS: OnceLock<()> = OnceLock::new();
        CLASS.get_or_init(|| unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: w!("CaelestiaLauncherWnd"),
                ..Default::default()
            });
        });
        let (x, y, width, height, scale) = placement(mon);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("CaelestiaLauncherWnd"), w!("Caelestia Launcher"),
                WS_POPUP, x, y, width, height, None, None, Some(hinst), None,
            )?
        };
        let input = Rc::new(RefCell::new(Input::default()));
        // From here on, dropping the window cleans up after an error.
        let built = Self::build(gfx, hwnd, (width, height), scale, tint, blur_sigma_dp * scale);
        let (target, root, surface) = match built {
            Ok(parts) => parts,
            Err(err) => {
                unsafe { let _ = DestroyWindow(hwnd); }
                return Err(err);
            }
        };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(Rc::clone(&input)) as isize);
        }
        let window = Self { hwnd, input, target: Some(target), _root: root, surface, scale, dirty: true };
        if show {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(Some(hwnd));
            }
        }
        window.input.borrow_mut().ready = true;
        Ok(window)
    }

    fn build(
        gfx: &GraphicsEngine, hwnd: HWND, (width, height): (i32, i32), scale: f32, tint: Rgba, blur_px: f32,
    ) -> Result<(DesktopWindowTarget, ContainerVisual, CompositionDrawingSurface)> {
        enable_host_backdrop(hwnd);
        let c = &gfx.compositor;
        let target = unsafe { c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
        let size = Vector2::new(width as f32, height as f32);
        let root = c.CreateContainerVisual()?;
        root.SetSize(size)?;
        let round = c.CreateRoundedRectangleGeometry()?;
        round.SetSize(size)?;
        round.SetCornerRadius(Vector2::new(RADIUS * scale, RADIUS * scale))?;
        root.SetClip(&c.CreateGeometricClipWithGeometry(&round)?)?;
        target.SetRoot(&root)?;
        let children = root.Children()?;
        if blur_px > 0.0 {
            let blur = c.CreateSpriteVisual()?;
            blur.SetSize(size)?;
            blur.SetBrush(&blur_brush(gfx, blur_px)?)?;
            children.InsertAtTop(&blur)?;
        }
        let veil = c.CreateSpriteVisual()?;
        veil.SetSize(size)?;
        veil.SetBrush(&c.CreateColorBrushWithColor(Color { A: tint.a, R: tint.r, G: tint.g, B: tint.b })?)?;
        children.InsertAtTop(&veil)?;
        let surface = gfx.gfx_device.CreateDrawingSurface2(
            SizeInt32 { Width: width.max(1), Height: height.max(1) },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        let content = c.CreateSpriteVisual()?;
        content.SetSize(size)?;
        content.SetBrush(&brush)?;
        children.InsertAtTop(&content)?;

        // Comes in with a short pop that the compositor plays by itself.
        root.SetCenterPoint(Vector3::new(size.X * 0.5, size.Y * 0.5, 0.0))?;
        let ease = c.CreateCubicBezierEasingFunction(Vector2::new(0.16, 1.0), Vector2::new(0.3, 1.0))?;
        let time = windows::Foundation::TimeSpan { Duration: 2_200_000 };
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0.0, 0.0)?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        fade.SetDuration(time)?;
        let grow = c.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrame(0.0, Vector3::new(0.94, 0.94, 1.0))?;
        grow.InsertKeyFrameWithEasingFunction(1.0, Vector3::new(1.0, 1.0, 1.0), &ease)?;
        grow.SetDuration(time)?;
        root.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
        root.StartAnimation(&HSTRING::from("Scale"), &grow)?;
        Ok((target, root, surface))
    }

    pub fn take_events(&self) -> Vec<LauncherInput> {
        std::mem::take(&mut self.input.borrow_mut().events)
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn render(
        &mut self, paint: impl FnOnce(&ID2D1DeviceContext, POINT, f32, &mut Vec<(usize, RectF)>) -> Result<()>,
    ) -> Result<()> {
        self.dirty = false;
        let interop: ICompositionDrawingSurfaceInterop = self.surface.cast()?;
        let mut offset = POINT::default();
        let mut rows = Vec::new();
        let result = {
            let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
            paint(&dc, offset, self.scale, &mut rows).and_then(|()| unsafe { dc.Flush(None, None) })
            // `dc` has to go before `EndDraw`.
        };
        unsafe { interop.EndDraw()? };
        self.input.borrow_mut().rows = rows;
        result
    }
}

impl Drop for LauncherWindow {
    fn drop(&mut self) {
        self.target = None;
        unsafe {
            // Cleared first, so messages during destruction cannot reach freed state.
            let raw = SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            if raw != 0 {
                drop(Rc::from_raw(raw as *const RefCell<Input>));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens the real window without showing it, draws it and feeds it a key.
    #[test]
    #[ignore = "requires Windows desktop composition and a D3D11 adapter"]
    fn hidden_compositor_launcher_window() {
        use crate::render::{draw::{launcher::draw_launcher, RenderCache}, fonts::FontEngine};
        use windows::Win32::System::WinRT::*;
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            });
            let gfx = GraphicsEngine::new().unwrap();
            let mon = crate::platform::monitors::enumerate_monitors().remove(0);
            let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap().into();
            let palette = caelestia_core::color::M3DarkPalette::caelestia_default();
            let mut win = LauncherWindow::open(hinst, &gfx, &mon, palette.surface, 22.0, false).unwrap();
            let state = caelestia_core::launcher::LauncherState::default();
            win.render(|dc, off, scale, rows| draw_launcher(
                dc, off, &FontEngine::new()?, &RenderCache::default(), &palette, &state, &Default::default(), true, scale, rows,
            )).unwrap();
            gfx.commit().unwrap();
            SendMessageW(win.hwnd, WM_CHAR, Some(WPARAM('x' as usize)), Some(LPARAM(0)));
            SendMessageW(win.hwnd, WM_KEYDOWN, Some(WPARAM(VK_RETURN.0 as usize)), Some(LPARAM(0)));
            assert_eq!(win.take_events(), [LauncherInput::Char('x'), LauncherInput::Accept]);
        }
    }

    #[test]
    fn keys_move_and_edit_like_in_a_terminal() {
        let n = VIRTUAL_KEY(b'N' as u16);
        assert_eq!(command_key(n, true, false), Some(LauncherInput::Step(1)));
        assert_eq!(command_key(n, false, false), None, "plain letters are typed");
        assert_eq!(command_key(VK_TAB, false, true), Some(LauncherInput::Step(-1)));
        assert_eq!(command_key(VK_ESCAPE, false, false), Some(LauncherInput::Close));
    }

    #[test]
    fn typing_takes_every_script_and_ignores_control_characters() {
        let mut input = Input::default();
        assert_eq!(typed(&mut input, 'ก' as u16), Some(LauncherInput::Char('ก')));
        assert_eq!(typed(&mut input, 0x0D), None);
        assert_eq!(typed(&mut input, 0x08), Some(LauncherInput::Erase));
        let units: Vec<u16> = "😀".encode_utf16().collect();
        assert_eq!(typed(&mut input, units[0]), None);
        assert_eq!(typed(&mut input, units[1]), Some(LauncherInput::Char('😀')));
    }
}

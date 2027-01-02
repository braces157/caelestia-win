//! Window of the app launcher. It exists only while the launcher is open.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use windows::core::{w, Interface, Result, HSTRING};
use windows::Foundation::TimeSpan;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    AnimationDelayBehavior, AnimationIterationBehavior, CompositionDrawingSurface, CompositionRoundedRectangleGeometry, CompositionSpriteShape,
    CompositionStretch, Compositor, ContainerVisual, ShapeVisual, SpriteVisual, Vector2KeyFrameAnimation, Vector3KeyFrameAnimation, Visual,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, GetWindowLongPtrW, LoadCursorW, RegisterClassW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, GWLP_USERDATA, IDC_ARROW, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_CLOSE,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_MOUSEWHEEL, WM_SYSCOMMAND, SC_KEYMENU, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::{Vector2, Vector3};

use caelestia_core::color::{M3DarkPalette, Rgba};
use caelestia_core::geometry::RectF;
use caelestia_core::launcher::{LauncherRow, LauncherState, ROW_SLOTS, VISIBLE_ROWS};

use crate::platform::monitors::MonitorDesc;
use crate::platform::win_key::take_focus;
use crate::render::compositor::{blur_brush, enable_host_backdrop, GraphicsEngine};
use crate::render::draw::launcher::{LauncherLayout, LAUNCHER_HEIGHT, LAUNCHER_WIDTH};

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
    card: Option<RectF>,
    /// First half of a character outside the basic plane.
    surrogate: Option<u16>,
    last_pointer: Option<(i32, i32)>,
    /// Input counts: the window is open and not on its way out.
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

/// What a `WM_CHAR` means. `surrogate` keeps the first half of a character outside the basic plane.
pub(crate) fn typed(surrogate: &mut Option<u16>, unit: u16) -> Option<LauncherInput> {
    match unit {
        0x08 => return Some(LauncherInput::Erase),
        0x7F => return Some(LauncherInput::EraseWord), // Ctrl+Backspace
        0xD800..=0xDBFF => {
            *surrogate = Some(unit);
            return None;
        }
        _ => {}
    }
    let units = match surrogate.take() {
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
        WM_KEYDOWN => command_key(
            // AltGr is reported as Ctrl and Alt together, and types letters.
            VIRTUAL_KEY(wparam.0 as u16), down(VK_CONTROL) && !down(VK_MENU), down(VK_SHIFT),
        ),
        WM_CHAR => typed(&mut input.surrogate, wparam.0 as u16),
        // A window that opens under a resting pointer also gets a move; it must not steal the selection.
        WM_MOUSEMOVE => {
            let moved = input.last_pointer.replace(at).is_some_and(|last| last != at);
            if moved { input.row_at(at.0, at.1).map(LauncherInput::Point) } else { None }
        }
        WM_LBUTTONUP => input.row_at(at.0, at.1).map(LauncherInput::Click),
        // The window reaches past the card, and what is there looks like the desktop.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN if !input.card.is_some_and(|card| card.contains(at.0 as f32, at.1 as f32)) => Some(LauncherInput::Close),
        WM_MOUSEWHEEL => Some(LauncherInput::Step(if ((wparam.0 >> 16) as u16 as i16) > 0 { -1 } else { 1 })),
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => Some(LauncherInput::Close),
        WM_CLOSE => Some(LauncherInput::Close),
        // Letting go of the Alt in the hotkey would otherwise start menu mode and eat a key.
        WM_SYSCOMMAND if wparam.0 & 0xFFF0 == SC_KEYMENU as usize => None,
        _ => {
            drop(input);
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
    };
    if let Some(event) = event.filter(|_| input.ready) {
        input.events.push(event);
        drop(input);
        crate::push_ui(crate::UiMsg::LauncherWake);
    }
    LRESULT(0)
}

/// The parts of the picture that move on their own, and the shapes around them.
struct Scene {
    card: ContainerVisual,
    /// Outline of the card: cuts it, and is its frame.
    outline: CompositionRoundedRectangleGeometry,
    /// Shows the part of the list above the footer.
    window: ContainerVisual,
    list: ContainerVisual,
    rows: Vec<SpriteVisual>,
    pill: ShapeVisual,
    footer: SpriteVisual,
    caret: SpriteVisual,
    surface: CompositionDrawingSurface,
}

/// What the last picture showed, which tells what has to move.
struct Shown {
    query: String,
    count: usize,
    first: usize,
    pill: usize,
    height: f32,
    caret: f32,
    rows: Vec<Option<String>>,
}

pub struct LauncherWindow {
    hwnd: HWND,
    input: Rc<RefCell<Input>>,
    target: Option<DesktopWindowTarget>,
    scene: Scene,
    layout: LauncherLayout,
    /// From the card towards the button that opened it, up to one each way.
    toward: Vector2,
    before: HWND,
    shown: Option<Shown>,
    dirty: bool,
    /// Where the window goes once there is something to show. Until then it only takes keys.
    waiting: Option<(i32, i32)>,
}

/// Room around the card for it to move in.
const MARGIN: f32 = 44.0;
/// How far the card travels on its way in and out.
const TRAVEL: f32 = 34.0;
const LEAVE_MS: u64 = 170;

/// Where the card goes on a monitor, and its scale: centered, a little above the middle.
fn placement(mon: &MonitorDesc) -> (i32, i32, LauncherLayout) {
    let (mw, mh) = (mon.width() as f32, mon.height() as f32);
    let scale = mon.scale().min((mw - 32.0) / LAUNCHER_WIDTH).min((mh - 32.0) / LAUNCHER_HEIGHT).max(0.4);
    let layout = LauncherLayout::new(scale);
    let (x, y) = ((mw - layout.width) * 0.5, ((mh - layout.height(VISIBLE_ROWS)) * 0.42).max(0.0));
    (mon.rect.left + x as i32, mon.rect.top + y as i32, layout)
}

/// Direction from the card to a point on the screen; from below without one.
fn direction(card: RectF, origin: Option<(f32, f32)>) -> Vector2 {
    let Some((x, y)) = origin else { return Vector2::new(0.0, 1.0) };
    let (dx, dy) = (x - card.x - card.w * 0.5, y - card.y - card.h * 0.5);
    let len = dx.hypot(dy).max(1.0);
    Vector2::new(dx / len, dy / len)
}

/// Way of a spring from 0 to 1 that goes a little too far and comes back.
fn springy(t: f32) -> f32 {
    if t >= 1.0 {
        return 1.0;
    }
    const DAMPING: f32 = 7.5;
    const SWING: f32 = 7.0;
    1.0 - (-DAMPING * t).exp() * ((SWING * t).cos() + DAMPING / SWING * (SWING * t).sin())
}

fn time(ms: u64) -> TimeSpan {
    TimeSpan { Duration: ms as i64 * 10_000 }
}

fn solid(color: Rgba) -> Color {
    Color { A: color.a, R: color.r, G: color.g, B: color.b }
}

/// Moves one number of a visual to a value, from `from` or from wherever it is now.
fn glide(c: &Compositor, visual: &Visual, property: &str, from: Option<f32>, to: f32, ms: u64, delay: u64) -> Result<()> {
    let ease = c.CreateCubicBezierEasingFunction(Vector2::new(0.16, 1.0), Vector2::new(0.3, 1.0))?;
    let move_to = c.CreateScalarKeyFrameAnimation()?;
    if let Some(from) = from {
        move_to.InsertKeyFrame(0.0, from)?;
    }
    move_to.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
    move_to.SetDuration(time(ms))?;
    if delay > 0 {
        move_to.SetDelayTime(time(delay))?;
        move_to.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
    }
    visual.StartAnimation(&HSTRING::from(property), &move_to)
}

impl Scene {
    fn build(gfx: &GraphicsEngine, root: &ContainerVisual, layout: &LauncherLayout, pal: &M3DarkPalette, tint: Rgba, blur_px: f32) -> Result<Self> {
        let c = &gfx.compositor;
        let scale = layout.scale;
        let size = Vector2::new(layout.width, layout.height(VISIBLE_ROWS));
        let at = (MARGIN * scale).round();
        let card = c.CreateContainerVisual()?;
        card.SetSize(size)?;
        card.SetOffset(Vector3::new(at, at, 0.0))?;
        card.SetOpacity(0.0)?;
        let outline = c.CreateRoundedRectangleGeometry()?;
        outline.SetSize(Vector2::new(size.X, layout.list + layout.footer))?;
        outline.SetCornerRadius(Vector2::new(RADIUS * scale, RADIUS * scale))?;
        card.SetClip(&c.CreateGeometricClipWithGeometry(&outline)?)?;
        root.Children()?.InsertAtTop(&card)?;
        let children = card.Children()?;
        if blur_px > 0.0 {
            let blur = c.CreateSpriteVisual()?;
            blur.SetSize(size)?;
            blur.SetBrush(&blur_brush(gfx, blur_px)?)?;
            children.InsertAtTop(&blur)?;
        }
        let veil = c.CreateSpriteVisual()?;
        veil.SetSize(size)?;
        veil.SetBrush(&c.CreateColorBrushWithColor(solid(tint))?)?;
        children.InsertAtTop(&veil)?;

        let surface = gfx.gfx_device.CreateDrawingSurface2(
            SizeInt32 { Width: layout.width as i32, Height: layout.picture_height() as i32 },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        // A strip of the picture as a visual of its own.
        let strip = |y: f32, h: f32| -> Result<SpriteVisual> {
            let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
            brush.SetStretch(CompositionStretch::None)?;
            brush.SetHorizontalAlignmentRatio(0.0)?;
            brush.SetVerticalAlignmentRatio(0.0)?;
            brush.SetOffset(Vector2::new(0.0, -y))?;
            let sprite = c.CreateSpriteVisual()?;
            sprite.SetSize(Vector2::new(layout.width, h))?;
            sprite.SetBrush(&brush)?;
            Ok(sprite)
        };
        let filled = |rect: RectF, radius: f32, color: Rgba| -> Result<CompositionSpriteShape> {
            let geometry = c.CreateRoundedRectangleGeometry()?;
            geometry.SetOffset(Vector2::new(rect.x, rect.y))?;
            geometry.SetSize(Vector2::new(rect.w, rect.h))?;
            geometry.SetCornerRadius(Vector2::new(radius, radius))?;
            let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
            shape.SetFillBrush(&c.CreateColorBrushWithColor(solid(color))?)?;
            Ok(shape)
        };

        children.InsertAtTop(&strip(0.0, layout.prompt)?)?;
        let caret = c.CreateSpriteVisual()?;
        caret.SetSize(Vector2::new((2.0 * scale).round().max(1.0), (20.0 * scale).round()))?;
        caret.SetOffset(Vector3::new(0.0, ((layout.prompt - 20.0 * scale) * 0.5).round(), 0.0))?;
        caret.SetBrush(&c.CreateColorBrushWithColor(solid(pal.primary))?)?;
        children.InsertAtTop(&caret)?;

        let window = c.CreateContainerVisual()?;
        window.SetSize(Vector2::new(layout.width, 0.0))?;
        window.SetOffset(Vector3::new(0.0, layout.list, 0.0))?;
        window.SetClip(&c.CreateInsetClip()?)?;
        children.InsertAtTop(&window)?;
        let pill = c.CreateShapeVisual()?;
        pill.SetSize(Vector2::new(layout.width, layout.row))?;
        pill.SetOpacity(0.0)?;
        let p = layout.pill();
        pill.Shapes()?.Append(&filled(p, 10.0 * scale, pal.primary.with_alpha(0.18))?)?;
        let mark = RectF::new(p.x + 4.0 * scale, p.y + p.h * 0.25, 3.0 * scale, p.h * 0.5);
        pill.Shapes()?.Append(&filled(mark, 1.5 * scale, pal.primary)?)?;
        window.Children()?.InsertAtTop(&pill)?;
        let list = c.CreateContainerVisual()?;
        list.SetSize(Vector2::new(layout.width, layout.row * ROW_SLOTS as f32))?;
        window.Children()?.InsertAtTop(&list)?;
        let mut rows = Vec::with_capacity(ROW_SLOTS);
        for slot in 0..ROW_SLOTS {
            let row = strip(layout.slot_y(slot), layout.row)?;
            row.SetOffset(Vector3::new(0.0, (slot as f32 - 1.0) * layout.row, 0.0))?;
            list.Children()?.InsertAtTop(&row)?;
            rows.push(row);
        }
        let footer = strip(layout.footer_y(), layout.footer)?;
        footer.SetOffset(Vector3::new(0.0, layout.list, 0.0))?;
        children.InsertAtTop(&footer)?;

        // Half of the line falls outside the card, where the clip takes it away.
        let rim = c.CreateSpriteShapeWithGeometry(&outline)?;
        rim.SetStrokeBrush(&c.CreateColorBrushWithColor(solid(pal.primary.with_alpha(0.35)))?)?;
        rim.SetStrokeThickness(3.0 * scale)?;
        let frame = c.CreateShapeVisual()?;
        frame.SetSize(size)?;
        frame.Shapes()?.Append(&rim)?;
        children.InsertAtTop(&frame)?;
        Ok(Self { card, outline, window, list, rows, pill, footer, caret, surface })
    }

    /// Rolls the card out or up to a height; the footer stays at its end.
    fn roll(&self, c: &Compositor, layout: &LauncherLayout, height: f32, ms: u64) -> Result<()> {
        let ease = c.CreateCubicBezierEasingFunction(Vector2::new(0.22, 1.0), Vector2::new(0.36, 1.0))?;
        let size = |height: f32| -> Result<Vector2KeyFrameAnimation> {
            let size = c.CreateVector2KeyFrameAnimation()?;
            size.InsertKeyFrameWithEasingFunction(1.0, Vector2::new(layout.width, height), &ease)?;
            size.SetDuration(time(ms))?;
            Ok(size)
        };
        self.outline.StartAnimation(&HSTRING::from("Size"), &size(height)?)?;
        self.window.StartAnimation(&HSTRING::from("Size"), &size(height - layout.footer - layout.list)?)?;
        let end = c.CreateScalarKeyFrameAnimation()?;
        end.InsertKeyFrameWithEasingFunction(1.0, height - layout.footer, &ease)?;
        end.SetDuration(time(ms))?;
        self.footer.StartAnimation(&HSTRING::from("Offset.Y"), &end)
    }

    /// The card springs out of the direction of its button.
    fn enter(&self, c: &Compositor, layout: &LauncherLayout, toward: Vector2) -> Result<()> {
        let size = self.card.Size()?;
        // Grows from the side that faces the button.
        self.card.SetCenterPoint(Vector3::new(size.X * (0.5 + toward.X * 0.5), size.Y * (0.5 + toward.Y * 0.5), 0.0))?;
        let home = (MARGIN * layout.scale).round();
        let far = TRAVEL * layout.scale;
        let linear = c.CreateLinearEasingFunction()?;
        let spring = |from: Vector3, to: Vector3| -> Result<Vector3KeyFrameAnimation> {
            const FRAMES: u32 = 30;
            let spring = c.CreateVector3KeyFrameAnimation()?;
            for i in 0..=FRAMES {
                let t = i as f32 / FRAMES as f32;
                spring.InsertKeyFrameWithEasingFunction(t, from + (to - from) * springy(t), &linear)?;
            }
            spring.SetDuration(time(460))?;
            Ok(spring)
        };
        glide(c, &self.card.cast()?, "Opacity", Some(0.0), 1.0, 160, 0)?;
        self.card.StartAnimation(&HSTRING::from("Scale"), &spring(Vector3::new(0.86, 0.86, 1.0), Vector3::new(1.0, 1.0, 1.0))?)?;
        self.card.StartAnimation(
            &HSTRING::from("Offset"),
            &spring(Vector3::new(home + toward.X * far, home + toward.Y * far, 0.0), Vector3::new(home, home, 0.0))?,
        )
    }

    fn blink(&self, c: &Compositor) -> Result<()> {
        let hold = c.CreateStepEasingFunctionWithStepCount(1)?;
        let blink = c.CreateScalarKeyFrameAnimation()?;
        blink.InsertKeyFrame(0.0, 1.0)?;
        blink.InsertKeyFrameWithEasingFunction(0.55, 0.0, &hold)?;
        blink.InsertKeyFrameWithEasingFunction(1.0, 1.0, &hold)?;
        blink.SetDuration(time(1100))?;
        // Windows composes every frame while anything blinks, so a launcher left open stops.
        blink.SetIterationBehavior(AnimationIterationBehavior::Count)?;
        blink.SetIterationCount(20)?;
        self.caret.StartAnimation(&HSTRING::from("Opacity"), &blink)
    }

    /// Moves what is different from the last picture.
    fn update(&self, c: &Compositor, layout: &LauncherLayout, last: Option<&Shown>, now: &Shown) -> Result<()> {
        if last.is_none_or(|l| l.height != now.height) {
            self.roll(c, layout, now.height, if last.is_none() { 420 } else { 260 })?;
        }
        let caret: Visual = self.caret.cast()?;
        if last.is_none_or(|l| l.caret != now.caret) {
            glide(c, &caret, "Offset.X", last.is_none().then_some(now.caret), now.caret, 90, 0)?;
            self.blink(c)?;
        }
        let pill: Visual = self.pill.cast()?;
        let had_rows = last.is_some_and(|l| l.count > 0);
        if had_rows != (now.count > 0) || last.is_none() {
            glide(c, &pill, "Opacity", None, if now.count > 0 { 1.0 } else { 0.0 }, 160, 0)?;
        }
        let pill_y = now.pill as f32 * layout.row;
        if !had_rows || last.is_some_and(|l| l.pill != now.pill) {
            glide(c, &pill, "Offset.Y", (!had_rows).then_some(pill_y), pill_y, 190, 0)?;
        }

        let same_list = last.is_some_and(|l| l.query == now.query && l.count == now.count);
        let moved = last.map_or(0.0, |l| now.first as f32 - l.first as f32);
        let list: Visual = self.list.cast()?;
        if same_list && moved != 0.0 {
            // The picture already shows the new rows, so start one row back and catch up.
            // Scrolling on before that ends carries the rest along, up to the spare row.
            let ease = c.CreateCubicBezierEasingFunction(Vector2::new(0.16, 1.0), Vector2::new(0.3, 1.0))?;
            let scroll = c.CreateScalarKeyFrameAnimation()?;
            let (by, most) = (moved.clamp(-1.0, 1.0) * layout.row, layout.row);
            scroll.InsertExpressionKeyFrame(0.0, &HSTRING::from(format!("Clamp(this.StartingValue + ({by:.1}), -{most:.1}, {most:.1})")))?;
            scroll.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
            scroll.SetDuration(time(190))?;
            list.StartAnimation(&HSTRING::from("Offset.Y"), &scroll)?;
        } else if !same_list && last.is_some() {
            glide(c, &list, "Offset.Y", Some(0.0), 0.0, 1, 0)?;
        }
        if same_list {
            return Ok(());
        }
        for (slot, row) in self.rows.iter().enumerate() {
            let before = last.and_then(|l| l.rows[slot].as_ref());
            if now.rows[slot].as_ref() == before {
                continue;
            }
            let visual: Visual = row.cast()?;
            let y = (slot as f32 - 1.0) * layout.row;
            if had_rows {
                // Results that change while typing only fade, to stay out of the way.
                glide(c, &visual, "Opacity", Some(0.2), 1.0, 150, 0)?;
            } else {
                let delay = 40 + slot as u64 * 24;
                glide(c, &visual, "Opacity", Some(0.0), 1.0, 260, delay)?;
                glide(c, &visual, "Offset.Y", Some(y + 18.0 * layout.scale), y, 380, delay)?;
            }
        }
        Ok(())
    }

    fn leave(&self, c: &Compositor, layout: &LauncherLayout, toward: Vector2) -> Result<()> {
        let home = (MARGIN * layout.scale).round();
        let far = TRAVEL * layout.scale;
        let ease = c.CreateCubicBezierEasingFunction(Vector2::new(0.4, 0.0), Vector2::new(1.0, 1.0))?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
        fade.SetDuration(time(LEAVE_MS - 20))?;
        self.card.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
        for (property, to) in [
            ("Scale", Vector3::new(0.9, 0.9, 1.0)),
            ("Offset", Vector3::new(home + toward.X * far, home + toward.Y * far, 0.0)),
        ] {
            let back = c.CreateVector3KeyFrameAnimation()?;
            back.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
            back.SetDuration(time(LEAVE_MS))?;
            self.card.StartAnimation(&HSTRING::from(property), &back)?;
        }
        Ok(())
    }
}

impl LauncherWindow {
    /// `origin` is the button the launcher comes from, on the screen. With `waiting`
    /// it has the keyboard but stays off the screen until `appear`.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        hinst: HINSTANCE, gfx: &GraphicsEngine, mon: &MonitorDesc, pal: &M3DarkPalette, tint: Rgba, blur_sigma_dp: f32,
        origin: Option<(f32, f32)>, waiting: bool, show: bool,
    ) -> Result<Self> {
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
        let (x, y, layout) = placement(mon);
        let margin = (MARGIN * layout.scale).round();
        let (card_w, card_h) = (layout.width, layout.height(VISIBLE_ROWS));
        let (width, height) = (card_w + margin * 2.0, card_h + margin * 2.0);
        let toward = direction(RectF::new(x as f32, y as f32, card_w, card_h), origin);
        let before = unsafe { GetForegroundWindow() };
        let home = (x - margin as i32, y - margin as i32);
        let at = if waiting { (-32000, -32000) } else { home };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("CaelestiaLauncherWnd"), w!("Caelestia Launcher"),
                WS_POPUP, at.0, at.1, width as i32, height as i32, None, None, Some(hinst), None,
            )?
        };
        let built = (|| {
            enable_host_backdrop(hwnd);
            let target = unsafe { gfx.compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
            let root = gfx.compositor.CreateContainerVisual()?;
            root.SetSize(Vector2::new(width, height))?;
            target.SetRoot(&root)?;
            Ok((target, Scene::build(gfx, &root, &layout, pal, tint, blur_sigma_dp * layout.scale)?))
        })();
        let (target, scene) = match built {
            Ok(parts) => parts,
            Err(err) => {
                unsafe { let _ = DestroyWindow(hwnd); }
                return Err(err);
            }
        };
        let input = Rc::new(RefCell::new(Input::default()));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(Rc::clone(&input)) as isize);
        }
        // From here on, dropping the window cleans up.
        let window = Self { hwnd, input, target: Some(target), scene, layout, toward, before, shown: None, dirty: true, waiting: waiting.then_some(home) };
        if show {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            take_focus(hwnd);
        }
        window.input.borrow_mut().ready = true;
        Ok(window)
    }

    /// Whether it takes keys without being on the screen.
    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Puts a waiting launcher on the screen; the next picture plays its way in.
    pub fn appear(&mut self) {
        if let Some((x, y)) = self.waiting.take() {
            unsafe { let _ = SetWindowPos(self.hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE); }
            self.dirty = true;
        }
    }

    /// Starts the way out and returns how long it takes. Input has no effect any more.
    pub fn leave(&mut self, gfx: &GraphicsEngine, give_focus_back: bool) -> Result<Duration> {
        {
            let mut input = self.input.borrow_mut();
            input.ready = false;
            input.events.clear();
        }
        self.scene.leave(&gfx.compositor, &self.layout, self.toward)?;
        if give_focus_back {
            unsafe {
                if GetForegroundWindow() == self.hwnd && !self.before.is_invalid() {
                    let _ = SetForegroundWindow(self.before);
                }
            }
        }
        Ok(if self.is_waiting() { Duration::ZERO } else { Duration::from_millis(LEAVE_MS) })
    }

    pub fn take_events(&self) -> Vec<LauncherInput> {
        std::mem::take(&mut self.input.borrow_mut().events)
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty && !self.is_waiting()
    }

    /// Draws the state with `paint`, which returns where the text cursor is, and moves what changed.
    pub fn render(
        &mut self, gfx: &GraphicsEngine, state: &LauncherState,
        paint: impl FnOnce(&ID2D1DeviceContext, POINT, &LauncherLayout) -> Result<f32>,
    ) -> Result<()> {
        self.dirty = false;
        let interop: ICompositionDrawingSurfaceInterop = self.scene.surface.cast()?;
        let mut offset = POINT::default();
        let result = {
            let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
            paint(&dc, offset, &self.layout).and_then(|caret| unsafe { dc.Flush(None, None) }.map(|()| caret))
            // `dc` has to go before `EndDraw`.
        };
        unsafe { interop.EndDraw()? };
        let layout = &self.layout;
        let now = Shown {
            query: state.query.clone(),
            count: state.rows.len(),
            first: state.first,
            pill: state.selected.saturating_sub(state.first),
            height: layout.height(state.rows.len()),
            caret: result?,
            rows: (0..ROW_SLOTS).map(|slot| state.slot(slot).map(|(_, row)| match row {
                LauncherRow::App(app) => app.path.clone(),
                LauncherRow::Run(_) => "run".into(),
            })).collect(),
        };
        let c = &gfx.compositor;
        if self.shown.is_none() {
            self.scene.enter(c, layout, self.toward)?;
        }
        self.scene.update(c, layout, self.shown.as_ref(), &now)?;
        {
            let margin = (MARGIN * layout.scale).round();
            let mut input = self.input.borrow_mut();
            input.card = Some(RectF::new(margin, margin, layout.width, now.height));
            input.rows = state.visible().enumerate().map(|(n, (index, _))| {
                let pill = layout.pill();
                (index, RectF::new(margin + pill.x, margin + layout.list + n as f32 * layout.row, pill.w, layout.row))
            }).collect();
        }
        self.shown = Some(now);
        Ok(())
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
        use caelestia_core::launcher::AppEntry;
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
            let palette = M3DarkPalette::caelestia_default();
            let origin = Some((mon.rect.left as f32, mon.rect.bottom as f32));
            let mut win = LauncherWindow::open(hinst, &gfx, &mon, &palette, palette.surface, 22.0, origin, true, false).unwrap();
            assert!(win.is_waiting() && !win.is_dirty(), "nothing to draw off the screen");
            win.appear();
            assert!(!win.is_waiting() && win.is_dirty());
            let apps: Vec<_> = (0..30).map(|i| AppEntry { name: format!("App {i:02}"), path: format!("{i}"), launch_count: 0 }).collect();
            let (fonts, cache) = (FontEngine::new().unwrap(), RenderCache::default());
            let mut state = LauncherState::default();
            // Loading, the apps arrive, scrolling down and around the end, then a search.
            for step in 0..6 {
                match step {
                    0 => {}
                    1 => state.refresh(&apps),
                    2 | 3 => state.step(9),
                    4 => { state.step(99); state.step(1); }
                    _ => { state.query = "app 07".into(); state.refresh(&apps); }
                }
                win.render(&gfx, &state, |dc, off, layout| draw_launcher(
                    dc, off, &fonts, &cache, &palette, &state, &Default::default(), true, layout,
                )).unwrap();
                gfx.commit().unwrap();
                assert_eq!(win.input.borrow().rows.len(), state.visible().count());
            }
            let (card, row) = (win.input.borrow().card.unwrap(), win.input.borrow().rows[1].1);
            assert!(row.bottom() <= card.bottom() && card.h < win.layout.height(VISIBLE_ROWS), "the card shrinks with the results");
            let at = |x: f32, y: f32| Some(LPARAM(((y as isize) << 16) | x as isize));
            SendMessageW(win.hwnd, WM_CHAR, Some(WPARAM('x' as usize)), Some(LPARAM(0)));
            SendMessageW(win.hwnd, WM_KEYDOWN, Some(WPARAM(VK_RETURN.0 as usize)), Some(LPARAM(0)));
            SendMessageW(win.hwnd, WM_LBUTTONDOWN, None, at(row.x + 9.0, row.y + 9.0));
            SendMessageW(win.hwnd, WM_LBUTTONUP, None, at(row.x + 9.0, row.y + 9.0));
            SendMessageW(win.hwnd, WM_LBUTTONDOWN, None, at(card.x + 9.0, card.bottom() + 9.0));
            assert_eq!(win.take_events(), [LauncherInput::Char('x'), LauncherInput::Accept, LauncherInput::Click(1), LauncherInput::Close]);
            assert!(win.leave(&gfx, true).unwrap() > Duration::ZERO);
            gfx.commit().unwrap();
            SendMessageW(win.hwnd, WM_KEYDOWN, Some(WPARAM(VK_RETURN.0 as usize)), Some(LPARAM(0)));
            assert!(win.take_events().is_empty(), "nothing starts on the way out");
        }
    }

    #[test]
    fn the_spring_starts_still_overshoots_a_little_and_rests() {
        let way: Vec<f32> = (0..=60).map(|i| springy(i as f32 / 60.0)).collect();
        assert_eq!((way[0], way[60]), (0.0, 1.0));
        let peak = way.iter().copied().fold(0.0, f32::max);
        assert!(peak > 1.01 && peak < 1.08, "{peak}");
        assert!((way[59] - 1.0).abs() < 0.01, "no jump at the end");
    }

    #[test]
    fn the_card_comes_from_its_button() {
        let card = RectF::new(600.0, 300.0, 640.0, 480.0);
        let d = direction(card, Some((60.0, 1060.0)));
        assert!(d.X < -0.5 && d.Y > 0.5 && (d.X.hypot(d.Y) - 1.0).abs() < 0.01);
        assert_eq!(direction(card, None), Vector2::new(0.0, 1.0));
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
        assert_eq!(typed(&mut input.surrogate, 'ก' as u16), Some(LauncherInput::Char('ก')));
        assert_eq!(typed(&mut input.surrogate, 0x0D), None);
        assert_eq!(typed(&mut input.surrogate, 0x08), Some(LauncherInput::Erase));
        let units: Vec<u16> = "😀".encode_utf16().collect();
        assert_eq!(typed(&mut input.surrogate, units[0]), None);
        assert_eq!(typed(&mut input.surrogate, units[1]), Some(LauncherInput::Char('😀')));
    }
}

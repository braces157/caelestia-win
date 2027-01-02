//! Files dragged onto the bar. OLE calls this on the UI thread, which only
//! passes on what happened; the shell decides what it means.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT,
    DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

use caelestia_core::geometry::RectF;

thread_local! {
    /// Where files can be dropped, per monitor: the app buttons of its bar.
    static SLOTS: RefCell<HashMap<usize, Vec<RectF>>> = RefCell::new(HashMap::new());
}

pub fn set_slots(mon_idx: usize, slots: Vec<RectF>) {
    SLOTS.with(|s| s.borrow_mut().insert(mon_idx, slots));
}

#[implement(IDropTarget)]
struct BarDropTarget {
    hwnd: HWND,
    mon_idx: usize,
    has_files: Cell<bool>,
}

/// The effect to offer: opening leaves the files alone, which a link says best.
fn effect_for(over_app: bool, allowed: DROPEFFECT) -> DROPEFFECT {
    let has = |e: DROPEFFECT| allowed.0 & e.0 != 0;
    match over_app {
        true if has(DROPEFFECT_LINK) => DROPEFFECT_LINK,
        true if has(DROPEFFECT_COPY) => DROPEFFECT_COPY,
        // Never "move": the source would delete its files afterwards.
        _ => DROPEFFECT_NONE,
    }
}

fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn dropped_files(data: &IDataObject) -> Vec<String> {
    unsafe {
        let Ok(mut medium) = data.GetData(&hdrop_format()) else { return Vec::new() };
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let files = (0..count)
            .filter_map(|i| {
                let mut path = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let len = DragQueryFileW(drop, i, Some(&mut path)) as usize;
                (len > 0).then(|| String::from_utf16_lossy(&path[..len]))
            })
            .collect();
        ReleaseStgMedium(&mut medium);
        files
    }
}

impl BarDropTarget {
    fn local(&self, at: &POINTL) -> (f32, f32) {
        let mut pt = POINT { x: at.x, y: at.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        (pt.x as f32, pt.y as f32)
    }

    fn over(&self, at: &POINTL, effect: *mut DROPEFFECT) {
        let (x, y) = self.local(at);
        let over_app = self.has_files.get()
            && SLOTS.with(|s| s.borrow().get(&self.mon_idx).is_some_and(|slots| slots.iter().any(|r| r.contains(x, y))));
        unsafe { *effect = effect_for(over_app, *effect) };
        if self.has_files.get() {
            crate::push_ui(crate::UiMsg::FileDrag { mon_idx: self.mon_idx, x, y });
        }
    }
}

impl IDropTarget_Impl for BarDropTarget_Impl {
    fn DragEnter(&self, data: Ref<'_, IDataObject>, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.has_files.set(data.as_ref().is_some_and(|d| unsafe { d.QueryGetData(&hdrop_format()) }.is_ok()));
        self.over(at, effect);
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.over(at, effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        crate::push_ui(crate::UiMsg::FileDragEnd { mon_idx: self.mon_idx });
        Ok(())
    }

    fn Drop(&self, data: Ref<'_, IDataObject>, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.over(at, effect);
        if unsafe { *effect } != DROPEFFECT_NONE
            && let Some(data) = data.as_ref()
        {
            let (x, y) = self.local(at);
            crate::push_ui(crate::UiMsg::FileDrop { mon_idx: self.mon_idx, x, y, files: dropped_files(data) });
        }
        crate::push_ui(crate::UiMsg::FileDragEnd { mon_idx: self.mon_idx });
        Ok(())
    }
}

/// Accepts files on a bar's input window. Needs `OleInitialize` on this thread.
pub fn register(hwnd: HWND, mon_idx: usize) {
    let target: IDropTarget = BarDropTarget { hwnd, mon_idx, has_files: Cell::new(false) }.into();
    if let Err(err) = unsafe { RegisterDragDrop(hwnd, &target) } {
        eprintln!("The bar cannot take dropped files: {err}");
    }
}

pub fn revoke(hwnd: HWND, mon_idx: usize) {
    SLOTS.with(|s| s.borrow_mut().remove(&mon_idx));
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HSTRING;
    use windows::Win32::System::Ole::{OleInitialize, DROPEFFECT_MOVE};
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName};

    /// The same data object Explorer hands over when a file is dragged.
    #[test]
    fn a_file_dragged_from_explorer_is_offered_and_read_only_over_an_app() {
        let file = std::env::temp_dir().join(format!("caelestia ลาก {}.txt", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        unsafe {
            let _ = OleInitialize(None);
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(file.as_os_str()), None).unwrap();
            let data: IDataObject = item.BindToHandler(None, &BHID_DataObject).unwrap();
            // The temp folder can be a short 8.3 path, which the shell turns into the long one.
            let dropped: Vec<_> = dropped_files(&data).iter().map(|path| std::fs::canonicalize(path).unwrap()).collect();
            assert_eq!(dropped, [std::fs::canonicalize(&file).unwrap()]);

            // Without a window, screen and bar coordinates are the same.
            set_slots(7, vec![RectF::new(100., 0., 40., 48.)]);
            let target: IDropTarget = BarDropTarget { hwnd: HWND::default(), mon_idx: 7, has_files: Cell::new(false) }.into();
            let offer = |x| {
                let mut effect = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0);
                target.DragEnter(&data, MODIFIERKEYS_FLAGS(0), POINTL { x, y: 20 }, &mut effect).unwrap();
                effect
            };
            assert_eq!(offer(120), DROPEFFECT_LINK);
            assert_eq!(offer(300), DROPEFFECT_NONE);
        }
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn dropping_never_moves_the_files() {
        let all = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
        assert_eq!(effect_for(true, all), DROPEFFECT_LINK);
        assert_eq!(effect_for(true, DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0)), DROPEFFECT_COPY);
        assert_eq!(effect_for(true, DROPEFFECT_MOVE), DROPEFFECT_NONE);
        assert_eq!(effect_for(false, all), DROPEFFECT_NONE, "beside the app buttons");
    }
}

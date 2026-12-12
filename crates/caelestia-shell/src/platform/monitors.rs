use std::mem::{size_of, zeroed};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

#[derive(Clone, Debug)]
pub struct MonitorDesc {
    pub hmon: isize,
    pub device_name: String,
    pub rect: RECT,
    pub _work: RECT,
    pub dpi: u32,
    pub primary: bool,
}

impl MonitorDesc {
    pub fn width(&self) -> i32 {
        self.rect.right - self.rect.left
    }

    pub fn height(&self) -> i32 {
        self.rect.bottom - self.rect.top
    }

    pub fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    pub fn is_portrait(&self) -> bool {
        self.height() > self.width()
    }
}

pub fn enumerate_monitors() -> Vec<MonitorDesc> {
    let mut list: Vec<MonitorDesc> = Vec::new();
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<MonitorDesc>) };
        let mut mi: MONITORINFOEXW = unsafe { zeroed() };
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut _ as *mut _) }.as_bool() {
            let mut dx = 96u32;
            let mut dy = 96u32;
            let _ = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
            let end = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
            let device_name = String::from_utf16_lossy(&mi.szDevice[..end]);
            list.push(MonitorDesc {
                hmon: hmon.0 as isize,
                device_name,
                rect: mi.monitorInfo.rcMonitor,
                _work: mi.monitorInfo.rcWork,
                dpi: dx,
                primary: (mi.monitorInfo.dwFlags & 1) != 0,
            });
        }
        true.into()
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut list as *mut _ as isize));
    }
    // Primary monitor first for deterministic ordering
    list.sort_by_key(|m| (!m.primary, m.rect.left));
    list
}

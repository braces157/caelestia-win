//! Wallpaper reader + Material You HCT dark palette extractor.
//! Uses WIC `IWICBitmapScaler` to downscale directly to 128x128 (64 KB transient
//! buffer, immediately freed) so full-resolution wallpapers never sit in RAM.

use std::ffi::c_void;

use windows::core::HSTRING;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use caelestia_core::color::{extract_seed_from_rgba, M3DarkPalette, Rgba};
use caelestia_core::config::AppearanceConfig;

pub fn resolve_palette(cfg: &AppearanceConfig) -> (M3DarkPalette, f32) {
    if !cfg.dynamic_wallpaper {
        if cfg.theme.eq_ignore_ascii_case("light") {
            return (M3DarkPalette::light(), 0.85);
        }
        if cfg.theme.eq_ignore_ascii_case("sakura") {
            return (M3DarkPalette::caelestia_sakura(), 0.22);
        }
        if cfg.theme.eq_ignore_ascii_case("caelestia")
            || cfg.theme.eq_ignore_ascii_case("raiden")
            || cfg.pinned_seed.eq_ignore_ascii_case("#8b68c8")
        {
            return (M3DarkPalette::caelestia_default(), 0.18);
        }
        let seed = Rgba::from_hex(&cfg.pinned_seed).unwrap_or(Rgba::from_rgb(0x8B, 0x68, 0xC8));
        return (M3DarkPalette::from_seed(seed), 0.18);
    }
    if let Some((seed, lum)) = extract_current_wallpaper_seed() {
        (M3DarkPalette::from_seed(seed), lum)
    } else {
        (M3DarkPalette::caelestia_default(), 0.18)
    }
}

pub fn extract_current_wallpaper_seed() -> Option<(Rgba, f32)> {
    let mut buf = [0u16; 520];
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = HSTRING::from_wide(&buf[..end]);
    if path.is_empty() {
        return None;
    }

    let wic: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()? };
    let decoder = unsafe {
        wic.CreateDecoderFromFilename(&path, None, GENERIC_READ, WICDecodeMetadataCacheOnLoad).ok()?
    };
    let frame = unsafe { decoder.GetFrame(0).ok()? };
    let scaler = unsafe { wic.CreateBitmapScaler().ok()? };
    const SZ: u32 = 128;
    unsafe {
        scaler.Initialize(&frame, SZ, SZ, WICBitmapInterpolationModeFant).ok()?;
    }
    let conv = unsafe { wic.CreateFormatConverter().ok()? };
    unsafe {
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
    }
    let mut rgba = vec![0u8; (SZ * SZ * 4) as usize];
    unsafe {
        conv.CopyPixels(std::ptr::null(), SZ * 4, &mut rgba).ok()?;
    }
    Some(extract_seed_from_rgba(&rgba))
}

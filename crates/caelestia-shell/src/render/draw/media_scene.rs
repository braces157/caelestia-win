//! The Media page's transparent pixel art and album visualizer.
use super::*;
use windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR;
use std::{cell::RefCell, time::Instant};
use windows::Win32::{
    Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapDecoder, IWICImagingFactory,
        WICConvertBitmapSource, WICDecodeMetadataCacheOnLoad,
    },
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    UI::Shell::SHCreateMemStream,
};

// This asset is encoded as complete transparent frames, all held for 40 ms.
// We can seek straight to the current frame after a tab change or a long sleep.
const GIF: &[u8] = include_bytes!("../../../../../assets/media-companion.gif");
const FRAME_MS: u64 = 40;

pub(super) struct Companion {
    decoder: IWICBitmapDecoder,
    count: u32,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    scratch: Vec<usize>,
    bitmap: ID2D1Bitmap1,
    current: u32,
    start: Instant,
}

impl Companion {
    fn new(dc: &ID2D1DeviceContext) -> Result<Self> {
        unsafe {
            let stream = SHCreateMemStream(Some(GIF)).ok_or(windows::Win32::Foundation::E_OUTOFMEMORY)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)?;
            let count = decoder.GetFrameCount()?;
            let (mut width, mut height) = (0, 0);
            decoder.GetFrame(0)?.GetSize(&mut width, &mut height)?;
            let mut pixels = vec![0; (width * height * 4) as usize];
            let mut scratch = Vec::new();
            Self::decode(&decoder, 0, width, &mut pixels, &mut scratch)?;
            let bitmap = upload_bitmap(dc, width, height, &pixels)?;
            Ok(Self { decoder, count, width, height, pixels, scratch, bitmap, current: 0, start: Instant::now() })
        }
    }

    fn decode(decoder: &IWICBitmapDecoder, index: u32, width: u32, pixels: &mut [u8], pending: &mut Vec<usize>) -> Result<()> {
        unsafe {
            let frame = decoder.GetFrame(index)?;
            let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame)?;
            source.CopyPixels(std::ptr::null(), width * 4, pixels)?;
        }
        // The same tans occur inside the cats. Only the two connected patches
        // touching these points belong to the original floor and lamp shadows.
        let w = width as usize;
        pending.extend([287 * w + 14, 365 * w + 246]);
        while let Some(i) = pending.pop() {
            let Some(pixel) = pixels.get_mut(i * 4..i * 4 + 4) else { continue };
            if !matches!(pixel, [136, 152, 200, 255] | [130, 144, 171, 255] | [178, 190, 206, 255]) {
                continue;
            }
            pixel.fill(0);
            if i % w != 0 { pending.push(i - 1); }
            if i % w != w - 1 { pending.push(i + 1); }
            if i >= w { pending.push(i - w); }
            pending.push(i + w);
        }
        Self::remove_matte(pixels, w, pending);
        Ok(())
    }

    fn remove_matte(bgra: &mut [u8], w: usize, edge: &mut Vec<usize>) {
        let (pixels, _) = bgra.as_chunks_mut::<4>();
        // Collect the original contour before changing alpha. Otherwise a
        // cleared pixel can expose its neighbour and eat into the white fur.
        // The first matte-blended brown in this palette is #604732 (green 71).
        for (i, &[_, green, _, alpha]) in pixels.iter().enumerate() {
            if alpha == 0 || green < 71 { continue; }
            if (i >= w && pixels[i - w][3] == 0)
                || (i + w < pixels.len() && pixels[i + w][3] == 0)
                || (i % w != 0 && pixels[i - 1][3] == 0)
                || (i % w != w - 1 && pixels[i + 1][3] == 0)
            {
                edge.push(i);
            }
        }
        // Estimate ink coverage from the GIF palette's dark outline (#200b0a)
        // and old cream background (#f0e2c9). Direct2D expects premultiplied BGRA.
        for i in edge.drain(..) {
            let coverage = 226u16.saturating_sub(pixels[i][1] as u16);
            pixels[i] = [10, 11, 32, 255].map(|v| ((v * coverage + 107) / 215) as u8);
        }
    }

    fn index(&self, ms: u64) -> u32 {
        ((ms / FRAME_MS) % self.count as u64) as u32
    }

    fn show_frame(&mut self, index: u32) -> Result<()> {
        if self.current != index {
            Self::decode(&self.decoder, index, self.width, &mut self.pixels, &mut self.scratch)?;
            unsafe { self.bitmap.CopyFromMemory(None, self.pixels.as_ptr().cast(), self.width * 4)? };
            self.current = index;
        }
        Ok(())
    }
}

impl DashboardCache {
    pub fn companion_wait_ms(&self) -> u32 {
        let Some(cell) = self.companion.get() else { return u32::MAX };
        let gif = cell.borrow();
        let ms = gif.start.elapsed().as_millis() as u64;
        if gif.index(ms) != gif.current { 0 } else { (FRAME_MS - ms % FRAME_MS) as u32 }
    }

    fn draw_companion(&self, dc: &ID2D1DeviceContext, scene: RectF) -> Result<()> {
        if self.companion.get().is_none() {
            let _ = self.companion.set(RefCell::new(Companion::new(dc)?));
        }
        let mut gif = self.companion.get().unwrap().borrow_mut();
        let index = gif.index(gif.start.elapsed().as_millis() as u64);
        gif.show_frame(index)?;
        let h = scene.h * 0.57;
        let w = h * gif.width as f32 / gif.height as f32;
        let dst = RectF::new(scene.x + scene.w * 0.42 - w * 0.5, scene.y + scene.h * 0.95 - h, w, h);
        sprite(dc, &gif.bitmap, dst);
        Ok(())
    }
}

fn sprite(dc: &ID2D1DeviceContext, bitmap: &ID2D1Bitmap1, dst: RectF) {
    let dst = RectF::new(dst.x.round(), dst.y.round(), dst.w.round(), dst.h.round());
    unsafe {
        dc.DrawBitmap(bitmap, Some(&rect_d2d(dst)), 1., D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
    }
}

pub(super) fn draw(
    dc: &ID2D1DeviceContext, snap: &RenderSnapshot<'_>, scene: RectF, scale: f32,
    cache: &DashboardCache, viz_phase: f32, audio_peak: f32,
) -> Result<()> {
    if cache.harbor.get().is_none() {
        let bytes = include_bytes!("../../../../../assets/media-harbor.png");
        if let Some((w, h, pixels)) = crate::services::media::decode_texture(bytes, 768, 960) {
            let bitmap = upload_bitmap(dc, w, h, &pixels)?;
            cache.harbor.get_or_init(|| bitmap);
        }
    }
    if let Some(harbor) = cache.harbor.get() {
        draw_rounded_bitmap(dc, harbor, scene, 20. * scale)?;
    }

    // Leave room for the swinging lantern below and to the left of the cover.
    let pal = snap.palette;
    let dp = |v: f32| v * scale;
    let left_cx = scene.x + scene.w * 0.62;
    let left_cy = scene.y + scene.h * 0.267;
    let art_r = scene.h * 0.15;
    let cover_rot = viz_phase * 0.22;

    let bars = 52usize;
    let max_bar_len = scene.h * 0.063;
    let viz_br = brush(dc, Rgba::from_rgb(235, 216, 255))?;
    let viz_dim = brush(dc, Rgba::from_rgb(214, 193, 250).with_alpha(0.65))?;
    let cap_style = cache.round_stroke(dc)?;
    let live_energy = if snap.media.playing {
        (0.28 + audio_peak * 1.15).clamp(0.25, 1.0)
    } else {
        0.08
    };
    for bi in 0..bars {
        let ang = (bi as f32 / bars as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let contour_r = art_r * (1.0 + 0.085 * (9.0 * (ang - cover_rot)).cos()) + dp(5.);
        let wave = if snap.media.playing {
            let f1 = (viz_phase * 4.2 + bi as f32 * 0.55).sin() * 0.5 + 0.5;
            let f2 = (viz_phase * 7.1 - bi as f32 * 0.85).cos() * 0.5 + 0.5;
            let f3 = (viz_phase * 2.5 + bi as f32 * 0.30).sin() * 0.5 + 0.5;
            let band = f1 * 0.45 + f2 * 0.35 + f3 * 0.20;
            (0.12 + 0.88 * band * live_energy).clamp(0.08, 1.0)
        } else {
            0.10
        };
        let len = dp(3.) + max_bar_len * wave;
        let p0 = Vector2::new(left_cx + contour_r * ang.cos(), left_cy + contour_r * ang.sin());
        let p1 = Vector2::new(left_cx + (contour_r + len) * ang.cos(), left_cy + (contour_r + len) * ang.sin());
        unsafe {
            dc.DrawLine(p0, p1, if snap.media.playing { &viz_br } else { &viz_dim }, dp(2.6), cap_style);
        }
    }

    let cover_path = fill_m3_scalloped_shape(dc, left_cx, left_cy, art_r, 9, 0.085, cover_rot, pal.primary_container)?;
    if let Some(bitmap) = cache.album(dc, snap.media) {
        draw_scalloped_bgra_bitmap(dc, bitmap, cover_path, left_cx, left_cy, art_r * (1.0 + 0.085))?;
    } else {
        panels::vinyl(dc, cap_style, pal, left_cx, left_cy, art_r * 0.87, viz_phase)?;
    }
    cache.draw_companion(dc, scene)
}

#[test]
fn transparent_frames_loop_on_one_bitmap() -> Result<()> {
    use windows::core::Interface;
    use windows::Win32::{
        Graphics::{Direct2D::*, Imaging::WICBitmapCacheOnLoad},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let surface = wic.CreateBitmap(320, 376, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let target = factory.CreateWicBitmapRenderTarget(&surface, &D2D1_RENDER_TARGET_PROPERTIES::default())?;
            let mut gif = Companion::new(&target.cast()?)?;
            assert_eq!((gif.width, gif.height, gif.count), (320, 376, 55));
            assert_eq!(gif.index(39), 0);
            assert_eq!(gif.index(40), 1);
            assert_eq!(gif.index(2199), 54);
            assert_eq!(gif.index(2200), 0);
            let first = gif.pixels.clone();
            for index in 0..gif.count {
                gif.show_frame(index)?;
                assert_eq!(&gif.pixels[..4], &[0; 4]);
                let visible = gif.pixels.chunks_exact(4).filter(|px| px[3] != 0).count();
                assert!((49_940..=51_143).contains(&visible), "frame {index} has {visible} visible pixels");
                let contour = gif.pixels.chunks_exact(4).filter(|px| (1..255).contains(&px[3]));
                assert!(contour.clone().count() > 600, "missing edge cleanup in frame {index}");
                assert!(contour.into_iter().all(|px| px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]));
                let pixel = |x: usize, y: usize| &gif.pixels[(y * 320 + x) * 4..][..4];
                assert_eq!(pixel(245, 340), &[229, 242, 253, 255], "white fur changed in frame {index}");
                assert!(pixel(200, 130)[3] < 100, "pale hat edge in frame {index}");
                let alpha = |x: usize, y: usize| gif.pixels[(y * 320 + x) * 4 + 3];
                assert_eq!((alpha(14, 287), alpha(246, 365)), (0, 0), "tan shadows in frame {index}");
                assert_eq!(alpha(283, 335), 255, "cat outline lost in frame {index}");
            }
            gif.show_frame(20)?;
            assert!(gif.pixels != first);
            gif.show_frame(0)?;
            assert!(gif.pixels == first);
        }
        CoUninitialize();
    }
    Ok(())
}

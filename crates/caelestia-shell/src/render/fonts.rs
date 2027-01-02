//! DirectWrite `IDWriteFactory5` in-memory font loader.
//! Embeds Material Symbols, Rubik and Google Sans Flex
//! directly in memory with zero disk I/O at runtime.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_FAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory5,
    IDWriteFontCollection, IDWriteFontCollection1, IDWriteFontSetBuilder1, IDWriteInMemoryFontFileLoader,
    IDWriteTextFormat, IDWriteTextLayout,
};
use windows::core::{Interface, PCWSTR, Result, w};

static FONT_MATERIAL_SYMBOLS: &[u8] = include_bytes!("../../../../assets/fonts/MaterialSymbolsRounded.ttf");
static FONT_OUTLINED: &[u8] = include_bytes!("../../../../assets/fonts/MaterialSymbolsOutlined.ttf");
static FONT_RUBIK: &[u8] = include_bytes!("../../../../assets/fonts/Rubik.ttf");
static FONT_MONO: &[u8] = include_bytes!("../../../../assets/fonts/JetBrainsMono-Regular.ttf");
static FONT_GOOGLE_SANS: &[u8] = include_bytes!("../../../../assets/fonts/GoogleSansFlex.ttf");

// DirectWrite retains this owner instead of copying the font data. All
// slices live in the executable for the lifetime of the process.
#[windows::core::implement()]
struct EmbeddedFonts;

pub const FAMILY_ICONS: PCWSTR = w!("Material Symbols Rounded");
pub const FAMILY_OUTLINED: PCWSTR = w!("Material Symbols Outlined");
pub const FAMILY_RUBIK: PCWSTR = w!("Rubik");
/// Terminal-style text, and the distribution logos of Nerd Fonts.
pub const FAMILY_MONO: PCWSTR = w!("JetBrainsMono NF");
pub const FAMILY_SANS: PCWSTR = w!("Google Sans Flex");

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FormatKey {
    family_ptr: usize,
    size_tenths: u32,
    weight: i32,
    h_align: i32,
    v_align: i32,
    wrap: bool,
}

#[derive(Hash, PartialEq, Eq)]
struct LayoutKey<'a> {
    format: usize,
    width: u32,
    height: u32,
    text: Cow<'a, str>,
}

pub struct FontEngine {
    layouts: RefCell<HashMap<LayoutKey<'static>, (Cell<u64>, IDWriteTextLayout)>>,
    clock: Cell<u64>,
    pub factory: IDWriteFactory5,
    pub collection: IDWriteFontCollection,
    _loader: IDWriteInMemoryFontFileLoader,
    format_cache: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
}

impl FontEngine {
    pub fn new() -> Result<Self> {
        let factory: IDWriteFactory5 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let loader: IDWriteInMemoryFontFileLoader = unsafe { factory.CreateInMemoryFontFileLoader()? };
        unsafe {
            factory.RegisterFontFileLoader(&loader)?;
        }

        let builder: IDWriteFontSetBuilder1 = unsafe { factory.CreateFontSetBuilder()? };
        let owner: windows::core::IUnknown = EmbeddedFonts.into();
        for font_bytes in [FONT_MATERIAL_SYMBOLS, FONT_OUTLINED, FONT_RUBIK, FONT_GOOGLE_SANS, FONT_MONO] {
            let font_file = unsafe {
                loader.CreateInMemoryFontFileReference(
                    &factory,
                    font_bytes.as_ptr() as *const c_void,
                    font_bytes.len() as u32,
                    &owner,
                )?
            };
            unsafe {
                builder.AddFontFile(&font_file)?;
            }
        }

        let font_set = unsafe { builder.CreateFontSet()? };
        let col1: IDWriteFontCollection1 = unsafe { factory.CreateFontCollectionFromFontSet(&font_set)? };
        let collection: IDWriteFontCollection = col1.cast()?;

        Ok(Self {
            factory,
            collection,
            _loader: loader,
            layouts: RefCell::new(HashMap::new()),
            clock: Cell::new(0),
            format_cache: RefCell::new(HashMap::with_capacity(32)),
        })
    }

    pub fn create_format(
        &self,
        family: PCWSTR,
        size_px: f32,
        weight: DWRITE_FONT_WEIGHT,
        h_align: DWRITE_TEXT_ALIGNMENT,
        v_align: DWRITE_PARAGRAPH_ALIGNMENT,
        wrap: bool,
    ) -> Result<IDWriteTextFormat> {
        let clamped = size_px.max(6.0);
        let key = FormatKey {
            family_ptr: family.0 as usize,
            size_tenths: (clamped * 10.0).round() as u32,
            weight: weight.0,
            h_align: h_align.0,
            v_align: v_align.0,
            wrap,
        };
        if let Some(cached) = self.format_cache.borrow().get(&key) {
            return Ok(cached.clone());
        }
        let fmt = unsafe {
            self.factory.CreateTextFormat(
                family,
                &self.collection,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                clamped,
                w!("en-US"),
            )?
        };
        unsafe {
            fmt.SetTextAlignment(h_align)?;
            fmt.SetParagraphAlignment(v_align)?;
            fmt.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
        }
        // A bottom-aligned, wrapped track title would otherwise lose its first lines.
        if family.0 != FAMILY_ICONS.0 && family.0 != FAMILY_OUTLINED.0 && (!wrap || v_align == DWRITE_PARAGRAPH_ALIGNMENT_FAR) {
            unsafe {
                let sign = self.factory.CreateEllipsisTrimmingSign(&fmt)?;
                fmt.SetTrimming(
                    &DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() },
                    &sign,
                )?;
            }
        }
        let mut formats = self.format_cache.borrow_mut();
        // Reset both caches together if the format table ever grows very large so
        // pointer-keyed layouts never miss or alias a freed IDWriteTextFormat.
        if formats.len() >= 512 {
            self.layouts.borrow_mut().clear();
            formats.clear();
        }
        formats.insert(key, fmt.clone());
        Ok(fmt)
    }

    // The format cache owns these immutable formats for the lifetime of the engine.
    // Excluding x/y lets the same shaped run follow a moving tab or workspace.
    pub fn layout(&self, fmt: &IDWriteTextFormat, text: &str, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let key = LayoutKey {
            format: fmt.as_raw() as usize,
            width: w.to_bits(),
            height: h.to_bits(),
            text: Cow::Borrowed(text),
        };
        if let Some((last_used, run)) = self.layouts.borrow().get(&key) {
            let tick = self.clock.get().wrapping_add(1);
            self.clock.set(tick);
            last_used.set(tick);
            return Ok(run.clone());
        }
        let mut stack = [0u16; 128];
        let mut n = 0;
        let mut overflow: Option<Vec<u16>> = None;
        for unit in text.encode_utf16() {
            if let Some(vec) = overflow.as_mut() {
                vec.push(unit);
            } else if n < stack.len() {
                stack[n] = unit;
                n += 1;
            } else {
                let mut vec = Vec::with_capacity(text.len());
                vec.extend_from_slice(&stack);
                vec.push(unit);
                overflow = Some(vec);
            }
        }
        let utf16: &[u16] = overflow.as_deref().unwrap_or(&stack[..n]);
        let run = unsafe { self.factory.CreateTextLayout(utf16, fmt, w, h)? };
        if text.len() <= 512 {
            let mut cache = self.layouts.borrow_mut();
            if cache.len() >= 256 {
                Self::evict_oldest(&mut cache, 128);
            }
            let tick = self.clock.get().wrapping_add(1);
            self.clock.set(tick);
            cache.insert(LayoutKey { text: Cow::Owned(text.to_owned()), ..key }, (Cell::new(tick), run.clone()));
        }
        Ok(run)
    }

    /// Trims cached text layouts to the 64 most recently used entries so hot bar
    /// layouts stay warm while dashboard, lyrics and notification layouts release.
    pub fn trim_idle(&self) {
        let mut cache = self.layouts.borrow_mut();
        Self::evict_oldest(&mut cache, 64);
    }

    fn evict_oldest(cache: &mut HashMap<LayoutKey<'static>, (Cell<u64>, IDWriteTextLayout)>, keep: usize) {
        let len = cache.len();
        if len <= keep { return; }
        let drop_count = len - keep;
        let mut stack = [0u64; 256];
        let mut overflow = Vec::new();
        let ticks: &mut [u64] = if len <= stack.len() { &mut stack[..len] } else { overflow.resize(len, 0); &mut overflow };
        for (slot, (t, _)) in ticks.iter_mut().zip(cache.values()) { *slot = t.get(); }
        let (_, &mut cutoff, _) = ticks.select_nth_unstable(drop_count - 1);
        let mut drop_ties = drop_count - ticks[..drop_count - 1].iter().filter(|&&t| t < cutoff).count();
        cache.retain(|_, (t, _)| {
            let tick = t.get();
            tick > cutoff || (tick == cutoff && drop_ties == 0) || { if tick == cutoff { drop_ties -= 1; } false }
        });
    }

    pub fn weight_normal() -> DWRITE_FONT_WEIGHT {
        DWRITE_FONT_WEIGHT_NORMAL
    }
    pub fn weight_medium() -> DWRITE_FONT_WEIGHT {
        DWRITE_FONT_WEIGHT_MEDIUM
    }
    pub fn weight_semibold() -> DWRITE_FONT_WEIGHT {
        DWRITE_FONT_WEIGHT_SEMI_BOLD
    }
    pub fn weight_bold() -> DWRITE_FONT_WEIGHT {
        DWRITE_FONT_WEIGHT_BOLD
    }
}

#[test]
fn directwrite_reads_embedded_fonts_in_place() -> Result<()> {
    let fonts = FontEngine::new()?;
    let collection: IDWriteFontCollection1 = fonts.collection.cast()?;
    let mut expected = [FONT_MATERIAL_SYMBOLS, FONT_OUTLINED, FONT_RUBIK, FONT_GOOGLE_SANS]
        .map(|bytes| bytes.as_ptr());
    // Read through the actual collection after the local owner has gone out of scope.
    unsafe {
        let set = collection.GetFontSet()?;
        for i in 0..set.GetFontCount() {
            let file = set.GetFontFaceReference(i)?.GetFontFile()?;
            let mut key = std::ptr::null_mut();
            let mut size = 0;
            file.GetReferenceKey(&mut key, &mut size)?;
            let stream = file.GetLoader()?.CreateStreamFromKey(key, size)?;
            let mut data = std::ptr::null_mut();
            let mut context = std::ptr::null_mut();
            stream.ReadFileFragment(&mut data, 0, 1, &mut context)?;
            stream.ReleaseFileFragment(context);
            for ptr in &mut expected {
                if *ptr == data.cast::<u8>() {
                    *ptr = std::ptr::null();
                }
            }
        }
    }
    assert!(expected.iter().all(|ptr| ptr.is_null()));
    Ok(())
}

#[test]
fn layout_cache_evicts_oldest_and_trims_idle() -> Result<()> {
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    };
    let fonts = FontEngine::new()?;
    let fmt = fonts.create_format(
        FAMILY_SANS,
        14.0,
        FontEngine::weight_normal(),
        DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        false,
    )?;
    let key_for = |text: &str| LayoutKey {
        format: fmt.as_raw() as usize,
        width: 120.0f32.to_bits(),
        height: 24.0f32.to_bits(),
        text: Cow::Owned(text.to_owned()),
    };

    // Fill to capacity (256), then touch the earliest entry before overflowing.
    for i in 0..256 {
        fonts.layout(&fmt, &format!("item-{i}"), 120.0, 24.0)?;
    }
    assert_eq!(fonts.layouts.borrow().len(), 256);
    fonts.layout(&fmt, "item-0", 120.0, 24.0)?;
    fonts.layout(&fmt, "item-256", 120.0, 24.0)?;

    // Oldest half evicted (128 kept + 1 newly inserted = 129); hot item-0 survives.
    {
        let cache = fonts.layouts.borrow();
        assert_eq!(cache.len(), 129);
        assert!(cache.contains_key(&key_for("item-0")));
        assert!(cache.contains_key(&key_for("item-256")));
        assert!(!cache.contains_key(&key_for("item-1")));
    }

    // Long string (>128 UTF-16 code units) exercises the Vec fallback cleanly.
    let long = "x".repeat(200);
    fonts.layout(&fmt, &long, 120.0, 24.0)?;
    assert!(fonts.layouts.borrow().contains_key(&key_for(&long)));

    // Re-touch item-0 so it remains among the 64 most recently used on trim_idle().
    fonts.layout(&fmt, "item-0", 120.0, 24.0)?;
    fonts.trim_idle();
    {
        let cache = fonts.layouts.borrow();
        assert_eq!(cache.len(), 64);
        assert!(cache.contains_key(&key_for("item-0")));
        assert!(cache.contains_key(&key_for(&long)));
        assert!(!cache.contains_key(&key_for("item-150")));
    }
    Ok(())
}

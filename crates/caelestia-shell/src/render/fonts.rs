//! DirectWrite `IDWriteFactory5` in-memory font loader.
//! Embeds Material Symbols, Rubik, Google Sans Flex, and JetBrainsMono
//! directly in memory with zero disk I/O at runtime.

use std::borrow::Cow;
use std::cell::RefCell;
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
static FONT_GOOGLE_SANS: &[u8] = include_bytes!("../../../../assets/fonts/GoogleSansFlex.ttf");
static FONT_JETBRAINS_MONO: &[u8] = include_bytes!("../../../../assets/fonts/JetBrainsMono-Regular.ttf");

// DirectWrite retains this owner instead of copying the font data. All five
// slices live in the executable for the lifetime of the process.
#[windows::core::implement()]
struct EmbeddedFonts;

pub const FAMILY_ICONS: PCWSTR = w!("Material Symbols Rounded");
pub const FAMILY_OUTLINED: PCWSTR = w!("Material Symbols Outlined");
pub const FAMILY_RUBIK: PCWSTR = w!("Rubik");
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
    layouts: RefCell<HashMap<LayoutKey<'static>, IDWriteTextLayout>>,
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
        for font_bytes in [FONT_MATERIAL_SYMBOLS, FONT_OUTLINED, FONT_RUBIK, FONT_GOOGLE_SANS, FONT_JETBRAINS_MONO] {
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
        self.format_cache.borrow_mut().insert(key, fmt.clone());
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
        let mut cache = self.layouts.borrow_mut();
        if let Some(run) = cache.get(&key) {
            return Ok(run.clone());
        }
        let utf16: Vec<_> = text.encode_utf16().collect();
        let run = unsafe { self.factory.CreateTextLayout(&utf16, fmt, w, h)? };
        if text.len() <= 512 {
            if cache.len() >= 512 {
                cache.clear();
            }
            cache.insert(LayoutKey { text: Cow::Owned(text.to_owned()), ..key }, run.clone());
        }
        Ok(run)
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
    let mut expected = [FONT_MATERIAL_SYMBOLS, FONT_OUTLINED, FONT_RUBIK, FONT_GOOGLE_SANS, FONT_JETBRAINS_MONO]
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

//! The last place looked for a character: every font the system has. egui's own `SystemFontProvider` goes first and asks the
//! system for one font per script, which on Android leaves out many scripts and most symbols.

use eframe::egui::epaint::text::{FallbackRequest, FontData, FontInsert, FontProvider};
use fontique::{Blob, Collection, CollectionOptions, FontInfo, SourceCache, SourceCacheOptions};
use std::sync::LazyLock;

static ALL: LazyLock<Vec<(String, FontInfo, Blob<u8>)>> = LazyLock::new(all);

pub struct AnyFont;

impl AnyFont {
    /// Lists the fonts and looks through them once in the background: that takes over half a second on a phone, and would
    /// otherwise stop the screen at the first unusual character.
    pub fn new() -> Self {
        std::thread::spawn(|| ALL.iter().filter(|(_, face, data)| draws(face, data.as_ref(), '\u{10FFFF}')).count());
        AnyFont
    }
}

/// Every family's regular face, plain ones first. The files are mapped, not read.
fn all() -> Vec<(String, FontInfo, Blob<u8>)> {
    let mut fonts = Collection::new(CollectionOptions { shared: false, system_fonts: true });
    let mut files = SourceCache::new(SourceCacheOptions::default());
    let mut names: Vec<String> = fonts.family_names().map(Into::into).collect();
    // Apple's has a box for every character.
    names.retain(|n| !n.contains("LastResort"));
    names.sort_by_key(|n| (!n.starts_with("Noto Sans"), !n.contains("Sans"), !n.starts_with("Noto"), n.clone()));
    names.into_iter().filter_map(|n| {
        let face = fonts.family_by_name(&n)?.default_font()?.clone();
        let data = face.load(Some(&mut files))?;
        Some((n, face, data))
    }).collect()
}

/// Whether egui can draw what the font has for `c`; Apple's newest fonts keep their shapes in a way it can't.
fn draws(face: &FontInfo, data: &[u8], c: char) -> bool {
    use skrifa::{instance::Size, FontRef, GlyphId, MetadataProvider};
    let Some(glyph) = face.charmap_index().charmap(data).and_then(|m| m.map(c)).filter(|g| *g != 0).map(GlyphId::new) else { return false };
    FontRef::from_index(data, face.index()).is_ok_and(|f| {
        f.outline_glyphs().get(glyph).is_some() || f.color_glyphs().get(glyph).is_some() || f.bitmap_strikes().glyph_for_size(Size::unscaled(), glyph).is_some()
    })
}

/// egui's own search, with its slow part done ahead in the background: it opens each family the first time it gets to it, which
/// stopped the screen for a tenth of a second at the first unusual character.
pub fn system() -> std::sync::Arc<dyn FontProvider> {
    let fonts = std::sync::Arc::new(egui_system_font_provider::SystemFontProvider::new());
    let ahead = fonts.clone();
    // No font has this character, so it goes through them all.
    std::thread::spawn(move || ahead.font_for(&FallbackRequest { cluster: "\u{10FFFF}", family: &eframe::egui::FontFamily::Proportional }));
    fonts
}

impl FontProvider for AnyFont {
    fn font_for(&self, ask: &FallbackRequest<'_>) -> Option<FontInsert> {
        let c = ask.cluster.chars().next()?;
        let Some((name, face, data)) = ALL.iter().find(|(_, face, data)| draws(face, data.as_ref(), c)) else {
            eprintln!("fonts: nothing here draws U+{:04X}", c as u32);
            return None;
        };
        Some(FontInsert { name: format!("any:{name}"), data: FontData::from_blob(data.clone().into_raw_parts().0, face.index()), families: vec![] })
    }
}

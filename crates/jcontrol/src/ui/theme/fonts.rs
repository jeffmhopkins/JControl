//! The window's type: Figtree for text and Geist Mono for fingerprints.
//!
//! Both are OFL-1.1 fonts shipped as assets (`assets/fonts/`, with their licences), as
//! ADR-0016 allows. egui's default fonts are off, so these are the only fonts the window has.

use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily, FontId};

/// Figtree weights the window uses, as named egui families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Weight {
    /// 400: body text.
    Regular,
    /// 500: row keys.
    Medium,
    /// 600: buttons and rail labels.
    SemiBold,
    /// 800: page titles.
    ExtraBold,
}

const REGULAR: &str = "Figtree-Regular";
const MEDIUM: &str = "Figtree-Medium";
const SEMIBOLD: &str = "Figtree-SemiBold";
const EXTRABOLD: &str = "Figtree-ExtraBold";
const MONO: &str = "GeistMono-Regular";

impl Weight {
    fn name(self) -> &'static str {
        match self {
            Weight::Regular => REGULAR,
            Weight::Medium => MEDIUM,
            Weight::SemiBold => SEMIBOLD,
            Weight::ExtraBold => EXTRABOLD,
        }
    }

    fn family(self) -> FontFamily {
        match self {
            Weight::Regular => FontFamily::Proportional,
            other => FontFamily::Name(other.name().into()),
        }
    }
}

/// Figtree at a size and weight.
pub(crate) fn figtree(size: f32, weight: Weight) -> FontId {
    FontId::new(size, weight.family())
}

/// Geist Mono at a size.
pub(crate) fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// The font definitions: each Figtree weight is its own family, falling back to Regular and
/// then Geist Mono for a glyph it lacks.
pub(crate) fn definitions() -> FontDefinitions {
    let mut defs = FontDefinitions::empty();
    let files: [(&str, &'static [u8]); 5] = [
        (
            REGULAR,
            include_bytes!("../../../assets/fonts/Figtree-Regular.ttf"),
        ),
        (
            MEDIUM,
            include_bytes!("../../../assets/fonts/Figtree-Medium.ttf"),
        ),
        (
            SEMIBOLD,
            include_bytes!("../../../assets/fonts/Figtree-SemiBold.ttf"),
        ),
        (
            EXTRABOLD,
            include_bytes!("../../../assets/fonts/Figtree-ExtraBold.ttf"),
        ),
        (
            MONO,
            include_bytes!("../../../assets/fonts/GeistMono-Regular.ttf"),
        ),
    ];
    for (name, bytes) in files {
        defs.font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    defs.families.insert(
        FontFamily::Proportional,
        vec![REGULAR.to_owned(), MONO.to_owned()],
    );
    defs.families.insert(
        FontFamily::Monospace,
        vec![MONO.to_owned(), REGULAR.to_owned()],
    );
    for weight in [Weight::Medium, Weight::SemiBold, Weight::ExtraBold] {
        defs.families.insert(
            weight.family(),
            vec![
                weight.name().to_owned(),
                REGULAR.to_owned(),
                MONO.to_owned(),
            ],
        );
    }
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_family_resolves_to_loaded_fonts() {
        let defs = definitions();
        for weight in [
            Weight::Regular,
            Weight::Medium,
            Weight::SemiBold,
            Weight::ExtraBold,
        ] {
            let chain = defs.families.get(&weight.family()).expect("family");
            assert_eq!(chain.first().map(String::as_str), Some(weight.name()));
            for name in chain {
                assert!(defs.font_data.contains_key(name), "{name} is not loaded");
            }
        }
        let mono_chain = defs.families.get(&FontFamily::Monospace).expect("mono");
        assert_eq!(mono_chain.first().map(String::as_str), Some(MONO));
    }

    #[test]
    fn the_fonts_are_truetype() {
        for data in definitions().font_data.values() {
            let bytes: &[u8] = (*data.font).as_ref();
            assert_eq!(bytes.get(..4), Some(&[0u8, 1, 0, 0][..]));
        }
    }
}

//! Per-PC colours and the fingerprint's colour squares.
//!
//! Each PC gets its own colour everywhere it appears: the layout, the tray, lists and
//! transfers (design/gui-decisions.md, decision 1). The colour comes from the PC's
//! fingerprint, so both PCs of a pairing that see the same set of PCs pick the same colours.
//! The four colour squares beside a fingerprint come from its four bytes (decision 3).

use eframe::egui::Color32;

/// The PC colours, in slot order. The first four are the mockup's.
pub(crate) const PC_COLOURS: [Color32; 8] = [
    Color32::from_rgb(0x0a, 0x5c, 0xff), // blue
    Color32::from_rgb(0xff, 0xb4, 0x00), // amber
    Color32::from_rgb(0x00, 0xa0, 0x5a), // green
    Color32::from_rgb(0xe6, 0x26, 0x1f), // red
    Color32::from_rgb(0x8b, 0x5c, 0xf6), // violet
    Color32::from_rgb(0x0e, 0xa5, 0xb7), // teal
    Color32::from_rgb(0xe8, 0x3e, 0x8c), // pink
    Color32::from_rgb(0xf9, 0x73, 0x16), // orange
];

/// A fingerprint as it is shown: two groups of four upper-case hex characters.
pub(crate) fn format_fingerprint(bytes: [u8; 4]) -> String {
    format!(
        "{:02X}{:02X} {:02X}{:02X}",
        bytes[0], bytes[1], bytes[2], bytes[3]
    )
}

/// The four colour squares of a fingerprint: hue from each byte, as in the mockup
/// (`hsl(byte × 1.41, 70%, 50%)`).
pub(crate) fn fingerprint_squares(bytes: [u8; 4]) -> [Color32; 4] {
    bytes.map(|b| hsl(f32::from(b) * 1.41, 0.70, 0.50))
}

/// The colour of each PC, in the order given. `fingerprints` holds every PC shown together,
/// this one included. A PC's preferred slot comes from its fingerprint; when two PCs want the
/// same slot, the one whose fingerprint sorts first keeps it and the other takes the next
/// free one. With more PCs than colours, the slots repeat.
pub(crate) fn pc_colours(fingerprints: &[[u8; 4]]) -> Vec<Color32> {
    let n = PC_COLOURS.len();
    let mut order: Vec<usize> = (0..fingerprints.len()).collect();
    order.sort_by_key(|&i| fingerprints.get(i).copied());
    let mut slot_of = vec![0usize; fingerprints.len()];
    let mut taken = vec![false; n];
    for (k, &i) in order.iter().enumerate() {
        if k % n == 0 {
            taken.iter_mut().for_each(|t| *t = false);
        }
        let fp = fingerprints.get(i).copied().unwrap_or_default();
        let preferred = usize::from(fp[0] ^ fp[1] ^ fp[2] ^ fp[3]) % n;
        let slot = (0..n)
            .map(|step| (preferred + step) % n)
            .find(|&s| !taken.get(s).copied().unwrap_or(true))
            .unwrap_or(preferred);
        if let Some(t) = taken.get_mut(slot) {
            *t = true;
        }
        if let Some(s) = slot_of.get_mut(i) {
            *s = slot;
        }
    }
    slot_of
        .into_iter()
        .map(|s| PC_COLOURS.get(s).copied().unwrap_or(PC_COLOURS[0]))
        .collect()
}

/// An HSL colour: hue in degrees, saturation and lightness from 0 to 1.
pub(crate) fn hsl(hue: f32, saturation: f32, lightness: f32) -> Color32 {
    let h = hue.rem_euclid(360.0) / 60.0;
    let c = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h {
        h if h < 1.0 => (c, x, 0.0),
        h if h < 2.0 => (x, c, 0.0),
        h if h < 3.0 => (0.0, c, x),
        h if h < 4.0 => (0.0, x, c),
        h if h < 5.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = lightness - c / 2.0;
    let to8 = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(to8(r), to8(g), to8(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_a_fingerprint() {
        assert_eq!(format_fingerprint([0x5b, 0x20, 0xe7, 0xd1]), "5B20 E7D1");
        assert_eq!(format_fingerprint([0, 1, 2, 0xff]), "0001 02FF");
    }

    #[test]
    fn squares_follow_the_mockup_formula() {
        // hsl(0, 70%, 50%) is the mockup's square for a 0x00 byte.
        let sq = fingerprint_squares([0, 0, 0, 0]);
        assert_eq!(sq[0], Color32::from_rgb(217, 38, 38));
        // Different bytes give different squares.
        let sq = fingerprint_squares([0x10, 0x40, 0x80, 0xc0]);
        assert_ne!(sq[0], sq[1]);
        assert_ne!(sq[2], sq[3]);
    }

    #[test]
    fn hsl_hits_the_primaries() {
        assert_eq!(hsl(0.0, 1.0, 0.5), Color32::from_rgb(255, 0, 0));
        assert_eq!(hsl(120.0, 1.0, 0.5), Color32::from_rgb(0, 255, 0));
        assert_eq!(hsl(240.0, 1.0, 0.5), Color32::from_rgb(0, 0, 255));
        assert_eq!(hsl(360.0, 1.0, 0.5), Color32::from_rgb(255, 0, 0));
    }

    #[test]
    fn pc_colours_are_distinct_and_order_free() {
        let a = [0x5b, 0x20, 0xe7, 0xd1];
        let b = [0xa4, 0x1e, 0x0c, 0x97];
        let c = [0x3c, 0x88, 0xf0, 0x6a];
        let one = pc_colours(&[a, b, c]);
        assert_eq!(one.len(), 3);
        assert_ne!(one[0], one[1]);
        assert_ne!(one[1], one[2]);
        assert_ne!(one[0], one[2]);
        // The other PC lists the same set in another order and gets the same colours.
        let two = pc_colours(&[c, a, b]);
        assert_eq!(two, vec![one[2], one[0], one[1]]);
    }

    #[test]
    fn pc_colours_survive_a_slot_clash() {
        // Both prefer slot 0 (xor of bytes is 0).
        let one = pc_colours(&[[0, 0, 0, 0], [1, 1, 1, 1]]);
        assert_ne!(one[0], one[1]);
    }

    #[test]
    fn more_pcs_than_colours_repeat_slots() {
        let fps: Vec<[u8; 4]> = (0u8..10).map(|i| [i, 0, 0, 0]).collect();
        assert_eq!(pc_colours(&fps).len(), 10);
    }
}

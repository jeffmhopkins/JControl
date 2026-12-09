//! Per-PC colours.
//!
//! Each PC gets its own colour everywhere it appears: the layout, the tray, lists and
//! transfers (docs/design/gui-decisions.md, decision 1). The colour comes from the PC's
//! fingerprint, so both PCs of a pairing that see the same set of PCs pick the same colours.
//! The fingerprint's four colour squares come from `jc-net` (decision 3), not from here.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_a_fingerprint() {
        assert_eq!(format_fingerprint([0x5b, 0x20, 0xe7, 0xd1]), "5B20 E7D1");
        assert_eq!(format_fingerprint([0, 1, 2, 0xff]), "0001 02FF");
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

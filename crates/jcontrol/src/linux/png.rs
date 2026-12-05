//! A minimal PNG encoder, for the PC colour squares in the tray menu: dbusmenu takes an
//! item's icon as PNG bytes. It writes uncompressed (stored) deflate blocks, which every PNG
//! reader accepts, so no image or compression crate is needed for a few 16-pixel squares.

use crate::tray::icon::Rgba;

/// The PNG file signature.
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
/// The largest stored deflate block.
const MAX_STORED: usize = 0xffff;

/// Encodes `img` as an 8-bit RGBA PNG.
pub(crate) fn encode(img: &Rgba) -> Vec<u8> {
    let row = img.size as usize * 4;
    let mut raw = Vec::with_capacity((row + 1) * img.size as usize);
    for line in img.pixels.chunks(row) {
        raw.push(0); // filter type: none
        raw.extend_from_slice(line);
    }
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&img.size.to_be_bytes());
    ihdr.extend_from_slice(&img.size.to_be_bytes());
    // Bit depth 8, colour type 6 (RGBA), deflate, adaptive filtering, no interlace.
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);

    let mut out = SIGNATURE.to_vec();
    chunk(&mut out, *b"IHDR", &ihdr);
    chunk(&mut out, *b"IDAT", &zlib_stored(&raw));
    chunk(&mut out, *b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    let start = out.len();
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let crc = crc32(out.get(start..).unwrap_or_default());
    out.extend_from_slice(&crc.to_be_bytes());
}

/// `data` in a zlib stream of stored deflate blocks.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01]; // deflate, 32 KiB window, no dictionary, fastest
    let mut blocks = data.chunks(MAX_STORED).peekable();
    if blocks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(block) = blocks.next() {
        let last = u8::from(blocks.peek().is_none());
        // `chunks(MAX_STORED)` keeps every block's length within 16 bits.
        let len = u16::try_from(block.len()).unwrap_or(u16::MAX);
        out.push(last);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::icon::square;

    #[test]
    fn checksums_match_their_reference_values() {
        // The check values of CRC-32 and Adler-32 for "123456789", and Wikipedia's example.
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }

    #[test]
    fn a_square_encodes_as_a_well_formed_png() {
        let img = square(16, [255, 180, 0]);
        let png = encode(&img);
        assert_eq!(png[..8], SIGNATURE);
        // IHDR first, 13 bytes, 16 × 16, RGBA.
        assert_eq!(png[8..16], [0, 0, 0, 13, b'I', b'H', b'D', b'R']);
        assert_eq!(png[16..24], [0, 0, 0, 16, 0, 0, 0, 16]);
        assert_eq!(png[24..26], [8, 6]);
        // IEND last, with its fixed CRC.
        assert_eq!(
            png[png.len() - 12..],
            [0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82]
        );
        // The IDAT holds every row, each behind its filter byte, uncompressed.
        let raw = (16 * 4 + 1) * 16;
        let idat_len = u32::from_be_bytes([png[33], png[34], png[35], png[36]]) as usize;
        assert_eq!(idat_len, 2 + 5 + raw + 4);
        assert_eq!(png[37..41], *b"IDAT");
        let row0 = &png[41 + 2 + 5..][..1 + 16 * 4];
        assert_eq!(row0[0], 0);
        assert_eq!(row0[1..5], img.pixels[..4]);
    }

    #[test]
    fn large_data_splits_into_stored_blocks() {
        let data = vec![7u8; MAX_STORED + 10];
        let z = zlib_stored(&data);
        assert_eq!(z[2], 0); // first block, not last
        assert_eq!(z.len(), 2 + 2 * 5 + data.len() + 4);
        assert_eq!(z[2 + 5 + MAX_STORED], 1); // second block is the last
        assert_eq!(
            zlib_stored(&[]),
            [0x78, 0x01, 1, 0, 0, 0xff, 0xff, 0, 0, 0, 1]
        );
    }
}

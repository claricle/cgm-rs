//! A minimal PNG encoder for eikogram raster payloads.
//!
//! The Eikogram Drawing Model carries embedded rasters as opaque PNG or
//! JPEG payload handles. The CGM raster sources decoded by the projection
//! (CELL ARRAY colours and PATTERN TABLE tiles) are RGB pixel grids, so
//! this module writes an 8-bit RGB PNG using stored (uncompressed) deflate
//! blocks — dependency-free, deterministic, and valid for every PNG
//! decoder.

const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn zlib_store(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    if raw.is_empty() {
        // A single final empty stored block.
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
        for (index, block) in chunks.iter().enumerate() {
            let final_block = index + 1 == chunks.len();
            out.push(u8::from(final_block));
            let len = block.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(block);
        }
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

/// Encode an 8-bit RGB PNG from row-major pixels.
pub(crate) fn encode_rgb(width: u32, height: u32, pixels: &[[u8; 3]]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((width as usize * 3 + 1) * height as usize);
    for row in 0..height as usize {
        raw.push(0); // filter: None
        for column in 0..width as usize {
            let pixel = pixels
                .get(row * width as usize + column)
                .copied()
                .unwrap_or([0, 0, 0]);
            raw.extend_from_slice(&pixel);
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(&SIGNATURE);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib_store(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_encoder_writes_a_png_signature_and_chunks() {
        let png = encode_rgb(2, 2, &[[255, 0, 0], [0, 255, 0], [0, 0, 255], [1, 2, 3]]);
        assert_eq!(&png[..8], &SIGNATURE);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[37..41], b"IDAT");
        assert!(png.windows(4).any(|w| w == b"IEND"));
        // Width and height big-endian in IHDR data.
        assert_eq!(&png[16..20], &2u32.to_be_bytes());
        assert_eq!(&png[20..24], &2u32.to_be_bytes());
        // CRC of IHDR is stable.
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }
}

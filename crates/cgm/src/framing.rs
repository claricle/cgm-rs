//! The binary element framing and the precision machinery.
//!
//! Every element carries a two-octet header word: the top two bits are the
//! element class, the next six bits the element identifier, and the low
//! octet the parameter-list length. A parameter list whose length is even
//! and no greater than 254 uses the short form, with the length in the low
//! octet of the header; otherwise the low octet holds `0xFF` and the next
//! two octets hold the length as a big-endian word. An odd-length parameter
//! list is followed by one pad octet so the next element begins on an even
//! boundary; the pad octet is not counted in the declared length.
//!
//! The precision state governs how parameter bytes are read: the integer,
//! real, index and colour precisions are switchable during a stream, and
//! every reader and writer below honours the current state.

use crate::error::ParseError;

/// The element classes the header encodes in two bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementClass {
    Delimiter,
    MetafileDescriptor,
    PictureDescriptor,
    Control,
}

impl ElementClass {
    pub fn from_bits(bits: u8) -> Self {
        match bits & 0b11 {
            0b00 => Self::Delimiter,
            0b01 => Self::MetafileDescriptor,
            0b10 => Self::PictureDescriptor,
            _ => Self::Control,
        }
    }

    pub fn bits(self) -> u8 {
        match self {
            Self::Delimiter => 0b00,
            Self::MetafileDescriptor => 0b01,
            Self::PictureDescriptor => 0b10,
            Self::Control => 0b11,
        }
    }
}

/// A decoded element header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementHeader {
    pub class: ElementClass,
    pub id: u8,
    /// The declared parameter-list length, in bytes, excluding any pad octet
    /// that follows an odd-length list.
    pub length: usize,
    /// Whether the long form was used.
    pub long_form: bool,
    /// The size of the header itself: 2 octets short form, 4 octets long.
    pub header_len: usize,
}

impl ElementHeader {
    /// Decode a header from the start of `bytes`.
    pub fn decode(bytes: &[u8], offset: usize) -> Result<Self, ParseError> {
        let first = *bytes.first().ok_or(ParseError::UnexpectedEof {
            offset,
            needed: "an element header",
        })?;
        let second = *bytes.get(1).ok_or(ParseError::UnexpectedEof {
            offset,
            needed: "an element header",
        })?;
        let class = ElementClass::from_bits(first >> 6);
        let id = first & 0x3F;
        let length_octet = second;
        if length_octet != 0xFF {
            Ok(Self {
                class,
                id,
                length: length_octet as usize,
                long_form: false,
                header_len: 2,
            })
        } else {
            let hi = *bytes.get(2).ok_or(ParseError::UnexpectedEof {
                offset,
                needed: "a long-form length",
            })?;
            let lo = *bytes.get(3).ok_or(ParseError::UnexpectedEof {
                offset,
                needed: "a long-form length",
            })?;
            let length = u16::from_be_bytes([hi, lo]);
            Ok(Self {
                class,
                id,
                length: length as usize,
                long_form: true,
                header_len: 4,
            })
        }
    }

    /// Encode a header, choosing the short form when the length is even and
    /// no greater than 254.
    pub fn encode(class: ElementClass, id: u8, length: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(4);
        out.push((class.bits() << 6) | (id & 0x3F));
        if length <= 254 && length.is_multiple_of(2) {
            out.push(length as u8);
        } else {
            out.push(0xFF);
            out.extend_from_slice(&(length as u16).to_be_bytes());
        }
        out
    }
}

/// How real parameters are encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    /// 16.16 fixed-point, four octets.
    Fixed16_16,
    /// 32.32 fixed-point, eight octets.
    Fixed32_32,
    /// IEEE 754 single precision, four octets.
    Float32,
    /// IEEE 754 double precision, eight octets.
    Float64,
}

/// The precision state that governs parameter decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrecisionState {
    pub integer_bytes: u8,
    pub real: Precision,
    pub index_bytes: u8,
    pub colour_bytes: u8,
    pub colour_index_bytes: u8,
}

impl Default for PrecisionState {
    fn default() -> Self {
        Self {
            integer_bytes: 2,
            real: Precision::Fixed16_16,
            index_bytes: 1,
            colour_bytes: 1,
            colour_index_bytes: 1,
        }
    }
}

impl PrecisionState {
    pub fn read_int(&self, bytes: &[u8], offset: usize) -> Result<i64, ParseError> {
        read_signed(bytes, self.integer_bytes, offset)
    }

    pub fn read_index(&self, bytes: &[u8], offset: usize) -> Result<i64, ParseError> {
        read_unsigned(bytes, self.index_bytes, offset)
    }

    pub fn read_colour(&self, bytes: &[u8], offset: usize) -> Result<i64, ParseError> {
        read_unsigned(bytes, self.colour_bytes, offset)
    }

    pub fn read_colour_index(&self, bytes: &[u8], offset: usize) -> Result<i64, ParseError> {
        read_unsigned(bytes, self.colour_index_bytes, offset)
    }

    pub fn read_real(&self, bytes: &[u8], offset: usize) -> Result<f64, ParseError> {
        let width = match self.real {
            Precision::Fixed16_16 | Precision::Float32 => 4,
            Precision::Fixed32_32 | Precision::Float64 => 8,
        };
        if bytes.len() < width {
            return Err(ParseError::UnexpectedEof {
                offset,
                needed: "a real parameter",
            });
        }
        let value = match self.real {
            Precision::Fixed16_16 => {
                let raw = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                f64::from(raw) / 65536.0
            }
            Precision::Fixed32_32 => {
                let raw = i64::from_be_bytes([
                    bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
                ]);
                raw as f64 / 4_294_967_296.0
            }
            Precision::Float32 => {
                f64::from(f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            Precision::Float64 => f64::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]),
        };
        Ok(value)
    }
}

/// Read a signed big-endian integer of `width` octets.
pub fn read_signed(bytes: &[u8], width: u8, offset: usize) -> Result<i64, ParseError> {
    let width = width as usize;
    if width == 0 || width > 8 || bytes.len() < width {
        return Err(ParseError::UnexpectedEof {
            offset,
            needed: "an integer parameter",
        });
    }
    let mut value: i64 = 0;
    for &byte in &bytes[..width] {
        value = (value << 8) | i64::from(byte);
    }
    // Sign-extend from the top bit of the top octet.
    let shift = 64 - 8 * width as u32;
    Ok((value << shift) >> shift)
}

/// Read an unsigned big-endian integer of `width` octets.
pub fn read_unsigned(bytes: &[u8], width: u8, offset: usize) -> Result<i64, ParseError> {
    let width = width as usize;
    if width == 0 || width > 8 || bytes.len() < width {
        return Err(ParseError::UnexpectedEof {
            offset,
            needed: "an unsigned parameter",
        });
    }
    let mut value: i64 = 0;
    for &byte in &bytes[..width] {
        value = (value << 8) | i64::from(byte);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_form_headers_round_trip() {
        let bytes = ElementHeader::encode(ElementClass::Delimiter, 0x0F, 8);
        let header = ElementHeader::decode(&bytes, 0).unwrap();
        assert_eq!(header.class, ElementClass::Delimiter);
        assert_eq!(header.id, 0x0F);
        assert_eq!(header.length, 8);
        assert!(!header.long_form);
    }

    #[test]
    fn odd_lengths_use_the_long_form_with_padding() {
        let bytes = ElementHeader::encode(ElementClass::Control, 0x21, 7);
        assert_eq!(bytes[1], 0xFF);
        let header = ElementHeader::decode(&bytes, 0).unwrap();
        assert_eq!(header.length, 7);
        assert!(header.long_form);
        assert_eq!(header.header_len, 4);
    }

    #[test]
    fn long_lists_use_the_long_form() {
        let bytes = ElementHeader::encode(ElementClass::PictureDescriptor, 0x02, 300);
        let header = ElementHeader::decode(&bytes, 0).unwrap();
        assert_eq!(header.length, 300);
        assert!(header.long_form);
    }

    #[test]
    fn signed_readers_sign_extend() {
        assert_eq!(read_signed(&[0xFF], 1, 0).unwrap(), -1);
        assert_eq!(read_signed(&[0x80, 0x00], 2, 0).unwrap(), -32_768);
        assert_eq!(read_signed(&[0x7F, 0xFF], 2, 0).unwrap(), 32_767);
    }

    #[test]
    fn unsigned_readers_do_not_sign_extend() {
        assert_eq!(read_unsigned(&[0xFF], 1, 0).unwrap(), 255);
        assert_eq!(read_unsigned(&[0xFF, 0xFF], 2, 0).unwrap(), 65_535);
    }

    #[test]
    fn fixed_point_reals_decode_by_their_precision() {
        let state = PrecisionState::default();
        // 1.5 in 16.16 fixed point.
        let bytes = [0x00, 0x01, 0x80, 0x00];
        assert_eq!(state.read_real(&bytes, 0).unwrap(), 1.5);
        let float_state = PrecisionState {
            real: Precision::Float32,
            ..Default::default()
        };
        let bytes = [0x3F, 0xC0, 0x00, 0x00];
        assert_eq!(float_state.read_real(&bytes, 0).unwrap(), 1.5);
    }

    #[test]
    fn truncated_inputs_are_typed_errors() {
        assert!(matches!(
            ElementHeader::decode(&[], 0),
            Err(ParseError::UnexpectedEof { .. })
        ));
        assert!(matches!(
            ElementHeader::decode(&[0x00, 0xFF, 0x01], 0),
            Err(ParseError::UnexpectedEof { .. })
        ));
    }
}

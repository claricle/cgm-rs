//! The binary element framing, a faithful port of `Cgm::Binary::Parser`
//! in the eikogram/eikogram-cgm-ruby gem — the ISO/IEC 8632-3 rules the gem's specs
//! pin octet by octet.
//!
//! The 16-bit header word carries the element class in bits 15 to 12,
//! the identifier in bits 11 to 5, and the short-form parameter length
//! in bits 4 to 0. A short-form length of 31 announces the long form:
//! one or more partition words follow, each of which carries a
//! continuation bit in bit 15 and a partition length in bits 14 to 0.
//! Each partition holds its length in parameter octets followed by one
//! null pad octet when that length is odd, and the element's parameter
//! list is the concatenation of the partitions without their padding.

use crate::error::ParseError;

/// The parameter length in a short-form header that announces the long form.
pub const LONG_FORM: u16 = 31;

/// The continuation bit of a partition word.
pub const CONTINUATION: u16 = 0x8000;

/// The partition-length mask of a partition word.
pub const PARTITION_LENGTH: u16 = 0x7FFF;

/// The names of the element classes the header's four class bits encode
/// (ISO/IEC 8632-1 clause 9), as the gem's catalogue states them.
pub const CLASS_NAMES: [&str; 8] = [
    "Delimiter",
    "Metafile descriptor",
    "Picture descriptor",
    "Control",
    "Graphical primitive",
    "Attribute",
    "Escape",
    "External",
];

/// A decoded element header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementHeader {
    /// The class in bits 15 to 12; the standard defines classes 0 to 7.
    pub class: u8,
    /// The identifier in bits 11 to 5.
    pub id: u8,
    /// The short-form length in bits 4 to 0, when the header is short form.
    pub length: u8,
    /// Whether the header announces the long form.
    pub long_form: bool,
}

impl ElementHeader {
    /// Decode a header from the two octets at the start of `bytes`.
    pub fn decode(bytes: &[u8], offset: usize) -> Result<Self, ParseError> {
        if bytes.len() < 2 {
            return Err(ParseError::UnexpectedEof {
                offset,
                needed: "an element header",
            });
        }
        let header = u16::from_be_bytes([bytes[0], bytes[1]]);
        let class = (header >> 12) as u8;
        let id = ((header >> 5) & 0x7F) as u8;
        let length = (header & 0x1F) as u8;
        Ok(Self {
            class,
            id,
            length,
            long_form: length == LONG_FORM as u8,
        })
    }

    /// Encode a header word. A short-form length must be 30 or less; the
    /// long form is announced with [`LONG_FORM`].
    pub fn encode(class: u8, id: u8, length: u8) -> Vec<u8> {
        let header = ((u16::from(class)) << 12) | ((u16::from(id) & 0x7F) << 5) | u16::from(length);
        header.to_be_bytes().to_vec()
    }

    /// Encode a long-form announcement header.
    pub fn encode_long(class: u8, id: u8) -> Vec<u8> {
        Self::encode(class, id, LONG_FORM as u8)
    }
}

/// One parameter partition: its data span and whether more follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partition {
    /// The span of the partition's parameter octets.
    pub data: crate::model::Span,
    /// Whether the partition's word set the continuation bit.
    pub continues: bool,
}

/// Read one partition word at `position` and the parameter octets after
/// it. Returns the partition and the position just past its padding.
pub fn read_partition(
    bytes: &[u8],
    offset: usize,
    position: usize,
) -> Result<(Partition, usize), ParseError> {
    if position + 2 > bytes.len() {
        return Err(ParseError::TruncatedParameters {
            offset,
            declared: 2,
        });
    }
    let word = u16::from_be_bytes([bytes[position], bytes[position + 1]]);
    let length = usize::from(word & PARTITION_LENGTH);
    let data_start = position + 2;
    if data_start + length > bytes.len() {
        return Err(ParseError::TruncatedParameters {
            offset,
            declared: length,
        });
    }
    let element_end = data_start + length + (length % 2);
    if element_end > bytes.len() {
        return Err(ParseError::UnexpectedEof {
            offset,
            needed: "the pad octet of an odd-length partition",
        });
    }
    Ok((
        Partition {
            data: crate::model::Span {
                offset: data_start,
                len: length,
            },
            continues: word & CONTINUATION != 0,
        },
        element_end,
    ))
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

    /// The gem's octet-literal assertion: `10 A6` frames a metafile
    /// descriptor whose class is 1, whose identifier is 5, and whose
    /// short-form length is 6.
    #[test]
    fn the_header_word_matches_the_gem_octet_literal() {
        let header = ElementHeader::decode(&[0x10, 0xA6], 0).unwrap();
        assert_eq!(header.class, 1);
        assert_eq!(header.id, 5);
        assert_eq!(header.length, 6);
        assert!(!header.long_form);
    }

    #[test]
    fn short_form_headers_round_trip() {
        let bytes = ElementHeader::encode(0, 1, 8);
        let header = ElementHeader::decode(&bytes, 0).unwrap();
        assert_eq!(header.class, 0);
        assert_eq!(header.id, 1);
        assert_eq!(header.length, 8);
        assert!(!header.long_form);
    }

    #[test]
    fn the_maximum_short_form_length_stays_short() {
        let header = ElementHeader::decode(&ElementHeader::encode(3, 4, 30), 0).unwrap();
        assert_eq!(header.length, 30);
        assert!(!header.long_form);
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
    }

    #[test]
    fn a_partition_reads_its_data_span_and_continuation() {
        let mut bytes = ElementHeader::encode_long(3, 4);
        // One partition of two octets, no continuation.
        bytes.extend_from_slice(&2u16.to_be_bytes());
        bytes.extend_from_slice(&[0xAA, 0xBB]);
        let (partition, end) = read_partition(&bytes, 0, 2).unwrap();
        assert_eq!(partition.data, crate::model::Span { offset: 4, len: 2 });
        assert!(!partition.continues);
        assert_eq!(end, bytes.len());
    }
}

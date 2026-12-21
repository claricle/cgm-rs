//! The document model: a walkable element list over the raw bytes.

use crate::error::ParseError;
use crate::framing::{read_partition, ElementHeader, LONG_FORM};

/// A byte range in the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub offset: usize,
    pub len: usize,
}

/// Which ISO/IEC 8632 encoding a document was parsed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// The binary encoding (ISO/IEC 8632-3).
    Binary,
    /// The clear-text encoding (ISO/IEC 8632-4).
    ClearText,
}

/// One framed element: its class and identifier, the byte span of the
/// whole element, and the parameter partitions it is built from. A
/// short-form element has no partition words and one implicit span of
/// its short-form bytes; a long-form element has one partition per
/// partition word. The parameter octets stay in the document's input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    /// The class in bits 15 to 12 of the header word.
    pub class: u8,
    /// The identifier in bits 11 to 5 of the header word.
    pub id: u8,
    /// The whole element: header, partition words, data, and padding.
    pub span: Span,
    /// The parameter octets of each partition, padding excluded.
    pub partitions: Vec<Span>,
    pub long_form: bool,
    /// The canonical binary parameter octets of an element parsed from a
    /// non-binary encoding. Binary documents leave this empty and read
    /// their parameter octets from the document input through the
    /// partitions.
    encoded_params: Option<Vec<u8>>,
}

impl Element {
    /// Construct an element parsed from clear text whose parameter list is
    /// the canonical binary octets `params`.
    pub(crate) fn from_cleartext(class: u8, id: u8, span: Span, params: Vec<u8>) -> Self {
        Element {
            class,
            id,
            span,
            partitions: Vec::new(),
            long_form: false,
            encoded_params: Some(params),
        }
    }

    /// The element's parameter list: the concatenation of its
    /// partitions without their padding, mirroring the gem's frame data.
    /// For an element parsed from clear text this is the canonical binary
    /// parameter list the clear-text decoder produced.
    pub fn params(&self, input: &[u8]) -> Vec<u8> {
        if let Some(params) = &self.encoded_params {
            return params.clone();
        }
        let mut out = Vec::new();
        for partition in &self.partitions {
            out.extend_from_slice(&input[partition.offset..partition.offset + partition.len]);
        }
        out
    }
}

/// A parsed CGM stream: either the binary encoding (with byte-identical
/// round trips) or clear text (whose input is the clear-text source and
/// whose elements carry the canonical binary parameter lists).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    input: Vec<u8>,
    elements: Vec<Element>,
    encoding: Encoding,
}

impl Document {
    /// Frame every element in `bytes`, following the ISO/IEC 8632-3 rules
    /// the eikogram/eikogram-cgm-ruby gem pins: the header short form, the long form
    /// with its partition words and continuation bit, and the one pad
    /// octet after each odd-length parameter list. Only the framing is
    /// validated here; the catalogue names and typed decoding are the
    /// next slice.
    pub fn parse(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut elements = Vec::new();
        let mut cursor = 0usize;
        while cursor < bytes.len() {
            let header = ElementHeader::decode(&bytes[cursor..], cursor)?;
            let mut partitions = Vec::new();

            let element_end = if header.long_form {
                let mut position = cursor + 2;
                loop {
                    let (partition, next) = read_partition(bytes, cursor, position)?;
                    let continues = partition.continues;
                    partitions.push(partition.data);
                    position = next;
                    if !continues {
                        break;
                    }
                }
                position
            } else {
                let length = usize::from(header.length);
                let data_start = cursor + 2;
                if header.length as u16 == LONG_FORM {
                    return Err(ParseError::TruncatedParameters {
                        offset: cursor,
                        declared: 2,
                    });
                }
                if data_start + length > bytes.len() {
                    return Err(ParseError::TruncatedParameters {
                        offset: cursor,
                        declared: length,
                    });
                }
                // An odd-length parameter list is followed by one pad
                // octet so the next element begins on an even boundary.
                let end = data_start + length + (length % 2);
                if end > bytes.len() {
                    return Err(ParseError::UnexpectedEof {
                        offset: data_start + length,
                        needed: "the pad octet of an odd-length parameter list",
                    });
                }
                partitions.push(Span {
                    offset: data_start,
                    len: length,
                });
                end
            };
            elements.push(Element {
                class: header.class,
                id: header.id,
                span: Span {
                    offset: cursor,
                    len: element_end - cursor,
                },
                partitions,
                long_form: header.long_form,
                encoded_params: None,
            });
            cursor = element_end;
        }
        Ok(Self {
            input: bytes.to_vec(),
            elements,
            encoding: Encoding::Binary,
        })
    }

    /// Parse a CGM metafile in the clear-text encoding (ISO/IEC 8632-4).
    ///
    /// The returned document is the same element model as a binary
    /// document: each element carries the canonical binary parameter list
    /// that the clear-text decoder derived with the same precision
    /// machinery, and [`Document::to_bytes`] still returns the original
    /// clear-text source byte for byte.
    ///
    /// # Errors
    ///
    /// Returns a typed [`crate::cleartext::ClearTextError`] naming the
    /// cause and the byte offset when the text is malformed.
    pub fn parse_cleartext(bytes: &[u8]) -> Result<Self, crate::cleartext::ClearTextError> {
        crate::cleartext::parse(bytes)
    }

    /// Serialize this document (binary or clear-text) to canonical
    /// clear-text bytes.
    ///
    /// # Errors
    ///
    /// Returns a typed error when a parameter list cannot be decoded for
    /// rendering.
    pub fn to_cleartext(&self) -> Result<Vec<u8>, crate::cleartext::ClearTextError> {
        crate::cleartext::serialize(self)
    }

    /// Construct a document parsed from clear text. Each element carries
    /// its canonical binary parameters in its encoded parameter field.
    pub(crate) fn from_cleartext(input: Vec<u8>, elements: Vec<Element>) -> Self {
        Self {
            input,
            elements,
            encoding: Encoding::ClearText,
        }
    }

    pub fn elements(&self) -> &[Element] {
        &self.elements
    }

    /// The encoding this document was parsed from.
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// The raw input bytes. Round-trips are byte-identical by construction:
    /// the document never re-serializes what it parsed.
    pub fn to_bytes(&self) -> &[u8] {
        &self.input
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(class: u8, id: u8, params: &[u8]) -> Vec<u8> {
        assert!(params.len() <= 30);
        let mut out = ElementHeader::encode(class, id, params.len() as u8);
        out.extend_from_slice(params);
        if params.len() % 2 == 1 {
            out.push(0x00);
        }
        out
    }

    fn long(class: u8, id: u8, partitions: &[&[u8]]) -> Vec<u8> {
        let mut out = ElementHeader::encode_long(class, id);
        for (index, data) in partitions.iter().enumerate() {
            let continues = index + 1 < partitions.len();
            let word = if continues {
                crate::framing::CONTINUATION | data.len() as u16
            } else {
                data.len() as u16
            };
            out.extend_from_slice(&word.to_be_bytes());
            out.extend_from_slice(data);
            if data.len() % 2 == 1 {
                out.push(0x00);
            }
        }
        out
    }

    #[test]
    fn an_empty_input_yields_no_elements() {
        let document = Document::parse(&[]).unwrap();
        assert!(document.elements().is_empty());
        assert!(document.to_bytes().is_empty());
    }

    #[test]
    fn short_form_elements_are_framed() {
        let bytes = short(0, 1, &[0xAB, 0xCD]);
        let document = Document::parse(&bytes).unwrap();
        assert_eq!(document.elements().len(), 1);
        let element = &document.elements()[0];
        assert_eq!(element.class, 0);
        assert_eq!(element.id, 1);
        assert!(!element.long_form);
        assert_eq!(element.params(&bytes), vec![0xAB, 0xCD]);
        assert_eq!(element.span, Span { offset: 0, len: 4 });
    }

    #[test]
    fn odd_parameter_lists_are_padded() {
        let bytes = short(3, 0x21, &[0x11, 0x22, 0x33]);
        assert_eq!(bytes.len(), 6);
        let document = Document::parse(&bytes).unwrap();
        let element = &document.elements()[0];
        assert!(!element.long_form);
        assert_eq!(element.params(&bytes), vec![0x11, 0x22, 0x33]);
        assert_eq!(element.span, Span { offset: 0, len: 6 });
    }

    #[test]
    fn long_form_elements_concatenate_their_partitions() {
        let bytes = long(4, 1, &[&[0x01, 0x02, 0x03], &[0x04, 0x05]]);
        let document = Document::parse(&bytes).unwrap();
        let element = &document.elements()[0];
        assert!(element.long_form);
        assert_eq!(element.partitions.len(), 2);
        assert_eq!(element.params(&bytes), vec![0x01, 0x02, 0x03, 0x04, 0x05]);
        assert_eq!(element.span.len, bytes.len());
    }

    #[test]
    fn consecutive_elements_are_spliced() {
        let mut bytes = short(1, 2, &[0x00, 0x01]);
        bytes.extend(short(2, 3, &[]));
        let document = Document::parse(&bytes).unwrap();
        assert_eq!(document.elements().len(), 2);
        assert_eq!(document.elements()[0].id, 2);
        assert_eq!(document.elements()[1].id, 3);
        assert_eq!(document.elements()[1].partitions[0].len, 0);
    }

    #[test]
    fn a_truncated_parameter_list_is_a_typed_error() {
        let bytes = [0xA0, 0x20 | 0x04, 0xAB]; // class 10, id 1, length 4
        assert!(Document::parse(&bytes).is_err());
    }

    #[test]
    fn round_trips_are_byte_identical() {
        let mut bytes = short(0, 1, &[0xAA, 0xBB]);
        bytes.extend(short(3, 0x21, &[0x11]));
        bytes.extend(long(4, 2, &[&[0xCC; 40], &[0xDD; 5]]));
        let document = Document::parse(&bytes).unwrap();
        assert_eq!(document.to_bytes(), bytes.as_slice());
    }
}

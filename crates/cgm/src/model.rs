//! The document model: a walkable element list over the raw bytes.

use crate::error::ParseError;
use crate::framing::{ElementClass, ElementHeader};

/// A byte range in the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub offset: usize,
    pub len: usize,
}

/// One framed element: its class and identifier, plus the byte spans of the
/// whole element and of its parameter list. The parameter bytes themselves
/// stay in the document's input, so the file is never copied per element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Element {
    pub class: ElementClass,
    pub id: u8,
    /// The whole element: header, parameters, and any long-form padding.
    pub span: Span,
    /// The declared parameter-list bytes, immediately after the header.
    pub param_span: Span,
    pub long_form: bool,
}

impl Element {
    /// The parameter bytes, borrowed from the document's input.
    pub fn params<'a>(&self, input: &'a [u8]) -> &'a [u8] {
        &input[self.param_span.offset..self.param_span.offset + self.param_span.len]
    }
}

/// A parsed CGM binary stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    input: Vec<u8>,
    elements: Vec<Element>,
}

impl Document {
    /// Frame every element in `bytes`. Only the framing is validated here:
    /// each header must decode and each parameter list must fit, but the
    /// element inventory is not interpreted — that is the next slice.
    pub fn parse(bytes: &[u8]) -> Result<Self, ParseError> {
        let mut elements = Vec::new();
        let mut cursor = 0usize;
        while cursor < bytes.len() {
            let header = ElementHeader::decode(&bytes[cursor..], cursor)?;
            let header_end = cursor + header.header_len;
            let params_end = header_end + header.length;
            if params_end > bytes.len() {
                return Err(ParseError::TruncatedParameters {
                    offset: header_end,
                    declared: header.length,
                });
            }
            // An odd-length parameter list is followed by one pad octet so
            // the next element begins on an even boundary.
            let element_end = params_end + (header.length % 2);
            if element_end > bytes.len() {
                return Err(ParseError::UnexpectedEof {
                    offset: params_end,
                    needed: "the pad octet of an odd-length parameter list",
                });
            }
            elements.push(Element {
                class: header.class,
                id: header.id,
                span: Span {
                    offset: cursor,
                    len: element_end - cursor,
                },
                param_span: Span {
                    offset: header_end,
                    len: header.length,
                },
                long_form: header.long_form,
            });
            cursor = element_end;
        }
        Ok(Self {
            input: bytes.to_vec(),
            elements,
        })
    }

    pub fn elements(&self) -> &[Element] {
        &self.elements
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
    use crate::framing::ElementHeader;

    fn element_bytes(class: ElementClass, id: u8, params: &[u8]) -> Vec<u8> {
        let mut out = ElementHeader::encode(class, id, params.len());
        out.extend_from_slice(params);
        if params.len() % 2 == 1 {
            out.push(0x00);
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
        let bytes = element_bytes(ElementClass::Delimiter, 0x01, &[0xAB, 0xCD]);
        let document = Document::parse(&bytes).unwrap();
        assert_eq!(document.elements().len(), 1);
        let element = &document.elements()[0];
        assert_eq!(element.class, ElementClass::Delimiter);
        assert_eq!(element.id, 0x01);
        assert!(!element.long_form);
        assert_eq!(element.params(&bytes), &[0xAB, 0xCD]);
        assert_eq!(element.span, Span { offset: 0, len: 4 });
    }

    #[test]
    fn odd_parameter_lists_are_padded_and_still_framed() {
        let bytes = element_bytes(ElementClass::Control, 0x21, &[0x11, 0x22, 0x33]);
        assert_eq!(bytes.len(), 8);
        let document = Document::parse(&bytes).unwrap();
        let element = &document.elements()[0];
        assert!(element.long_form);
        assert_eq!(element.params(&bytes), &[0x11, 0x22, 0x33]);
        assert_eq!(element.span, Span { offset: 0, len: 8 });
    }

    #[test]
    fn consecutive_elements_are_spliced() {
        let mut bytes = element_bytes(ElementClass::MetafileDescriptor, 0x01, &[0x00, 0x01]);
        bytes.extend(element_bytes(ElementClass::PictureDescriptor, 0x02, &[]));
        let document = Document::parse(&bytes).unwrap();
        assert_eq!(document.elements().len(), 2);
        assert_eq!(document.elements()[0].id, 0x01);
        assert_eq!(document.elements()[1].id, 0x02);
        assert_eq!(document.elements()[1].param_span.len, 0);
    }

    #[test]
    fn a_truncated_parameter_list_is_a_typed_error() {
        let bytes = [0x00, 0x04, 0xAB];
        assert!(matches!(
            Document::parse(&bytes),
            Err(ParseError::TruncatedParameters { .. })
        ));
    }

    #[test]
    fn round_trips_are_byte_identical() {
        let mut bytes = element_bytes(ElementClass::Delimiter, 0x01, &[0xAA, 0xBB]);
        bytes.extend(element_bytes(ElementClass::Control, 0x21, &[0x11]));
        bytes.extend(element_bytes(
            ElementClass::PictureDescriptor,
            0x02,
            &[0xCC; 300],
        ));
        let document = Document::parse(&bytes).unwrap();
        assert_eq!(document.to_bytes(), bytes.as_slice());
    }

    #[test]
    fn framing_round_trips_through_the_header_codec() {
        let bytes = element_bytes(ElementClass::Control, 0x3F, &[0x01, 0x02]);
        let header = ElementHeader::decode(&bytes, 0).unwrap();
        let re_encoded = ElementHeader::encode(header.class, header.id, header.length);
        assert_eq!(re_encoded, bytes[..2].to_vec());
    }
}

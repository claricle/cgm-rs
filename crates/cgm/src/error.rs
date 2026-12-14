use std::fmt;

/// Every way the binary encoding can be malformed, naming the cause and the
/// byte offset where it was detected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The input ended in the middle of an element header.
    UnexpectedEof { offset: usize, needed: &'static str },
    /// A parameter list ran past the end of the input.
    TruncatedParameters { offset: usize, declared: usize },
    /// An element declared the long-length escape (0xFF) in the last octet of
    /// a two-octet header, which is reserved for the parameter-length field.
    InvalidHeaderForm { offset: usize },
    /// An integer or real precision switch requested a width the decoder does
    /// not implement.
    UnsupportedPrecision { offset: usize, requested: i64 },
    /// A string parameter declared more bytes than the element holds.
    TruncatedString {
        offset: usize,
        declared: usize,
        remaining: usize,
    },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof { offset, needed } => {
                write!(
                    f,
                    "unexpected end of input at byte {offset}, needed {needed}"
                )
            }
            Self::TruncatedParameters { offset, declared } => {
                write!(
                    f,
                    "parameters at byte {offset} declare {declared} bytes past the input"
                )
            }
            Self::InvalidHeaderForm { offset } => {
                write!(
                    f,
                    "invalid header form at byte {offset}: length escape 0xFF in a short header"
                )
            }
            Self::UnsupportedPrecision { offset, requested } => {
                write!(
                    f,
                    "unsupported precision {requested} requested at byte {offset}"
                )
            }
            Self::TruncatedString {
                offset,
                declared,
                remaining,
            } => write!(
                f,
                "string at byte {offset} declares {declared} bytes but {remaining} remain"
            ),
        }
    }
}

impl std::error::Error for ParseError {}

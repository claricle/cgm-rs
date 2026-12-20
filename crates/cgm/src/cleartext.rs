//! The clear-text encoding of ISO/IEC 8632 (Part 4).
//!
//! A clear-text metafile is a stream of elements: each element starts with
//! a mnemonic element name, carries parameters separated by whitespace or
//! commas, and ends with a SEMICOLON or SLASH element delimiter. Strings
//! are enclosed in matching apostrophes or double quotes (the delimiter is
//! doubled inside the string), numbers are decimal or based integers or
//! decimal reals, points are two VDC numbers optionally grouped in
//! parentheses, and comments are `% ... %`. The standard's null characters
//! (`_` and `$`) are ignored outside strings, and case is insignificant
//! outside strings. This module also accepts a `~` line continuation and
//! `~`-escaped delimiters inside strings as a readability extension.
//!
//! The parser uses the same precision machinery as the binary encoding:
//! precision switches change the widths used to build the canonical binary
//! parameter list stored on each element, and the document feeds the same
//! projection and validation pipeline as a binary document.

mod names;
pub(crate) mod numbers;

use std::fmt;

use crate::catalogue::{spec_for, DecodeKind, ElementSpec, Vocabulary};
use crate::model::{Document, Element, Span};
use numbers::{
    push_real, push_signed, push_string, push_unsigned, BinCursor, BitReader, BitWriter, CellSpec,
    CodecState, ColourMode, Effect, RealForm, SizeMode, VdcType,
};

/// Every way a clear-text metafile can be malformed, naming the cause and
/// the byte offset where it was detected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClearTextError {
    UnexpectedEnd {
        offset: usize,
        needed: &'static str,
    },
    UnexpectedCharacter {
        offset: usize,
        character: char,
    },
    UnterminatedString {
        offset: usize,
    },
    UnterminatedComment {
        offset: usize,
    },
    MissingElementTerminator {
        offset: usize,
        element: String,
    },
    UnknownElement {
        offset: usize,
        name: String,
    },
    InvalidNumber {
        offset: usize,
        text: String,
    },
    MissingParameter {
        offset: usize,
        element: &'static str,
    },
    TooManyParameters {
        offset: usize,
        element: &'static str,
    },
    WrongParameters {
        offset: usize,
        element: &'static str,
        detail: String,
    },
    OmittedParameter {
        offset: usize,
    },
    UnknownEnumValue {
        offset: usize,
        vocabulary: &'static str,
        value: String,
    },
    ValueOutOfRange {
        offset: usize,
        detail: String,
    },
    UnsupportedPrecision {
        offset: usize,
        value: i64,
    },
    MalformedBinaryParameters {
        offset: usize,
        detail: String,
    },
}

impl fmt::Display for ClearTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd { offset, needed } => {
                write!(
                    f,
                    "unexpected end of clear text at byte {offset}, needed {needed}"
                )
            }
            Self::UnexpectedCharacter { offset, character } => {
                write!(f, "unexpected character {character:?} at byte {offset}")
            }
            Self::UnterminatedString { offset } => {
                write!(f, "unterminated string starting at byte {offset}")
            }
            Self::UnterminatedComment { offset } => {
                write!(f, "unterminated comment starting at byte {offset}")
            }
            Self::MissingElementTerminator { offset, element } => {
                write!(
                    f,
                    "element {element} starting at byte {offset} has no ';' or '/' terminator"
                )
            }
            Self::UnknownElement { offset, name } => {
                write!(f, "unknown clear-text element {name} at byte {offset}")
            }
            Self::InvalidNumber { offset, text } => {
                write!(f, "invalid number {text:?} at byte {offset}")
            }
            Self::MissingParameter { offset, element } => {
                write!(f, "{element} is missing a parameter at byte {offset}")
            }
            Self::TooManyParameters { offset, element } => {
                write!(
                    f,
                    "{element} has an unexpected extra parameter at byte {offset}"
                )
            }
            Self::WrongParameters {
                offset,
                element,
                detail,
            } => write!(
                f,
                "{element} has invalid parameters at byte {offset}: {detail}"
            ),
            Self::OmittedParameter { offset } => {
                write!(f, "an omitted parameter is not supported at byte {offset}")
            }
            Self::UnknownEnumValue {
                offset,
                vocabulary,
                value,
            } => write!(f, "unknown {vocabulary} value {value:?} at byte {offset}"),
            Self::ValueOutOfRange { offset, detail } => {
                write!(f, "value out of range at byte {offset}: {detail}")
            }
            Self::UnsupportedPrecision { offset, value } => {
                write!(f, "unsupported precision {value} at byte {offset}")
            }
            Self::MalformedBinaryParameters { offset, detail } => {
                write!(f, "cannot serialize parameters at byte {offset}: {detail}")
            }
        }
    }
}

impl std::error::Error for ClearTextError {}

// ---------------------------------------------------------------------------
// Tokenizer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Lexeme {
    Word { text: String, offset: usize },
    Number { text: String, offset: usize },
    String { bytes: Vec<u8>, offset: usize },
    LParen(usize),
    RParen(usize),
    Comma(usize),
    Terminator(usize),
}

fn is_format_effector(byte: u8) -> bool {
    matches!(
        byte,
        b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c | 0x08 | 0x00
    )
}

fn lex(bytes: &[u8]) -> Result<Vec<Lexeme>, ClearTextError> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let byte = bytes[i];
        if is_format_effector(byte) || byte == b'_' || byte == b'$' {
            i += 1;
            continue;
        }
        if byte == b'%' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'%' {
                i += 1;
            }
            if i >= bytes.len() {
                return Err(ClearTextError::UnterminatedComment { offset: start });
            }
            i += 1;
            continue;
        }
        match byte {
            b';' | b'/' => {
                out.push(Lexeme::Terminator(i));
                i += 1;
            }
            b',' => {
                out.push(Lexeme::Comma(i));
                i += 1;
            }
            b'(' => {
                out.push(Lexeme::LParen(i));
                i += 1;
            }
            b')' => {
                out.push(Lexeme::RParen(i));
                i += 1;
            }
            b'\'' | b'"' => {
                let (string, next) = lex_string(bytes, i)?;
                out.push(Lexeme::String {
                    bytes: string,
                    offset: i,
                });
                i = next;
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                let (text, next) = lex_number(bytes, i)?;
                out.push(Lexeme::Number { text, offset: i });
                i = next;
            }
            b'A'..=b'Z' | b'a'..=b'z' => {
                let start = i;
                let mut text = String::new();
                while i < bytes.len() {
                    let b = bytes[i];
                    if b.is_ascii_alphanumeric() {
                        text.push((b as char).to_ascii_uppercase());
                        i += 1;
                    } else if b == b'_' || b == b'$' {
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.push(Lexeme::Word {
                    text,
                    offset: start,
                });
            }
            b'~' => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'\r' {
                    i += 1;
                    if i < bytes.len() && bytes[i] == b'\n' {
                        i += 1;
                    }
                } else if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                } else {
                    return Err(ClearTextError::UnexpectedCharacter {
                        offset: start,
                        character: '~',
                    });
                }
            }
            other => {
                return Err(ClearTextError::UnexpectedCharacter {
                    offset: i,
                    character: char::from(other),
                });
            }
        }
    }
    Ok(out)
}

fn lex_string(bytes: &[u8], start: usize) -> Result<(Vec<u8>, usize), ClearTextError> {
    let quote = bytes[start];
    let mut i = start + 1;
    let mut out = Vec::new();
    loop {
        if i >= bytes.len() {
            return Err(ClearTextError::UnterminatedString { offset: start });
        }
        let byte = bytes[i];
        if byte == quote {
            if i + 1 < bytes.len() && bytes[i + 1] == quote {
                out.push(quote);
                i += 2;
                continue;
            }
            return Ok((out, i + 1));
        }
        if byte == b'~' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'\n' {
                i += 2;
                continue;
            }
            if next == b'\r' {
                i += 2;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                continue;
            }
            if matches!(next, b'\'' | b'"' | b'~' | b'%' | b'/' | b';') {
                out.push(next);
                i += 2;
                continue;
            }
        }
        out.push(byte);
        i += 1;
    }
}

fn lex_number(bytes: &[u8], start: usize) -> Result<(String, usize), ClearTextError> {
    let invalid = || ClearTextError::InvalidNumber {
        offset: start,
        text: String::from_utf8_lossy(&bytes[start..bytes.len().min(start + 16)]).into_owned(),
    };
    let mut i = start;
    let mut text = String::new();
    if bytes[i] == b'+' || bytes[i] == b'-' {
        text.push(bytes[i] as char);
        i += 1;
    }
    let mut digits_before = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            text.push(b as char);
            digits_before += 1;
            i += 1;
        } else if b == b'_' || b == b'$' {
            i += 1;
        } else {
            break;
        }
    }
    if i < bytes.len() && bytes[i] == b'#' {
        if digits_before == 0 {
            return Err(invalid());
        }
        text.push('#');
        i += 1;
        let mut count = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_hexdigit() {
                text.push((b as char).to_ascii_uppercase());
                count += 1;
                i += 1;
            } else if b == b'_' || b == b'$' {
                i += 1;
            } else {
                break;
            }
        }
        if count == 0 || (i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.'))
        {
            return Err(invalid());
        }
        return Ok((text, i));
    }
    let mut frac_digits = 0usize;
    if i < bytes.len() && bytes[i] == b'.' {
        text.push('.');
        i += 1;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_digit() {
                text.push(b as char);
                frac_digits += 1;
                i += 1;
            } else if b == b'_' || b == b'$' {
                i += 1;
            } else {
                break;
            }
        }
    }
    if digits_before == 0 && frac_digits == 0 {
        return Err(invalid());
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        text.push('E');
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            text.push(bytes[i] as char);
            i += 1;
        }
        let mut exp_digits = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_digit() {
                text.push(b as char);
                exp_digits += 1;
                i += 1;
            } else if b == b'_' || b == b'$' {
                i += 1;
            } else {
                break;
            }
        }
        if exp_digits == 0 {
            return Err(invalid());
        }
        if i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'#')
        {
            return Err(invalid());
        }
    } else if i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'#')
    {
        return Err(invalid());
    }
    Ok((text, i))
}

// ---------------------------------------------------------------------------
// Element grouping
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Word(String),
    Number(String),
    String(Vec<u8>),
    LParen,
    RParen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    kind: TokenKind,
    offset: usize,
}

struct RawElement {
    class: u8,
    id: u8,
    incremental: bool,
    name: &'static str,
    name_offset: usize,
    end: usize,
    tokens: Vec<Token>,
}

fn group(lexemes: &[Lexeme], bytes_len: usize) -> Result<Vec<RawElement>, ClearTextError> {
    let mut elements = Vec::new();
    let mut i = 0usize;
    while i < lexemes.len() {
        let (name, name_offset) = match &lexemes[i] {
            Lexeme::Word { text, offset } => (text.clone(), *offset),
            Lexeme::Terminator(offset) => {
                return Err(ClearTextError::UnexpectedCharacter {
                    offset: *offset,
                    character: if bytes_len == 0 { '\0' } else { ';' },
                })
            }
            Lexeme::Number { offset, .. } => {
                return Err(ClearTextError::WrongParameters {
                    offset: *offset,
                    element: "element",
                    detail: "an element must start with an element name".to_string(),
                })
            }
            Lexeme::String { offset, .. } => {
                return Err(ClearTextError::WrongParameters {
                    offset: *offset,
                    element: "element",
                    detail: "an element must start with an element name".to_string(),
                })
            }
            other => {
                let offset = match other {
                    Lexeme::LParen(o) | Lexeme::RParen(o) | Lexeme::Comma(o) => *o,
                    _ => i,
                };
                return Err(ClearTextError::WrongParameters {
                    offset,
                    element: "element",
                    detail: "an element must start with an element name".to_string(),
                });
            }
        };
        i += 1;
        if name == "ENDMFDEFAULTS" {
            // The closing half of the METAFILE DEFAULTS REPLACEMENT pair is
            // consumed by the opening element's production.
            let mut depth = 0i32;
            loop {
                if i >= lexemes.len() {
                    return Err(ClearTextError::MissingElementTerminator {
                        offset: name_offset,
                        element: name,
                    });
                }
                match &lexemes[i] {
                    Lexeme::LParen(_) => depth += 1,
                    Lexeme::RParen(_) => depth -= 1,
                    Lexeme::Terminator(_) if depth == 0 => {
                        i += 1;
                        break;
                    }
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        let Some(resolved) = names::lookup(&name) else {
            return Err(ClearTextError::UnknownElement {
                offset: name_offset,
                name,
            });
        };
        let Some(spec) = spec_for(resolved.class, resolved.id) else {
            return Err(ClearTextError::UnknownElement {
                offset: name_offset,
                name,
            });
        };
        let mut tokens = Vec::new();
        let mut depth = 0i32;
        let mut last_was_comma = false;
        let mut terminator_end = None;
        while i < lexemes.len() {
            match &lexemes[i] {
                Lexeme::Terminator(offset) => {
                    if depth != 0 {
                        return Err(ClearTextError::WrongParameters {
                            offset: *offset,
                            element: spec.name,
                            detail: "unbalanced parentheses in the parameter list".to_string(),
                        });
                    }
                    if last_was_comma {
                        return Err(ClearTextError::OmittedParameter { offset: *offset });
                    }
                    terminator_end = Some(*offset + 1);
                    i += 1;
                    break;
                }
                Lexeme::Comma(offset) => {
                    if last_was_comma {
                        return Err(ClearTextError::OmittedParameter { offset: *offset });
                    }
                    last_was_comma = true;
                    i += 1;
                }
                Lexeme::LParen(offset) => {
                    last_was_comma = false;
                    depth += 1;
                    tokens.push(Token {
                        kind: TokenKind::LParen,
                        offset: *offset,
                    });
                    i += 1;
                }
                Lexeme::RParen(offset) => {
                    last_was_comma = false;
                    depth -= 1;
                    if depth < 0 {
                        return Err(ClearTextError::WrongParameters {
                            offset: *offset,
                            element: spec.name,
                            detail: "a closing parenthesis has no opening one".to_string(),
                        });
                    }
                    tokens.push(Token {
                        kind: TokenKind::RParen,
                        offset: *offset,
                    });
                    i += 1;
                }
                Lexeme::Word { text, offset } => {
                    last_was_comma = false;
                    tokens.push(Token {
                        kind: TokenKind::Word(text.clone()),
                        offset: *offset,
                    });
                    i += 1;
                }
                Lexeme::Number { text, offset } => {
                    last_was_comma = false;
                    tokens.push(Token {
                        kind: TokenKind::Number(text.clone()),
                        offset: *offset,
                    });
                    i += 1;
                }
                Lexeme::String { bytes, offset } => {
                    last_was_comma = false;
                    tokens.push(Token {
                        kind: TokenKind::String(bytes.clone()),
                        offset: *offset,
                    });
                    i += 1;
                }
            }
        }
        let Some(end) = terminator_end else {
            return Err(ClearTextError::MissingElementTerminator {
                offset: name_offset,
                element: name,
            });
        };
        elements.push(RawElement {
            class: resolved.class,
            id: resolved.id,
            incremental: resolved.incremental,
            name: spec.name,
            name_offset,
            end,
            tokens,
        });
    }
    Ok(elements)
}

// ---------------------------------------------------------------------------
// Parameter cursor over clear-text tokens
// ---------------------------------------------------------------------------

struct ParamCursor<'a> {
    tokens: &'a [Token],
    pos: usize,
    element: &'static str,
    element_offset: usize,
}

impl<'a> ParamCursor<'a> {
    fn new(tokens: &'a [Token], element: &'static str, element_offset: usize) -> Self {
        Self {
            tokens,
            pos: 0,
            element,
            element_offset,
        }
    }

    fn remaining(&self) -> usize {
        self.tokens.len().saturating_sub(self.pos)
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self, _what: &str) -> Result<&'a Token, ClearTextError> {
        if let Some(token) = self.tokens.get(self.pos) {
            self.pos += 1;
            Ok(token)
        } else {
            Err(ClearTextError::MissingParameter {
                offset: self.element_offset,
                element: self.element,
            })
        }
    }

    fn offset(&self) -> usize {
        self.peek()
            .map_or(self.element_offset, |token| token.offset)
    }

    fn finish(&self) -> Result<(), ClearTextError> {
        if let Some(token) = self.peek() {
            Err(ClearTextError::TooManyParameters {
                offset: token.offset,
                element: self.element,
            })
        } else {
            Ok(())
        }
    }

    fn wrong(&self, offset: usize, detail: impl Into<String>) -> ClearTextError {
        ClearTextError::WrongParameters {
            offset,
            element: self.element,
            detail: detail.into(),
        }
    }

    fn int(&mut self, what: &str) -> Result<(i128, usize), ClearTextError> {
        let token = self.next(what)?;
        match &token.kind {
            TokenKind::Number(text) => match parse_integer_literal(text) {
                Some(value) => Ok((value, token.offset)),
                None => Err(ClearTextError::InvalidNumber {
                    offset: token.offset,
                    text: text.clone(),
                }),
            },
            TokenKind::Word(text) => Err(self.wrong(
                token.offset,
                format!("expected a number for {what}, found {text}"),
            )),
            _ => Err(self.wrong(token.offset, format!("expected a number for {what}"))),
        }
    }

    fn real(&mut self, what: &str) -> Result<(f64, usize), ClearTextError> {
        let token = self.next(what)?;
        match &token.kind {
            TokenKind::Number(text) => match parse_real_literal(text) {
                Some(value) => Ok((value, token.offset)),
                None => Err(ClearTextError::InvalidNumber {
                    offset: token.offset,
                    text: text.clone(),
                }),
            },
            _ => Err(self.wrong(token.offset, format!("expected a real number for {what}"))),
        }
    }

    fn string(&mut self, what: &str) -> Result<(Vec<u8>, usize), ClearTextError> {
        let token = self.next(what)?;
        match &token.kind {
            TokenKind::String(bytes) => Ok((bytes.clone(), token.offset)),
            _ => Err(self.wrong(token.offset, format!("expected a quoted string for {what}"))),
        }
    }

    fn enum_value(
        &mut self,
        vocabulary: Vocabulary,
        what: &str,
    ) -> Result<(i64, usize), ClearTextError> {
        let token = self.next(what)?;
        match &token.kind {
            TokenKind::Word(text) => match names::vocabulary_value(vocabulary, text) {
                Some(value) => Ok((value, token.offset)),
                None => Err(ClearTextError::UnknownEnumValue {
                    offset: token.offset,
                    vocabulary: vocabulary_label(vocabulary),
                    value: text.clone(),
                }),
            },
            TokenKind::Number(text) => match parse_integer_literal(text) {
                Some(value) => Ok((value as i64, token.offset)),
                None => Err(ClearTextError::InvalidNumber {
                    offset: token.offset,
                    text: text.clone(),
                }),
            },
            _ => Err(self.wrong(token.offset, format!("expected a {what} value"))),
        }
    }
}

fn vocabulary_label(vocabulary: Vocabulary) -> &'static str {
    match vocabulary {
        Vocabulary::CodingAnnouncers => "character coding announcer",
        Vocabulary::ColourSelectionModes => "colour selection mode",
        Vocabulary::InteriorStyles => "interior style",
        Vocabulary::OnOff => "on/off",
        Vocabulary::ScalingModes => "scaling mode",
        Vocabulary::SpecificationModes => "specification mode",
        Vocabulary::TextPaths => "text path",
        Vocabulary::TextPrecisions => "text precision",
        Vocabulary::VdcTypes => "VDC type",
    }
}

fn parse_integer_literal(text: &str) -> Option<i128> {
    let (negative, rest) = match text.as_bytes().first()? {
        b'+' => (false, &text[1..]),
        b'-' => (true, &text[1..]),
        _ => (false, text),
    };
    let value = if let Some((base, digits)) = rest.split_once('#') {
        let base: u32 = base.parse().ok()?;
        if !(2..=16).contains(&base) || digits.is_empty() {
            return None;
        }
        let mut total = 0i128;
        for ch in digits.chars() {
            let digit = ch.to_digit(16)?;
            if digit >= base {
                return None;
            }
            total = total.checked_mul(i128::from(base))?;
            total = total.checked_add(i128::from(digit))?;
        }
        total
    } else {
        if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        rest.parse::<i128>().ok()?
    };
    Some(if negative { -value } else { value })
}

fn parse_real_literal(text: &str) -> Option<f64> {
    if text.contains('#') {
        return None;
    }
    let value = text.parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn parse_signed_bits(
    value: i128,
    bits: u8,
    offset: usize,
    what: &str,
) -> Result<(), ClearTextError> {
    let min = -(1i128 << (bits - 1));
    let max = (1i128 << (bits - 1)) - 1;
    if value < min || value > max {
        return Err(ClearTextError::ValueOutOfRange {
            offset,
            detail: format!("{what} value {value} does not fit in a signed {bits}-bit field"),
        });
    }
    Ok(())
}

fn parse_unsigned_bits(
    value: i128,
    bits: u8,
    offset: usize,
    what: &str,
) -> Result<(), ClearTextError> {
    if value < 0 {
        return Err(ClearTextError::ValueOutOfRange {
            offset,
            detail: format!("{what} value {value} is negative"),
        });
    }
    let max = (1i128 << bits) - 1;
    if value > max {
        return Err(ClearTextError::ValueOutOfRange {
            offset,
            detail: format!("{what} value {value} does not fit in an unsigned {bits}-bit field"),
        });
    }
    Ok(())
}

fn parse_vdc_scalar(
    cursor: &mut ParamCursor,
    state: &CodecState,
    what: &str,
) -> Result<(f64, usize), ClearTextError> {
    match state.vdc_type {
        VdcType::Integer => {
            let (value, offset) = cursor.int(what)?;
            parse_signed_bits(value, state.vdc_integer_bits, offset, "VDC")?;
            Ok((value as f64, offset))
        }
        VdcType::Real => {
            let (value, offset) = cursor.real(what)?;
            Ok((value, offset))
        }
    }
}

fn parse_point(
    cursor: &mut ParamCursor,
    state: &CodecState,
    what: &str,
) -> Result<([f64; 2], usize), ClearTextError> {
    let start = cursor.offset();
    if let Some(token) = cursor.peek() {
        if matches!(token.kind, TokenKind::LParen) {
            cursor.next("point")?;
            let (x, x_off) = parse_vdc_scalar(cursor, state, what)?;
            if cursor
                .peek()
                .is_some_and(|t| matches!(t.kind, TokenKind::RParen))
            {
                return Err(cursor.wrong(
                    cursor.offset(),
                    "parenthesized point must hold two VDC numbers",
                ));
            }
            let (y, _) = parse_vdc_scalar(cursor, state, what)?;
            match cursor.next("point") {
                Ok(token) if matches!(token.kind, TokenKind::RParen) => {}
                Ok(token) => {
                    return Err(cursor.wrong(
                        token.offset,
                        "parenthesized point must hold exactly two VDC numbers",
                    ))
                }
                Err(_) => return Err(cursor.wrong(x_off, "parenthesized point is not closed")),
            }
            return Ok(([x, y], start));
        }
    }
    let (x, _) = parse_vdc_scalar(cursor, state, what)?;
    let (y, _) = parse_vdc_scalar(cursor, state, what)?;
    Ok(([x, y], start))
}

fn push_vdc(
    out: &mut Vec<u8>,
    value: f64,
    state: &CodecState,
    offset: usize,
) -> Result<(), ClearTextError> {
    match state.vdc_type {
        VdcType::Integer => {
            if value.fract() != 0.0 {
                return Err(ClearTextError::ValueOutOfRange {
                    offset,
                    detail: format!("VDC value {value} is not an integer"),
                });
            }
            push_signed(out, value as i128, state.vdc_integer_bits, offset, "VDC")
        }
        VdcType::Real => push_real(out, value, state.vdc_real, offset, "VDC"),
    }
}

fn push_point(
    out: &mut Vec<u8>,
    point: [f64; 2],
    state: &CodecState,
    offset: usize,
) -> Result<(), ClearTextError> {
    push_vdc(out, point[0], state, offset)?;
    push_vdc(out, point[1], state, offset)
}

fn parse_uint(
    cursor: &mut ParamCursor,
    bits: u8,
    what: &str,
) -> Result<(u64, usize), ClearTextError> {
    let (value, offset) = cursor.int(what)?;
    parse_unsigned_bits(value, bits, offset, what)?;
    Ok((value as u64, offset))
}

fn parse_colour(
    cursor: &mut ParamCursor,
    state: &CodecState,
    out: &mut Vec<u8>,
) -> Result<(), ClearTextError> {
    match state.colour_mode {
        ColourMode::Indexed => {
            let (value, offset) = parse_uint(cursor, state.colour_index_bits, "colour index")?;
            push_unsigned(
                out,
                u128::from(value),
                state.colour_index_bits,
                offset,
                "colour index",
            )
        }
        ColourMode::Direct => {
            let parenthesized = cursor
                .peek()
                .is_some_and(|token| matches!(token.kind, TokenKind::LParen));
            if parenthesized {
                cursor.next("colour")?;
            }
            for _ in 0..3 {
                let (value, offset) = parse_uint(cursor, state.colour_bits, "colour component")?;
                push_unsigned(
                    out,
                    u128::from(value),
                    state.colour_bits,
                    offset,
                    "colour component",
                )?;
            }
            if parenthesized {
                match cursor.next("colour") {
                    Ok(token) if matches!(token.kind, TokenKind::RParen) => {}
                    Ok(token) => {
                        return Err(cursor.wrong(
                            token.offset,
                            "a parenthesized colour must hold three components",
                        ))
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        }
    }
}

fn parse_colour_cell(
    cursor: &mut ParamCursor,
    spec: CellSpec,
    writer: &mut BitWriter,
) -> Result<(), ClearTextError> {
    match spec {
        CellSpec::Indexed { bits } => {
            let (value, _) = parse_uint(cursor, bits, "colour cell")?;
            writer.push(value, bits);
        }
        CellSpec::Direct { bits } => {
            let parenthesized = cursor
                .peek()
                .is_some_and(|token| matches!(token.kind, TokenKind::LParen));
            if parenthesized {
                cursor.next("colour cell")?;
            }
            for _ in 0..3 {
                let (value, _) = parse_uint(cursor, bits, "colour component")?;
                writer.push(value, bits);
            }
            if parenthesized {
                match cursor.next("colour cell") {
                    Ok(token) if matches!(token.kind, TokenKind::RParen) => {}
                    Ok(token) => {
                        return Err(cursor.wrong(
                            token.offset,
                            "a parenthesized cell holds exactly three components",
                        ))
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(())
}

fn parse_flag_word(
    cursor: &mut ParamCursor,
    what: &'static str,
    zero: &str,
    one: &str,
) -> Result<(i64, usize), ClearTextError> {
    let token = cursor.next(what)?;
    match &token.kind {
        TokenKind::Word(text) => {
            let normalized = text.as_str();
            if normalized == zero {
                Ok((0, token.offset))
            } else if normalized == one {
                Ok((1, token.offset))
            } else {
                Err(ClearTextError::UnknownEnumValue {
                    offset: token.offset,
                    vocabulary: what,
                    value: text.clone(),
                })
            }
        }
        TokenKind::Number(text) => match parse_integer_literal(text) {
            Some(0) => Ok((0, token.offset)),
            Some(1) => Ok((1, token.offset)),
            _ => Err(ClearTextError::ValueOutOfRange {
                offset: token.offset,
                detail: format!("{what} must be 0 or 1"),
            }),
        },
        _ => Err(cursor.wrong(token.offset, format!("expected {what}"))),
    }
}

fn parse_close_type(cursor: &mut ParamCursor) -> Result<(i64, usize), ClearTextError> {
    let token = cursor.next("close type")?;
    match &token.kind {
        TokenKind::Word(text) => match names::close_type(text) {
            Some(value) => Ok((value, token.offset)),
            None => Err(ClearTextError::UnknownEnumValue {
                offset: token.offset,
                vocabulary: "close type",
                value: text.clone(),
            }),
        },
        TokenKind::Number(text) => match parse_integer_literal(text) {
            Some(value @ (0 | 1)) => Ok((value as i64, token.offset)),
            _ => Err(ClearTextError::ValueOutOfRange {
                offset: token.offset,
                detail: "close type must be 0 or 1".to_string(),
            }),
        },
        _ => Err(cursor.wrong(token.offset, "expected a close type")),
    }
}

fn parse_edge_flag(cursor: &mut ParamCursor) -> Result<(i64, usize), ClearTextError> {
    let token = cursor.next("edge flag")?;
    match &token.kind {
        TokenKind::Word(text) => match names::edge_flag(text) {
            Some(value) => Ok((value, token.offset)),
            None => Err(ClearTextError::UnknownEnumValue {
                offset: token.offset,
                vocabulary: "edge flag",
                value: text.clone(),
            }),
        },
        TokenKind::Number(text) => match parse_integer_literal(text) {
            Some(value @ 0..=3) => Ok((value as i64, token.offset)),
            _ => Err(ClearTextError::ValueOutOfRange {
                offset: token.offset,
                detail: "edge flag must be between 0 and 3".to_string(),
            }),
        },
        _ => Err(cursor.wrong(token.offset, "expected an edge flag")),
    }
}

fn parse_point_list(
    cursor: &mut ParamCursor,
    state: &CodecState,
    incremental: bool,
    out: &mut Vec<u8>,
) -> Result<(), ClearTextError> {
    if incremental {
        let (first, offset) = parse_point(cursor, state, "point")?;
        let mut current = first;
        push_point(out, current, state, offset)?;
        while !cursor.is_empty() {
            let (delta, offset) = parse_point(cursor, state, "delta")?;
            current = [current[0] + delta[0], current[1] + delta[1]];
            push_point(out, current, state, offset)?;
        }
    } else {
        while !cursor.is_empty() {
            let (point, offset) = parse_point(cursor, state, "point")?;
            push_point(out, point, state, offset)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Element parameter parsing
// ---------------------------------------------------------------------------

fn parse_element(
    raw: &RawElement,
    spec: &ElementSpec,
    cursor: &mut ParamCursor,
    state: &CodecState,
) -> Result<(Vec<u8>, Option<Effect>), ClearTextError> {
    let mut out = Vec::new();
    let mut effect = None;
    match spec.kind {
        DecodeKind::Empty => {}
        DecodeKind::String => {
            let (bytes, _) = cursor.string("string")?;
            push_string(&mut out, &bytes);
        }
        DecodeKind::Version => {
            let (value, offset) = cursor.int("version")?;
            push_signed(&mut out, value, state.integer_bits, offset, "version")?;
        }
        DecodeKind::Precision => {
            let (value, offset) = cursor.int("precision")?;
            let bits = numbers::precision_bits(value as i64).map_err(|_| {
                ClearTextError::UnsupportedPrecision {
                    offset,
                    value: value as i64,
                }
            })?;
            push_signed(&mut out, value, state.integer_bits, offset, "precision")?;
            effect = Some(match (raw.class, raw.id) {
                (1, 4) => Effect::IntegerPrecision(i64::from(bits)),
                (1, 6) => Effect::IndexPrecision(i64::from(bits)),
                (1, 7) => Effect::ColourPrecision(i64::from(bits)),
                (1, 13) => Effect::NamePrecision(i64::from(bits)),
                (3, 1) => Effect::VdcIntegerPrecision(i64::from(bits)),
                _ => return Err(cursor.wrong(offset, "unknown precision element")),
            });
        }
        DecodeKind::RealPrecision => {
            let form_token = cursor.next("real precision form")?;
            let form_value = match &form_token.kind {
                TokenKind::Word(text) => match text.as_str() {
                    "FIXED" => 0,
                    "FLOATING" => 1,
                    _ => {
                        return Err(ClearTextError::UnknownEnumValue {
                            offset: form_token.offset,
                            vocabulary: "real precision form",
                            value: text.clone(),
                        })
                    }
                },
                TokenKind::Number(text) => match parse_integer_literal(text) {
                    Some(0) => 0,
                    Some(1) => 1,
                    _ => {
                        return Err(ClearTextError::ValueOutOfRange {
                            offset: form_token.offset,
                            detail: "real precision form must be 0 or 1".to_string(),
                        })
                    }
                },
                _ => return Err(cursor.wrong(form_token.offset, "expected FIXED or FLOATING")),
            };
            let (first, first_off) = cursor.int("real precision width")?;
            let (second, second_off) = cursor.int("real precision width")?;
            let real_form = RealForm::from_parts(form_value, first as i64, second as i64)
                .ok_or_else(|| ClearTextError::ValueOutOfRange {
                    offset: first_off,
                    detail: "invalid real precision form".to_string(),
                })?;
            let _ = second_off;
            let (form_i, first_i, second_i) = real_form.parts();
            push_signed(
                &mut out,
                i128::from(form_i),
                state.integer_bits,
                first_off,
                "form",
            )?;
            push_signed(
                &mut out,
                i128::from(first_i),
                state.integer_bits,
                first_off,
                "width",
            )?;
            push_signed(
                &mut out,
                i128::from(second_i),
                state.integer_bits,
                first_off,
                "width",
            )?;
            effect = Some(if (raw.class, raw.id) == (1, 5) {
                Effect::RealPrecision(real_form)
            } else {
                Effect::VdcRealPrecision(real_form)
            });
        }
        DecodeKind::VdcType => {
            let (value, offset) = cursor.enum_value(Vocabulary::VdcTypes, "VDC type")?;
            push_signed(
                &mut out,
                i128::from(value),
                state.integer_bits,
                offset,
                "VDC type",
            )?;
            effect = Some(Effect::VdcType(value));
        }
        DecodeKind::Enum => {
            let vocabulary = spec.vocabulary.expect("enum elements carry a vocabulary");
            let (value, offset) = cursor.enum_value(vocabulary, "enumerated value")?;
            push_signed(
                &mut out,
                i128::from(value),
                state.integer_bits,
                offset,
                "enumerated value",
            )?;
            effect = match (raw.class, raw.id) {
                (2, 2) => Some(Effect::ColourMode(value)),
                (2, 3) => Some(Effect::LineMode(value)),
                (2, 4) => Some(Effect::MarkerMode(value)),
                (2, 5) => Some(Effect::EdgeMode(value)),
                _ => None,
            };
        }
        DecodeKind::CodingAnnouncer => {
            let (value, offset) =
                cursor.enum_value(Vocabulary::CodingAnnouncers, "coding announcer")?;
            push_signed(
                &mut out,
                i128::from(value),
                state.integer_bits,
                offset,
                "coding announcer",
            )?;
        }
        DecodeKind::ScalingMode => {
            let (mode, offset) = cursor.enum_value(Vocabulary::ScalingModes, "scaling mode")?;
            push_signed(
                &mut out,
                i128::from(mode),
                state.integer_bits,
                offset,
                "mode",
            )?;
            let (factor, factor_off) = cursor.real("scale factor")?;
            push_real(&mut out, factor, state.real, factor_off, "scale factor")?;
        }
        DecodeKind::Colour => parse_colour(cursor, state, &mut out)?,
        DecodeKind::ColourIndex => {
            let (value, offset) = parse_uint(cursor, state.colour_index_bits, "colour index")?;
            push_unsigned(
                &mut out,
                u128::from(value),
                state.colour_index_bits,
                offset,
                "colour index",
            )?;
        }
        DecodeKind::Index => {
            let (value, offset) = cursor.int("index")?;
            push_signed(&mut out, value, state.index_bits, offset, "index")?;
        }
        DecodeKind::Real => {
            let (value, offset) = cursor.real("real")?;
            push_real(&mut out, value, state.real, offset, "real")?;
        }
        DecodeKind::Vdc => {
            let (value, offset) = parse_vdc_scalar(cursor, state, "VDC value")?;
            push_vdc(&mut out, value, state, offset)?;
        }
        DecodeKind::LineSize | DecodeKind::EdgeSize | DecodeKind::MarkerSize => {
            let mode = match spec.kind {
                DecodeKind::LineSize => state.line_mode,
                DecodeKind::EdgeSize => state.edge_mode,
                _ => state.marker_mode,
            };
            if mode == SizeMode::Absolute {
                let (value, offset) = parse_vdc_scalar(cursor, state, "size")?;
                push_vdc(&mut out, value, state, offset)?;
            } else {
                let (value, offset) = cursor.real("size")?;
                push_real(&mut out, value, state.real, offset, "size")?;
            }
        }
        DecodeKind::PointList => {
            parse_point_list(cursor, state, raw.incremental, &mut out)?;
        }
        DecodeKind::Extent => {
            for _ in 0..2 {
                let (point, offset) = parse_point(cursor, state, "extent corner")?;
                push_point(&mut out, point, state, offset)?;
            }
        }
        DecodeKind::Circle => {
            let (centre, offset) = parse_point(cursor, state, "centre")?;
            push_point(&mut out, centre, state, offset)?;
            let (radius, radius_off) = parse_vdc_scalar(cursor, state, "radius")?;
            push_vdc(&mut out, radius, state, radius_off)?;
        }
        DecodeKind::Ellipse => {
            for _ in 0..3 {
                let (point, offset) = parse_point(cursor, state, "ellipse point")?;
                push_point(&mut out, point, state, offset)?;
            }
        }
        DecodeKind::Text => {
            let (position, offset) = parse_point(cursor, state, "text position")?;
            push_point(&mut out, position, state, offset)?;
            let (flag, flag_off) = parse_flag_word(cursor, "final flag", "NOTFINAL", "FINAL")?;
            push_signed(
                &mut out,
                i128::from(flag),
                state.integer_bits,
                flag_off,
                "final flag",
            )?;
            let (bytes, _) = cursor.string("text string")?;
            push_string(&mut out, &bytes);
        }
        DecodeKind::RestrictedText => {
            let (width, width_off) = parse_vdc_scalar(cursor, state, "delta width")?;
            push_vdc(&mut out, width, state, width_off)?;
            let (height, height_off) = parse_vdc_scalar(cursor, state, "delta height")?;
            push_vdc(&mut out, height, state, height_off)?;
            let (position, offset) = parse_point(cursor, state, "text position")?;
            push_point(&mut out, position, state, offset)?;
            let (flag, flag_off) = parse_flag_word(cursor, "final flag", "NOTFINAL", "FINAL")?;
            push_signed(
                &mut out,
                i128::from(flag),
                state.integer_bits,
                flag_off,
                "final flag",
            )?;
            let (bytes, _) = cursor.string("text string")?;
            push_string(&mut out, &bytes);
        }
        DecodeKind::FontList => {
            while !cursor.is_empty() {
                let (bytes, _) = cursor.string("font name")?;
                push_string(&mut out, &bytes);
            }
        }
        DecodeKind::Raw => parse_raw(raw, cursor, state, &mut out)?,
    }
    if (raw.class, raw.id) == (0, 3) {
        effect = Some(Effect::ResetPicture);
    }
    Ok((out, effect))
}

fn parse_raw(
    raw: &RawElement,
    cursor: &mut ParamCursor,
    state: &CodecState,
    out: &mut Vec<u8>,
) -> Result<(), ClearTextError> {
    match (raw.class, raw.id) {
        (0, 0) | (0, 8) => {}
        (0, 6) | (0, 16) => {
            if !cursor.is_empty() {
                let (value, offset) = cursor.int("segment/symbol identifier")?;
                push_signed(
                    out,
                    value,
                    state.integer_bits,
                    offset,
                    "segment/symbol identifier",
                )?;
            }
        }
        (1, 9) => {
            for _ in 0..6 {
                let (value, offset) = cursor.int("colour value extent")?;
                push_signed(
                    out,
                    value,
                    state.integer_bits,
                    offset,
                    "colour value extent",
                )?;
            }
        }
        (1, 11) => {
            while !cursor.is_empty() {
                let token = cursor.next("character set designator")?;
                let designator = match &token.kind {
                    TokenKind::Word(text) => match names::charset_designator(text) {
                        Some(value) => value,
                        None => {
                            return Err(ClearTextError::UnknownEnumValue {
                                offset: token.offset,
                                vocabulary: "character set designator",
                                value: text.clone(),
                            })
                        }
                    },
                    TokenKind::Number(text) => match parse_integer_literal(text) {
                        Some(value) => value as i64,
                        None => {
                            return Err(ClearTextError::InvalidNumber {
                                offset: token.offset,
                                text: text.clone(),
                            })
                        }
                    },
                    _ => {
                        return Err(
                            cursor.wrong(token.offset, "expected a character set designator")
                        )
                    }
                };
                push_signed(
                    out,
                    i128::from(designator),
                    state.integer_bits,
                    token.offset,
                    "character set designator",
                )?;
                let (tail, _) = cursor.string("character set tail")?;
                push_string(out, &tail);
            }
        }
        (2, 8) => {
            for _ in 0..2 {
                let (point, offset) = parse_point(cursor, state, "device viewport corner")?;
                push_point(out, point, state, offset)?;
            }
        }
        (2, 10) => {
            let first_token = cursor.next("viewport mapping type")?;
            let first = parse_viewport_mapping(first_token, cursor)?;
            let second_token = cursor.next("viewport horizontal mapping")?;
            let second = parse_viewport_alignment(second_token, cursor)?;
            let third_token = cursor.next("viewport vertical mapping")?;
            let third = parse_viewport_alignment(third_token, cursor)?;
            for (value, offset) in [
                (first, first_token.offset),
                (second, second_token.offset),
                (third, third_token.offset),
            ] {
                push_signed(
                    out,
                    i128::from(value),
                    state.integer_bits,
                    offset,
                    "viewport mapping",
                )?;
            }
        }
        (2, 11) => {
            let (index, offset) = cursor.int("bundle index")?;
            push_signed(out, index, state.index_bits, offset, "bundle index")?;
            let (line_type, offset) = cursor.int("line type")?;
            push_signed(out, line_type, state.index_bits, offset, "line type")?;
            let (width, offset) = cursor.real("line width")?;
            push_real(out, width, state.real, offset, "line width")?;
            parse_colour(cursor, state, out)?;
        }
        (2, 12) => {
            let (index, offset) = cursor.int("bundle index")?;
            push_signed(out, index, state.index_bits, offset, "bundle index")?;
            let (marker_type, offset) = cursor.int("marker type")?;
            push_signed(out, marker_type, state.index_bits, offset, "marker type")?;
            let (size, offset) = cursor.real("marker size")?;
            push_real(out, size, state.real, offset, "marker size")?;
            parse_colour(cursor, state, out)?;
        }
        (2, 13) => {
            let (index, offset) = cursor.int("bundle index")?;
            push_signed(out, index, state.index_bits, offset, "bundle index")?;
            let (font, offset) = cursor.int("font index")?;
            push_signed(out, font, state.index_bits, offset, "font index")?;
            let (precision, offset) =
                cursor.enum_value(Vocabulary::TextPrecisions, "text precision")?;
            push_signed(
                out,
                i128::from(precision),
                state.index_bits,
                offset,
                "text precision",
            )?;
            let (spacing, offset) = cursor.real("character spacing")?;
            push_real(out, spacing, state.real, offset, "character spacing")?;
            let (expansion, offset) = cursor.real("character expansion")?;
            push_real(out, expansion, state.real, offset, "character expansion")?;
            parse_colour(cursor, state, out)?;
        }
        (2, 14) => {
            let (index, offset) = cursor.int("bundle index")?;
            push_signed(out, index, state.index_bits, offset, "bundle index")?;
            let (style, offset) =
                cursor.enum_value(Vocabulary::InteriorStyles, "interior style")?;
            push_signed(
                out,
                i128::from(style),
                state.index_bits,
                offset,
                "interior style",
            )?;
            parse_colour(cursor, state, out)?;
            let (pattern, offset) = cursor.int("pattern index")?;
            push_signed(out, pattern, state.index_bits, offset, "pattern index")?;
            let (hatch, offset) = cursor.int("hatch index")?;
            push_signed(out, hatch, state.index_bits, offset, "hatch index")?;
        }
        (2, 15) => {
            let (index, offset) = cursor.int("bundle index")?;
            push_signed(out, index, state.index_bits, offset, "bundle index")?;
            let (edge_type, offset) = cursor.int("edge type")?;
            push_signed(out, edge_type, state.index_bits, offset, "edge type")?;
            let (width, offset) = cursor.real("edge width")?;
            push_real(out, width, state.real, offset, "edge width")?;
            parse_colour(cursor, state, out)?;
        }
        (2, 18) => parse_pattern_table(cursor, state, out)?,
        (4, 2) => parse_point_list(cursor, state, raw.incremental, out)?,
        (4, 8) => parse_polygon_set(cursor, state, raw.incremental, out)?,
        (4, 9) => parse_cell_array(cursor, state, out)?,
        (4, 10) => {
            let (id, offset) = cursor.int("GDP identifier")?;
            push_signed(out, id, state.integer_bits, offset, "GDP identifier")?;
            while !cursor.is_empty() {
                let (point, offset) = parse_point(cursor, state, "GDP point")?;
                push_point(out, point, state, offset)?;
            }
        }
        (4, 13) | (4, 14) => {
            for _ in 0..3 {
                let (point, offset) = parse_point(cursor, state, "arc point")?;
                push_point(out, point, state, offset)?;
            }
            if (raw.class, raw.id) == (4, 14) {
                let (close, offset) = parse_close_type(cursor)?;
                push_signed(
                    out,
                    i128::from(close),
                    state.integer_bits,
                    offset,
                    "close type",
                )?;
            }
        }
        (4, 15) | (4, 16) => {
            let (centre, offset) = parse_point(cursor, state, "centre")?;
            push_point(out, centre, state, offset)?;
            for _ in 0..2 {
                let (vector, offset) = parse_point(cursor, state, "arc vector")?;
                push_point(out, vector, state, offset)?;
            }
            let (radius, offset) = parse_vdc_scalar(cursor, state, "radius")?;
            push_vdc(out, radius, state, offset)?;
            if (raw.class, raw.id) == (4, 16) {
                let (close, offset) = parse_close_type(cursor)?;
                push_signed(
                    out,
                    i128::from(close),
                    state.integer_bits,
                    offset,
                    "close type",
                )?;
            }
        }
        (4, 18) | (4, 19) => {
            for _ in 0..3 {
                let (point, offset) = parse_point(cursor, state, "ellipse point")?;
                push_point(out, point, state, offset)?;
            }
            for _ in 0..2 {
                let (vector, offset) = parse_point(cursor, state, "arc vector")?;
                push_point(out, vector, state, offset)?;
            }
            if (raw.class, raw.id) == (4, 19) {
                let (close, offset) = parse_close_type(cursor)?;
                push_signed(
                    out,
                    i128::from(close),
                    state.integer_bits,
                    offset,
                    "close type",
                )?;
            }
        }
        (5, 16) => {
            for _ in 0..2 {
                let (vector, offset) = parse_point(cursor, state, "orientation vector")?;
                push_point(out, vector, state, offset)?;
            }
        }
        (5, 18) => {
            let h_token = cursor.next("horizontal alignment")?;
            let h = parse_alignment(h_token, cursor, true)?;
            let v_token = cursor.next("vertical alignment")?;
            let v = parse_alignment(v_token, cursor, false)?;
            push_signed(
                out,
                i128::from(h),
                state.integer_bits,
                h_token.offset,
                "horizontal alignment",
            )?;
            push_signed(
                out,
                i128::from(v),
                state.integer_bits,
                v_token.offset,
                "vertical alignment",
            )?;
            let (ch, offset) = cursor.real("continuous horizontal alignment")?;
            push_real(
                out,
                ch,
                state.real,
                offset,
                "continuous horizontal alignment",
            )?;
            let (cv, offset) = cursor.real("continuous vertical alignment")?;
            push_real(out, cv, state.real, offset, "continuous vertical alignment")?;
        }
        _ => parse_raw_fallback(cursor, out)?,
    }
    Ok(())
}

fn parse_viewport_mapping(token: &Token, cursor: &ParamCursor) -> Result<i64, ClearTextError> {
    match &token.kind {
        TokenKind::Word(text) => {
            names::viewport_mapping(text).ok_or_else(|| ClearTextError::UnknownEnumValue {
                offset: token.offset,
                vocabulary: "viewport mapping",
                value: text.clone(),
            })
        }
        TokenKind::Number(text) => parse_integer_literal(text)
            .map(|value| value as i64)
            .ok_or_else(|| ClearTextError::InvalidNumber {
                offset: token.offset,
                text: text.clone(),
            }),
        _ => Err(cursor.wrong(token.offset, "expected a viewport mapping value")),
    }
}

fn parse_viewport_alignment(token: &Token, cursor: &ParamCursor) -> Result<i64, ClearTextError> {
    match &token.kind {
        TokenKind::Word(text) => {
            names::viewport_alignment(text).ok_or_else(|| ClearTextError::UnknownEnumValue {
                offset: token.offset,
                vocabulary: "viewport alignment",
                value: text.clone(),
            })
        }
        TokenKind::Number(text) => parse_integer_literal(text)
            .map(|value| value as i64)
            .ok_or_else(|| ClearTextError::InvalidNumber {
                offset: token.offset,
                text: text.clone(),
            }),
        _ => Err(cursor.wrong(token.offset, "expected a viewport alignment value")),
    }
}

fn parse_alignment(
    token: &Token,
    cursor: &ParamCursor,
    horizontal: bool,
) -> Result<i64, ClearTextError> {
    let lookup = if horizontal {
        names::horizontal_alignment
    } else {
        names::vertical_alignment
    };
    match &token.kind {
        TokenKind::Word(text) => lookup(text).ok_or_else(|| ClearTextError::UnknownEnumValue {
            offset: token.offset,
            vocabulary: if horizontal {
                "horizontal alignment"
            } else {
                "vertical alignment"
            },
            value: text.clone(),
        }),
        TokenKind::Number(text) => parse_integer_literal(text)
            .map(|value| value as i64)
            .ok_or_else(|| ClearTextError::InvalidNumber {
                offset: token.offset,
                text: text.clone(),
            }),
        _ => Err(cursor.wrong(token.offset, "expected an alignment value")),
    }
}

fn parse_polygon_set(
    cursor: &mut ParamCursor,
    state: &CodecState,
    incremental: bool,
    out: &mut Vec<u8>,
) -> Result<(), ClearTextError> {
    let mut current = [0.0, 0.0];
    let mut first = true;
    while !cursor.is_empty() {
        let (point, offset) = if incremental {
            let (delta, offset) = parse_point(cursor, state, "polygon vertex")?;
            if first {
                current = delta;
            } else {
                current = [current[0] + delta[0], current[1] + delta[1]];
            }
            (current, offset)
        } else {
            parse_point(cursor, state, "polygon vertex")?
        };
        first = false;
        push_point(out, point, state, offset)?;
        let (flag, flag_off) = parse_edge_flag(cursor)?;
        push_signed(
            out,
            i128::from(flag),
            state.integer_bits,
            flag_off,
            "edge flag",
        )?;
    }
    Ok(())
}

fn parse_cell_array(
    cursor: &mut ParamCursor,
    state: &CodecState,
    out: &mut Vec<u8>,
) -> Result<(), ClearTextError> {
    for _ in 0..3 {
        let (point, offset) = parse_point(cursor, state, "cell array corner")?;
        push_point(out, point, state, offset)?;
    }
    let (nx, nx_off) = cursor.int("nx")?;
    let (ny, ny_off) = cursor.int("ny")?;
    if nx < 0 || ny < 0 || nx > i128::from(u32::MAX) || ny > i128::from(u32::MAX) {
        return Err(ClearTextError::ValueOutOfRange {
            offset: nx_off,
            detail: "cell array dimensions must be non-negative".to_string(),
        });
    }
    let (local, local_off) = cursor.int("local colour precision")?;
    let spec = CellSpec::from_local(state, local as i64, local_off)?;
    push_signed(out, nx, state.integer_bits, nx_off, "nx")?;
    push_signed(out, ny, state.integer_bits, ny_off, "ny")?;
    push_signed(
        out,
        local,
        state.integer_bits,
        local_off,
        "local colour precision",
    )?;
    push_signed(
        out,
        1,
        state.integer_bits,
        local_off,
        "cell representation mode",
    )?;
    let mut writer = BitWriter::new();
    let nx_usize = nx as usize;
    let ny_usize = ny as usize;
    for _ in 0..ny_usize {
        writer.align_16();
        for _ in 0..nx_usize {
            parse_colour_cell(cursor, spec, &mut writer)?;
        }
    }
    out.extend_from_slice(&writer.finish());
    Ok(())
}

fn parse_pattern_table(
    cursor: &mut ParamCursor,
    state: &CodecState,
    out: &mut Vec<u8>,
) -> Result<(), ClearTextError> {
    let (index, index_off) = cursor.int("pattern index")?;
    push_signed(out, index, state.index_bits, index_off, "pattern index")?;
    let (nx, nx_off) = cursor.int("nx")?;
    let (ny, ny_off) = cursor.int("ny")?;
    if nx < 0 || ny < 0 || nx > i128::from(u32::MAX) || ny > i128::from(u32::MAX) {
        return Err(ClearTextError::ValueOutOfRange {
            offset: nx_off,
            detail: "pattern dimensions must be non-negative".to_string(),
        });
    }
    let (local, local_off) = cursor.int("local colour precision")?;
    let spec = CellSpec::from_local(state, local as i64, local_off)?;
    push_signed(out, nx, state.integer_bits, nx_off, "nx")?;
    push_signed(out, ny, state.integer_bits, ny_off, "ny")?;
    push_signed(
        out,
        local,
        state.integer_bits,
        local_off,
        "local colour precision",
    )?;
    let mut writer = BitWriter::new();
    for _ in 0..ny as usize {
        writer.align_16();
        for _ in 0..nx as usize {
            parse_colour_cell(cursor, spec, &mut writer)?;
        }
    }
    out.extend_from_slice(&writer.finish());
    Ok(())
}

fn parse_raw_fallback(cursor: &mut ParamCursor, out: &mut Vec<u8>) -> Result<(), ClearTextError> {
    if cursor.is_empty() {
        return Ok(());
    }
    if cursor.remaining() == 1 {
        if let Some(Token {
            kind: TokenKind::String(bytes),
            ..
        }) = cursor.peek()
        {
            let bytes = bytes.clone();
            cursor.next("raw string")?;
            out.extend_from_slice(&bytes);
            return Ok(());
        }
    }
    let mut first = true;
    while !cursor.is_empty() {
        let token = cursor.next("raw parameter")?;
        if !first {
            out.push(b' ');
        }
        first = false;
        match &token.kind {
            TokenKind::Word(text) | TokenKind::Number(text) => {
                out.extend_from_slice(text.as_bytes())
            }
            TokenKind::String(bytes) => {
                out.push(b'\'');
                for &byte in bytes {
                    if byte == b'\'' {
                        out.push(b'\'');
                    }
                    out.push(byte);
                }
                out.push(b'\'');
            }
            TokenKind::LParen => out.push(b'('),
            TokenKind::RParen => out.push(b')'),
        }
    }
    Ok(())
}

/// Parse a clear-text CGM metafile into the document model.
///
/// # Errors
///
/// Returns a typed [`ClearTextError`] with the byte offset of the fault.
pub fn parse(bytes: &[u8]) -> Result<Document, ClearTextError> {
    let lexemes = lex(bytes)?;
    let raw_elements = group(&lexemes, bytes.len())?;
    let mut state = CodecState::default();
    let mut elements = Vec::with_capacity(raw_elements.len());
    for raw in &raw_elements {
        let Some(spec) = spec_for(raw.class, raw.id) else {
            return Err(ClearTextError::UnknownElement {
                offset: raw.name_offset,
                name: raw.name.to_string(),
            });
        };
        let mut cursor = ParamCursor::new(&raw.tokens, raw.name, raw.name_offset);
        let (params, effect) = parse_element(raw, spec, &mut cursor, &state)?;
        cursor.finish()?;
        if let Some(effect) = effect {
            state
                .apply(effect)
                .map_err(|_| ClearTextError::WrongParameters {
                    offset: raw.name_offset,
                    element: raw.name,
                    detail: "the element's state transition was rejected".to_string(),
                })?;
        }
        let span = Span {
            offset: raw.name_offset,
            len: raw.end - raw.name_offset,
        };
        elements.push(Element::from_cleartext(raw.class, raw.id, span, params));
    }
    Ok(Document::from_cleartext(bytes.to_vec(), elements))
}

/// Serialize a document to canonical clear-text bytes.
///
/// # Errors
///
/// Returns a typed error when an element has no clear-text name or its
/// binary parameter list cannot be decoded for rendering.
pub fn serialize(document: &Document) -> Result<Vec<u8>, ClearTextError> {
    let mut state = CodecState::default();
    let input = document.to_bytes();
    let mut out = Vec::new();
    for element in document.elements() {
        let Some(spec) = spec_for(element.class, element.id) else {
            return Err(ClearTextError::UnknownElement {
                offset: element.span.offset,
                name: format!("CLASS {} ELEMENT {}", element.class, element.id),
            });
        };
        let Some(name) = names::canonical_name(element.class, element.id) else {
            return Err(ClearTextError::UnknownElement {
                offset: element.span.offset,
                name: spec.name.to_string(),
            });
        };
        if (element.class, element.id) == (1, 16) {
            // The defaults replacement pair brackets other elements; the
            // canonical single-element form emits the opening delimiter.
        }
        let params = element.params(input);
        let mut tokens = Vec::new();
        let effect = format_element(
            element.class,
            element.id,
            spec,
            &params,
            &state,
            element.span.offset,
            &mut tokens,
        )?;
        out.extend_from_slice(name.as_bytes());
        for token in &tokens {
            out.push(b' ');
            out.extend_from_slice(token);
        }
        out.extend_from_slice(b";\n");
        if let Some(effect) = effect {
            state
                .apply(effect)
                .map_err(|_| ClearTextError::MalformedBinaryParameters {
                    offset: element.span.offset,
                    detail: "the element's state transition was rejected".to_string(),
                })?;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Binary-to-clear-text serializer
// ---------------------------------------------------------------------------

fn format_signed(value: i64) -> Vec<u8> {
    value.to_string().into_bytes()
}

fn format_unsigned(value: u64) -> Vec<u8> {
    value.to_string().into_bytes()
}

fn format_real(value: f64) -> Vec<u8> {
    if value == 0.0 {
        return b"0".to_vec();
    }
    let abs = value.abs();
    if abs < 1e-6 || abs >= 1e16 {
        format!("{value:E}").into_bytes()
    } else {
        format!("{value}").into_bytes()
    }
}

fn format_string(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 2);
    out.push(b'\'');
    for &byte in bytes {
        if byte == b'\'' {
            out.push(b'\'');
        } else if byte == b'~' {
            out.push(b'~');
        }
        out.push(byte);
    }
    out.push(b'\'');
    out
}

fn format_vdc(cursor: &mut BinCursor, state: &CodecState) -> Result<Vec<u8>, ClearTextError> {
    match state.vdc_type {
        VdcType::Integer => {
            let value = cursor.read_signed(state.vdc_integer_bits, "VDC")?;
            Ok(format_signed(value))
        }
        VdcType::Real => {
            let value = cursor.read_real(state.vdc_real, "VDC")?;
            Ok(format_real(value))
        }
    }
}

fn format_point(cursor: &mut BinCursor, state: &CodecState) -> Result<Vec<u8>, ClearTextError> {
    let x = format_vdc(cursor, state)?;
    let y = format_vdc(cursor, state)?;
    let mut out = Vec::new();
    out.push(b'(');
    out.extend_from_slice(&x);
    out.push(b',');
    out.extend_from_slice(&y);
    out.push(b')');
    Ok(out)
}

fn format_colour(
    cursor: &mut BinCursor,
    state: &CodecState,
    tokens: &mut Vec<Vec<u8>>,
) -> Result<(), ClearTextError> {
    match state.colour_mode {
        ColourMode::Indexed => {
            let value = cursor.read_unsigned(state.colour_index_bits, "colour index")?;
            tokens.push(format_unsigned(value));
        }
        ColourMode::Direct => {
            for _ in 0..3 {
                let value = cursor.read_unsigned(state.colour_bits, "colour component")?;
                tokens.push(format_unsigned(value));
            }
        }
    }
    Ok(())
}

fn format_colour_cell(
    reader: &mut BitReader,
    spec: CellSpec,
    tokens: &mut Vec<Vec<u8>>,
) -> Result<(), ClearTextError> {
    match spec {
        CellSpec::Indexed { bits } => {
            let value =
                reader
                    .read(bits)
                    .ok_or_else(|| ClearTextError::MalformedBinaryParameters {
                        offset: 0,
                        detail: "cell data is truncated".to_string(),
                    })?;
            tokens.push(format_unsigned(value));
        }
        CellSpec::Direct { bits } => {
            let r = reader
                .read(bits)
                .ok_or_else(|| ClearTextError::MalformedBinaryParameters {
                    offset: 0,
                    detail: "cell data is truncated".to_string(),
                })?;
            let g = reader
                .read(bits)
                .ok_or_else(|| ClearTextError::MalformedBinaryParameters {
                    offset: 0,
                    detail: "cell data is truncated".to_string(),
                })?;
            let b = reader
                .read(bits)
                .ok_or_else(|| ClearTextError::MalformedBinaryParameters {
                    offset: 0,
                    detail: "cell data is truncated".to_string(),
                })?;
            let mut token = Vec::new();
            token.push(b'(');
            token.extend_from_slice(format_unsigned(r).as_slice());
            token.push(b',');
            token.extend_from_slice(format_unsigned(g).as_slice());
            token.push(b',');
            token.extend_from_slice(format_unsigned(b).as_slice());
            token.push(b')');
            tokens.push(token);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn format_element(
    class: u8,
    id: u8,
    spec: &ElementSpec,
    params: &[u8],
    state: &CodecState,
    element_offset: usize,
    tokens: &mut Vec<Vec<u8>>,
) -> Result<Option<Effect>, ClearTextError> {
    let mut cursor = BinCursor::new(params, element_offset);
    let mut effect = None;
    match spec.kind {
        DecodeKind::Empty => {}
        DecodeKind::String => {
            let bytes = cursor.read_string("string")?;
            tokens.push(format_string(&bytes));
        }
        DecodeKind::Version => {
            let value = cursor.read_signed(state.integer_bits, "version")?;
            tokens.push(format_signed(value));
        }
        DecodeKind::Precision => {
            let value = cursor.read_signed(state.integer_bits, "precision")?;
            let bits = numbers::precision_bits(value).map_err(|_| {
                ClearTextError::UnsupportedPrecision {
                    offset: element_offset,
                    value,
                }
            })?;
            tokens.push(format_signed(value));
            effect = Some(match (class, id) {
                (1, 4) => Effect::IntegerPrecision(i64::from(bits)),
                (1, 6) => Effect::IndexPrecision(i64::from(bits)),
                (1, 7) => Effect::ColourPrecision(i64::from(bits)),
                (1, 13) => Effect::NamePrecision(i64::from(bits)),
                (3, 1) => Effect::VdcIntegerPrecision(i64::from(bits)),
                _ => {
                    return Err(ClearTextError::UnsupportedPrecision {
                        offset: element_offset,
                        value,
                    })
                }
            });
        }
        DecodeKind::RealPrecision => {
            let form = cursor.read_signed(state.integer_bits, "real precision form")?;
            let first = cursor.read_signed(state.integer_bits, "real precision width")?;
            let second = cursor.read_signed(state.integer_bits, "real precision width")?;
            let real_form = RealForm::from_parts(form, first, second).ok_or_else(|| {
                ClearTextError::MalformedBinaryParameters {
                    offset: element_offset,
                    detail: "invalid real precision form".to_string(),
                }
            })?;
            tokens.push(if form == 0 {
                b"FIXED".to_vec()
            } else {
                b"FLOATING".to_vec()
            });
            tokens.push(format_signed(first));
            tokens.push(format_signed(second));
            effect = Some(if (class, id) == (1, 5) {
                Effect::RealPrecision(real_form)
            } else {
                Effect::VdcRealPrecision(real_form)
            });
        }
        DecodeKind::VdcType => {
            let value = cursor.read_signed(state.integer_bits, "VDC type")?;
            tokens.push(
                names::vocabulary_name(Vocabulary::VdcTypes, value)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(value)),
            );
            effect = Some(Effect::VdcType(value));
        }
        DecodeKind::Enum => {
            let value = cursor.read_signed(state.integer_bits, "enumerated value")?;
            let vocabulary = spec.vocabulary.expect("enum elements carry a vocabulary");
            tokens.push(
                names::vocabulary_name(vocabulary, value)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(value)),
            );
            effect = match (class, id) {
                (2, 2) => Some(Effect::ColourMode(value)),
                (2, 3) => Some(Effect::LineMode(value)),
                (2, 4) => Some(Effect::MarkerMode(value)),
                (2, 5) => Some(Effect::EdgeMode(value)),
                _ => None,
            };
        }
        DecodeKind::CodingAnnouncer => {
            let value = cursor.read_signed(state.integer_bits, "coding announcer")?;
            tokens.push(
                names::vocabulary_name(Vocabulary::CodingAnnouncers, value)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(value)),
            );
        }
        DecodeKind::ScalingMode => {
            let mode = cursor.read_signed(state.integer_bits, "scaling mode")?;
            tokens.push(
                names::vocabulary_name(Vocabulary::ScalingModes, mode)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(mode)),
            );
            let factor = cursor.read_real(state.real, "scale factor")?;
            tokens.push(format_real(factor));
        }
        DecodeKind::Colour => format_colour(&mut cursor, state, tokens)?,
        DecodeKind::ColourIndex => {
            let value = cursor.read_unsigned(state.colour_index_bits, "colour index")?;
            tokens.push(format_unsigned(value));
        }
        DecodeKind::Index => {
            let value = cursor.read_signed(state.index_bits, "index")?;
            tokens.push(format_signed(value));
        }
        DecodeKind::Real => {
            let value = cursor.read_real(state.real, "real")?;
            tokens.push(format_real(value));
        }
        DecodeKind::Vdc => {
            tokens.push(format_vdc(&mut cursor, state)?);
        }
        DecodeKind::LineSize | DecodeKind::EdgeSize | DecodeKind::MarkerSize => {
            let mode = match spec.kind {
                DecodeKind::LineSize => state.line_mode,
                DecodeKind::EdgeSize => state.edge_mode,
                _ => state.marker_mode,
            };
            if mode == SizeMode::Absolute {
                tokens.push(format_vdc(&mut cursor, state)?);
            } else {
                let value = cursor.read_real(state.real, "size")?;
                tokens.push(format_real(value));
            }
        }
        DecodeKind::PointList => {
            while !cursor.is_empty() {
                tokens.push(format_point(&mut cursor, state)?);
            }
        }
        DecodeKind::Extent => {
            tokens.push(format_point(&mut cursor, state)?);
            tokens.push(format_point(&mut cursor, state)?);
        }
        DecodeKind::Circle => {
            tokens.push(format_point(&mut cursor, state)?);
            tokens.push(format_vdc(&mut cursor, state)?);
        }
        DecodeKind::Ellipse => {
            for _ in 0..3 {
                tokens.push(format_point(&mut cursor, state)?);
            }
        }
        DecodeKind::Text => {
            tokens.push(format_point(&mut cursor, state)?);
            let flag = cursor.read_signed(state.integer_bits, "final flag")?;
            tokens.push(if flag == 0 {
                b"NOTFINAL".to_vec()
            } else if flag == 1 {
                b"FINAL".to_vec()
            } else {
                format_signed(flag)
            });
            let bytes = cursor.read_string("text string")?;
            tokens.push(format_string(&bytes));
        }
        DecodeKind::RestrictedText => {
            tokens.push(format_vdc(&mut cursor, state)?);
            tokens.push(format_vdc(&mut cursor, state)?);
            tokens.push(format_point(&mut cursor, state)?);
            let flag = cursor.read_signed(state.integer_bits, "final flag")?;
            tokens.push(if flag == 0 {
                b"NOTFINAL".to_vec()
            } else if flag == 1 {
                b"FINAL".to_vec()
            } else {
                format_signed(flag)
            });
            let bytes = cursor.read_string("text string")?;
            tokens.push(format_string(&bytes));
        }
        DecodeKind::FontList => {
            while !cursor.is_empty() {
                let bytes = cursor.read_string("font name")?;
                tokens.push(format_string(&bytes));
            }
        }
        DecodeKind::Raw => format_raw(class, id, &mut cursor, state, tokens)?,
    }
    if (class, id) == (0, 3) {
        effect = Some(Effect::ResetPicture);
    }
    if !cursor.is_empty() {
        return Err(ClearTextError::MalformedBinaryParameters {
            offset: element_offset,
            detail: format!("{} trailing parameter octets", cursor.remaining_len()),
        });
    }
    Ok(effect)
}

fn format_raw(
    class: u8,
    id: u8,
    cursor: &mut BinCursor,
    state: &CodecState,
    tokens: &mut Vec<Vec<u8>>,
) -> Result<(), ClearTextError> {
    let element_offset = cursor.element_offset();
    match (class, id) {
        (0, 0) | (0, 8) => {}
        (0, 6) | (0, 16) => {
            if !cursor.is_empty() {
                let value = cursor.read_signed(state.integer_bits, "identifier")?;
                tokens.push(format_signed(value));
            }
        }
        (1, 9) => {
            for _ in 0..6 {
                let value = cursor.read_signed(state.integer_bits, "colour value extent")?;
                tokens.push(format_signed(value));
            }
        }
        (1, 11) => {
            while !cursor.is_empty() {
                let designator =
                    cursor.read_signed(state.integer_bits, "character set designator")?;
                tokens.push(
                    names::charset_designator_name(designator)
                        .map(|name| name.as_bytes().to_vec())
                        .unwrap_or_else(|| format_signed(designator)),
                );
                let tail = cursor.read_string("character set tail")?;
                tokens.push(format_string(&tail));
            }
        }
        (2, 8) => {
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_point(cursor, state)?);
        }
        (2, 10) => {
            let first = cursor.read_signed(state.integer_bits, "viewport mapping")?;
            let second = cursor.read_signed(state.integer_bits, "viewport horizontal mapping")?;
            let third = cursor.read_signed(state.integer_bits, "viewport vertical mapping")?;
            tokens.push(
                names::viewport_mapping_name(first)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(first)),
            );
            tokens.push(
                names::viewport_alignment_name(second)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(second)),
            );
            tokens.push(
                names::viewport_vertical_name(third)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(third)),
            );
        }
        (2, 11) => {
            let index = cursor.read_signed(state.index_bits, "bundle index")?;
            let line_type = cursor.read_signed(state.index_bits, "line type")?;
            let width = cursor.read_real(state.real, "line width")?;
            tokens.push(format_signed(index));
            tokens.push(format_signed(line_type));
            tokens.push(format_real(width));
            format_colour(cursor, state, tokens)?;
        }
        (2, 12) => {
            let index = cursor.read_signed(state.index_bits, "bundle index")?;
            let marker_type = cursor.read_signed(state.index_bits, "marker type")?;
            let size = cursor.read_real(state.real, "marker size")?;
            tokens.push(format_signed(index));
            tokens.push(format_signed(marker_type));
            tokens.push(format_real(size));
            format_colour(cursor, state, tokens)?;
        }
        (2, 13) => {
            let index = cursor.read_signed(state.index_bits, "bundle index")?;
            let font = cursor.read_signed(state.index_bits, "font index")?;
            let precision = cursor.read_signed(state.index_bits, "text precision")?;
            let spacing = cursor.read_real(state.real, "character spacing")?;
            let expansion = cursor.read_real(state.real, "character expansion")?;
            tokens.push(format_signed(index));
            tokens.push(format_signed(font));
            tokens.push(
                names::vocabulary_name(Vocabulary::TextPrecisions, precision)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(precision)),
            );
            tokens.push(format_real(spacing));
            tokens.push(format_real(expansion));
            format_colour(cursor, state, tokens)?;
        }
        (2, 14) => {
            let index = cursor.read_signed(state.index_bits, "bundle index")?;
            let style = cursor.read_signed(state.index_bits, "interior style")?;
            tokens.push(format_signed(index));
            tokens.push(
                names::vocabulary_name(Vocabulary::InteriorStyles, style)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(style)),
            );
            format_colour(cursor, state, tokens)?;
            let pattern = cursor.read_signed(state.index_bits, "pattern index")?;
            let hatch = cursor.read_signed(state.index_bits, "hatch index")?;
            tokens.push(format_signed(pattern));
            tokens.push(format_signed(hatch));
        }
        (2, 15) => {
            let index = cursor.read_signed(state.index_bits, "bundle index")?;
            let edge_type = cursor.read_signed(state.index_bits, "edge type")?;
            let width = cursor.read_real(state.real, "edge width")?;
            tokens.push(format_signed(index));
            tokens.push(format_signed(edge_type));
            tokens.push(format_real(width));
            format_colour(cursor, state, tokens)?;
        }
        (2, 18) => {
            let index = cursor.read_signed(state.index_bits, "pattern index")?;
            let nx = cursor.read_signed(state.integer_bits, "nx")?;
            let ny = cursor.read_signed(state.integer_bits, "ny")?;
            let local = cursor.read_signed(state.integer_bits, "local colour precision")?;
            tokens.push(format_signed(index));
            tokens.push(format_signed(nx));
            tokens.push(format_signed(ny));
            tokens.push(format_signed(local));
            if nx < 0 || ny < 0 {
                return Err(ClearTextError::MalformedBinaryParameters {
                    offset: element_offset,
                    detail: "negative pattern dimensions".to_string(),
                });
            }
            let spec = CellSpec::from_local(state, local, element_offset)?;
            let data = cursor.remaining_bytes();
            let mut reader = BitReader::new(data);
            for _ in 0..ny {
                reader.align_16();
                for _ in 0..nx {
                    format_colour_cell(&mut reader, spec, tokens)?;
                }
            }
            cursor.consume_rest();
        }
        (4, 2) => {
            while !cursor.is_empty() {
                tokens.push(format_point(cursor, state)?);
            }
        }
        (4, 8) => {
            while !cursor.is_empty() {
                tokens.push(format_point(cursor, state)?);
                let flag = cursor.read_signed(state.integer_bits, "edge flag")?;
                tokens.push(
                    names::edge_flag_name(flag)
                        .map(|name| name.as_bytes().to_vec())
                        .unwrap_or_else(|| format_signed(flag)),
                );
            }
        }
        (4, 9) => {
            for _ in 0..3 {
                tokens.push(format_point(cursor, state)?);
            }
            let nx = cursor.read_signed(state.integer_bits, "nx")?;
            let ny = cursor.read_signed(state.integer_bits, "ny")?;
            let local = cursor.read_signed(state.integer_bits, "local colour precision")?;
            let mode = cursor.read_signed(state.integer_bits, "cell representation mode")?;
            if nx < 0 || ny < 0 {
                return Err(ClearTextError::MalformedBinaryParameters {
                    offset: element_offset,
                    detail: "negative cell array dimensions".to_string(),
                });
            }
            if mode != 1 {
                return Err(ClearTextError::MalformedBinaryParameters {
                    offset: element_offset,
                    detail: format!("cell representation mode {mode} cannot be rendered"),
                });
            }
            tokens.push(format_signed(nx));
            tokens.push(format_signed(ny));
            tokens.push(format_signed(local));
            let spec = CellSpec::from_local(state, local, element_offset)?;
            let data = cursor.remaining_bytes();
            let mut reader = BitReader::new(data);
            for _ in 0..ny {
                reader.align_16();
                for _ in 0..nx {
                    format_colour_cell(&mut reader, spec, tokens)?;
                }
            }
            cursor.consume_rest();
        }
        (4, 10) => {
            let gdp_id = cursor.read_signed(state.integer_bits, "GDP identifier")?;
            tokens.push(format_signed(gdp_id));
            while !cursor.is_empty() {
                tokens.push(format_point(cursor, state)?);
            }
        }
        (4, 13) | (4, 14) => {
            for _ in 0..3 {
                tokens.push(format_point(cursor, state)?);
            }
            if (class, id) == (4, 14) {
                let close = cursor.read_signed(state.integer_bits, "close type")?;
                tokens.push(
                    names::close_type_name(close)
                        .map(|name| name.as_bytes().to_vec())
                        .unwrap_or_else(|| format_signed(close)),
                );
            }
        }
        (4, 15) | (4, 16) => {
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_vdc(cursor, state)?);
            if (class, id) == (4, 16) {
                let close = cursor.read_signed(state.integer_bits, "close type")?;
                tokens.push(
                    names::close_type_name(close)
                        .map(|name| name.as_bytes().to_vec())
                        .unwrap_or_else(|| format_signed(close)),
                );
            }
        }
        (4, 18) | (4, 19) => {
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_point(cursor, state)?);
            if (class, id) == (4, 19) {
                let close = cursor.read_signed(state.integer_bits, "close type")?;
                tokens.push(
                    names::close_type_name(close)
                        .map(|name| name.as_bytes().to_vec())
                        .unwrap_or_else(|| format_signed(close)),
                );
            }
        }
        (5, 16) => {
            tokens.push(format_point(cursor, state)?);
            tokens.push(format_point(cursor, state)?);
        }
        (5, 18) => {
            let h = cursor.read_signed(state.integer_bits, "horizontal alignment")?;
            let v = cursor.read_signed(state.integer_bits, "vertical alignment")?;
            let ch = cursor.read_real(state.real, "continuous horizontal alignment")?;
            let cv = cursor.read_real(state.real, "continuous vertical alignment")?;
            tokens.push(
                names::horizontal_alignment_name(h)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(h)),
            );
            tokens.push(
                names::vertical_alignment_name(v)
                    .map(|name| name.as_bytes().to_vec())
                    .unwrap_or_else(|| format_signed(v)),
            );
            tokens.push(format_real(ch));
            tokens.push(format_real(cv));
        }
        _ => {
            let data = cursor.remaining_bytes().to_vec();
            if !data.is_empty() {
                tokens.push(format_string(&data));
            }
            cursor.consume_rest();
        }
    }
    Ok(())
}

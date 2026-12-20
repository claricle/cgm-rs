//! Number and precision machinery shared by the clear-text parser and
//! serializer, mirroring the binary encoding's switchable widths.

use crate::cleartext::ClearTextError;

/// How reals are encoded in the binary encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealForm {
    Fixed { whole: u8, fraction: u8 },
    Floating { exponent: u8, mantissa: u8 },
}

impl Default for RealForm {
    fn default() -> Self {
        RealForm::Fixed {
            whole: 16,
            fraction: 16,
        }
    }
}

impl RealForm {
    /// Validate a fixed or floating real precision declaration, mirroring
    /// the binary projection decoder's validity rules.
    pub fn from_parts(form: i64, first: i64, second: i64) -> Option<Self> {
        if !(0..=255).contains(&first) || !(0..=255).contains(&second) {
            return None;
        }
        match form {
            0 => {
                let whole = first as u8;
                let fraction = second as u8;
                let total = u16::from(whole) + u16::from(fraction);
                ((total == 32 || total == 64)
                    && whole.is_multiple_of(8)
                    && fraction.is_multiple_of(8))
                .then_some(RealForm::Fixed { whole, fraction })
            }
            1 => {
                let exponent = first as u8;
                let mantissa = second as u8;
                let total = 1 + u16::from(exponent) + u16::from(mantissa);
                ((total == 32 || total == 64) && (1..64).contains(&exponent))
                    .then_some(RealForm::Floating { exponent, mantissa })
            }
            _ => None,
        }
    }

    pub fn parts(self) -> (i64, i64, i64) {
        match self {
            RealForm::Fixed { whole, fraction } => (0, i64::from(whole), i64::from(fraction)),
            RealForm::Floating { exponent, mantissa } => {
                (1, i64::from(exponent), i64::from(mantissa))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VdcType {
    Integer,
    Real,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourMode {
    Indexed,
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeMode {
    Absolute,
    Scaled,
    Fractional,
    Millimetres,
}

impl SizeMode {
    pub fn from_value(value: i64) -> Option<Self> {
        match value {
            0 => Some(SizeMode::Absolute),
            1 => Some(SizeMode::Scaled),
            2 => Some(SizeMode::Fractional),
            3 => Some(SizeMode::Millimetres),
            _ => None,
        }
    }
}

/// The precision state that governs parameter encoding, matching the
/// defaults and picture-scoped resets of the binary encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecState {
    pub integer_bits: u8,
    pub index_bits: u8,
    pub colour_bits: u8,
    pub colour_index_bits: u8,
    pub name_bits: u8,
    pub vdc_integer_bits: u8,
    pub real: RealForm,
    pub vdc_real: RealForm,
    pub vdc_type: VdcType,
    pub colour_mode: ColourMode,
    pub line_mode: SizeMode,
    pub marker_mode: SizeMode,
    pub edge_mode: SizeMode,
}

impl Default for CodecState {
    fn default() -> Self {
        Self {
            integer_bits: 16,
            index_bits: 16,
            colour_bits: 8,
            colour_index_bits: 8,
            name_bits: 16,
            vdc_integer_bits: 16,
            real: RealForm::default(),
            vdc_real: RealForm::default(),
            vdc_type: VdcType::Integer,
            colour_mode: ColourMode::Indexed,
            line_mode: SizeMode::Scaled,
            marker_mode: SizeMode::Scaled,
            edge_mode: SizeMode::Scaled,
        }
    }
}

impl CodecState {
    pub fn reset_picture(&mut self) {
        self.vdc_integer_bits = 16;
        self.vdc_real = RealForm::default();
        self.colour_mode = ColourMode::Indexed;
        self.line_mode = SizeMode::Scaled;
        self.marker_mode = SizeMode::Scaled;
        self.edge_mode = SizeMode::Scaled;
    }
}

/// A state change an element carries out after its parameters decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    ResetPicture,
    VdcType(i64),
    IntegerPrecision(i64),
    IndexPrecision(i64),
    ColourPrecision(i64),
    NamePrecision(i64),
    RealPrecision(RealForm),
    VdcIntegerPrecision(i64),
    VdcRealPrecision(RealForm),
    ColourMode(i64),
    LineMode(i64),
    MarkerMode(i64),
    EdgeMode(i64),
}

impl CodecState {
    pub fn apply(&mut self, effect: Effect) -> Result<(), ()> {
        match effect {
            Effect::ResetPicture => self.reset_picture(),
            Effect::VdcType(value) => match value {
                0 => self.vdc_type = VdcType::Integer,
                1 => self.vdc_type = VdcType::Real,
                _ => return Err(()),
            },
            Effect::IntegerPrecision(bits) => self.integer_bits = precision_bits(bits)?,
            Effect::IndexPrecision(bits) => self.index_bits = precision_bits(bits)?,
            Effect::ColourPrecision(bits) => self.colour_bits = precision_bits(bits)?,
            Effect::NamePrecision(bits) => self.name_bits = precision_bits(bits)?,
            Effect::RealPrecision(form) => self.real = form,
            Effect::VdcIntegerPrecision(bits) => self.vdc_integer_bits = precision_bits(bits)?,
            Effect::VdcRealPrecision(form) => self.vdc_real = form,
            Effect::ColourMode(value) => match value {
                0 => self.colour_mode = ColourMode::Indexed,
                1 => self.colour_mode = ColourMode::Direct,
                _ => return Err(()),
            },
            Effect::LineMode(value) => self.line_mode = SizeMode::from_value(value).ok_or(())?,
            Effect::MarkerMode(value) => self.marker_mode = SizeMode::from_value(value).ok_or(())?,
            Effect::EdgeMode(value) => self.edge_mode = SizeMode::from_value(value).ok_or(())?,
        }
        Ok(())
    }
}

pub fn precision_bits(value: i64) -> Result<u8, ()> {
    match value {
        8 | 16 | 24 | 32 => Ok(value as u8),
        _ => Err(()),
    }
}

pub fn push_signed(
    out: &mut Vec<u8>,
    value: i128,
    bits: u8,
    offset: usize,
    what: &str,
) -> Result<(), ClearTextError> {
    if bits == 0 || bits > 64 || !bits.is_multiple_of(8) {
        return Err(ClearTextError::UnsupportedPrecision {
            offset,
            value: i64::from(bits),
        });
    }
    let shift = bits - 1;
    let min = -(1i128 << shift);
    let max = (1i128 << shift) - 1;
    if value < min || value > max {
        return Err(ClearTextError::ValueOutOfRange {
            offset,
            detail: format!("{what} value {value} does not fit in a signed {bits}-bit field"),
        });
    }
    let bytes = (value as i64).to_be_bytes();
    out.extend_from_slice(&bytes[8 - usize::from(bits / 8)..]);
    Ok(())
}

pub fn push_unsigned(
    out: &mut Vec<u8>,
    value: u128,
    bits: u8,
    offset: usize,
    what: &str,
) -> Result<(), ClearTextError> {
    if bits == 0 || bits > 64 || !bits.is_multiple_of(8) {
        return Err(ClearTextError::UnsupportedPrecision {
            offset,
            value: i64::from(bits),
        });
    }
    let max = (1u128 << bits) - 1;
    if value > max {
        return Err(ClearTextError::ValueOutOfRange {
            offset,
            detail: format!("{what} value {value} does not fit in an unsigned {bits}-bit field"),
        });
    }
    let bytes = (value as u64).to_be_bytes();
    out.extend_from_slice(&bytes[8 - usize::from(bits / 8)..]);
    Ok(())
}

pub fn push_string(out: &mut Vec<u8>, bytes: &[u8]) {
    if bytes.len() < 255 {
        out.push(bytes.len() as u8);
        out.extend_from_slice(bytes);
        return;
    }
    out.push(255);
    let chunks: Vec<&[u8]> = bytes.chunks(0x7FFF).collect();
    for (index, chunk) in chunks.iter().enumerate() {
        let mut word = chunk.len() as u16 & 0x7FFF;
        if index + 1 < chunks.len() {
            word |= 0x8000;
        }
        out.extend_from_slice(&word.to_be_bytes());
        out.extend_from_slice(chunk);
    }
}

/// Encode a real value in the binary encoding's current real form.
pub fn push_real(
    out: &mut Vec<u8>,
    value: f64,
    form: RealForm,
    offset: usize,
    what: &str,
) -> Result<(), ClearTextError> {
    if !value.is_finite() {
        return Err(ClearTextError::ValueOutOfRange {
            offset,
            detail: format!("{what} value is not finite"),
        });
    }
    match form {
        RealForm::Fixed { whole, fraction } => {
            let denom = 1i128 << fraction;
            let scaled = value * (denom as f64);
            if !scaled.is_finite() || scaled.abs() > (1i128 << 120) as f64 {
                return Err(ClearTextError::ValueOutOfRange {
                    offset,
                    detail: format!("{what} value {value} does not fit the fixed real form"),
                });
            }
            let total = scaled.round() as i128;
            let whole_part = total.div_euclid(denom);
            let fraction_part = total.rem_euclid(denom);
            push_signed(out, whole_part, whole, offset, what)?;
            push_unsigned(out, fraction_part as u128, fraction, offset, what)?;
        }
        RealForm::Floating { exponent, mantissa } => {
            let total_bits = 1u16 + u16::from(exponent) + u16::from(mantissa);
            if total_bits != 32 && total_bits != 64 {
                return Err(ClearTextError::ValueOutOfRange {
                    offset,
                    detail: format!("{what} real form is not 32 or 64 bits"),
                });
            }
            let bits = if value == 0.0 {
                0u64
            } else if exponent == 11 && mantissa == 52 {
                let raw = value.to_bits();
                let exp_field = (raw >> 52) & 0x7FF;
                if exp_field == 0x7FF || (exp_field == 0 && value != 0.0) {
                    return Err(ClearTextError::ValueOutOfRange {
                        offset,
                        detail: format!("{what} value {value} cannot be encoded in IEEE double"),
                    });
                }
                raw
            } else if exponent == 8 && mantissa == 23 {
                let narrowed = value as f32;
                if !narrowed.is_finite() {
                    return Err(ClearTextError::ValueOutOfRange {
                        offset,
                        detail: format!("{what} value {value} does not fit a 32-bit float"),
                    });
                }
                let raw = u64::from(narrowed.to_bits());
                let exp_field = (raw >> 23) & 0xFF;
                if exp_field == 0xFF {
                    return Err(ClearTextError::ValueOutOfRange {
                        offset,
                        detail: format!("{what} value {value} does not fit a 32-bit float"),
                    });
                }
                raw
            } else {
                encode_generic_float(value, exponent, mantissa, offset, what)?
            };
            push_unsigned(out, u128::from(bits), total_bits as u8, offset, what)?;
        }
    }
    Ok(())
}

fn encode_generic_float(
    value: f64,
    exponent_bits: u8,
    mantissa_bits: u8,
    offset: usize,
    what: &str,
) -> Result<u64, ClearTextError> {
    let abs = value.abs();
    let exponent_max = (1u64 << exponent_bits) - 1;
    let bias = (1i64 << (exponent_bits - 1)) - 1;
    let mut exp = abs.log2().floor() as i64;
    if !abs.is_finite() || abs == 0.0 {
        return Err(ClearTextError::ValueOutOfRange {
            offset,
            detail: format!("{what} value {value} cannot be encoded"),
        });
    }
    let mut fraction = abs / 2f64.powi(exp as i32) - 1.0;
    let scale = 2f64.powi(i32::from(mantissa_bits));
    let mut mantissa = (fraction * scale).round() as u64;
    let limit = 1u64 << mantissa_bits;
    if mantissa >= limit {
        mantissa = 0;
        exp += 1;
        fraction = 0.0;
    }
    let _ = fraction;
    let exp_field = exp + bias;
    if exp_field <= 0 || exp_field as u64 >= exponent_max {
        return Err(ClearTextError::ValueOutOfRange {
            offset,
            detail: format!("{what} value {value} does not fit the floating real form"),
        });
    }
    let sign = u64::from(value.is_sign_negative() && value != 0.0);
    let total = 1u64 + u64::from(exponent_bits) + u64::from(mantissa_bits);
    let raw =
        (sign << (total - 1)) | ((exp_field as u64) << mantissa_bits) | (mantissa & (limit - 1));
    Ok(raw)
}

/// A binary cursor over one parameter list.
pub struct BinCursor<'a> {
    data: &'a [u8],
    pos: usize,
    element_offset: usize,
}

impl<'a> BinCursor<'a> {
    pub fn new(data: &'a [u8], element_offset: usize) -> Self {
        Self {
            data,
            pos: 0,
            element_offset,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    pub fn remaining_len(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn remaining_bytes(&self) -> &'a [u8] {
        &self.data[self.pos.min(self.data.len())..]
    }

    pub fn consume_rest(&mut self) {
        self.pos = self.data.len();
    }

    pub fn element_offset(&self) -> usize {
        self.element_offset
    }

    pub fn error(&self, detail: impl Into<String>) -> ClearTextError {
        ClearTextError::MalformedBinaryParameters {
            offset: self.element_offset,
            detail: detail.into(),
        }
    }

    pub fn take(&mut self, len: usize, what: &str) -> Result<&'a [u8], ClearTextError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| self.error(format!("{what} length overflows")))?;
        if end > self.data.len() {
            return Err(self.error(format!("{what} runs past the parameter list")));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub fn read_unsigned(&mut self, bits: u8, what: &str) -> Result<u64, ClearTextError> {
        if bits == 0 || bits > 64 || !bits.is_multiple_of(8) {
            return Err(ClearTextError::UnsupportedPrecision {
                offset: self.element_offset,
                value: i64::from(bits),
            });
        }
        let bytes = self.take(usize::from(bits / 8), what)?;
        let mut value = 0u64;
        for &byte in bytes {
            value = (value << 8) | u64::from(byte);
        }
        Ok(value)
    }

    pub fn read_signed(&mut self, bits: u8, what: &str) -> Result<i64, ClearTextError> {
        let raw = self.read_unsigned(bits, what)?;
        if bits == 64 {
            return Ok(raw as i64);
        }
        let sign_bit = 1u64 << (bits - 1);
        if raw & sign_bit != 0 {
            let mask = (1u64 << bits) - 1;
            Ok((raw | !mask) as i64)
        } else {
            Ok(raw as i64)
        }
    }

    pub fn read_real(&mut self, form: RealForm, what: &str) -> Result<f64, ClearTextError> {
        match form {
            RealForm::Fixed { whole, fraction } => {
                let whole_part = self.read_signed(whole, what)?;
                let fraction_part = self.read_unsigned(fraction, what)?;
                let denom = 2f64.powi(i32::from(fraction));
                Ok(whole_part as f64 + fraction_part as f64 / denom)
            }
            RealForm::Floating { exponent, mantissa } => {
                let total = 1u16 + u16::from(exponent) + u16::from(mantissa);
                if total != 32 && total != 64 {
                    return Err(self.error("floating real form is not 32 or 64 bits"));
                }
                let raw = self.read_unsigned(total as u8, what)?;
                let sign = (raw >> (total - 1)) & 1;
                let exponent_mask = (1u64 << exponent) - 1;
                let exp_field = (raw >> mantissa) & exponent_mask;
                if exp_field == exponent_mask {
                    return Err(self.error("reserved floating-point exponent"));
                }
                if exp_field == 0 {
                    return Ok(0.0);
                }
                let fraction_mask = if mantissa == 0 {
                    0
                } else {
                    (1u64 << mantissa) - 1
                };
                let fraction = raw & fraction_mask;
                let bias = (1i64 << (exponent - 1)) - 1;
                let exponent_value = exp_field as i64 - bias;
                let mantissa_value = 1.0 + fraction as f64 / 2f64.powi(i32::from(mantissa));
                let magnitude = if exponent_value > 1024 {
                    f64::INFINITY
                } else if exponent_value < -1074 {
                    0.0
                } else {
                    mantissa_value * 2f64.powi(exponent_value as i32)
                };
                Ok(if sign == 1 { -magnitude } else { magnitude })
            }
        }
    }

    pub fn read_string(&mut self, what: &str) -> Result<Vec<u8>, ClearTextError> {
        let length = self.read_unsigned(8, what)? as usize;
        if length < 255 {
            return Ok(self.take(length, what)?.to_vec());
        }
        let mut out = Vec::new();
        loop {
            let word = self.read_unsigned(16, what)? as u16;
            let piece = usize::from(word & 0x7FFF);
            out.extend_from_slice(self.take(piece, what)?);
            if word & 0x8000 == 0 {
                break;
            }
        }
        Ok(out)
    }
}

/// How the cells of a CELL ARRAY or PATTERN TABLE are represented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellSpec {
    Indexed { bits: u8 },
    Direct { bits: u8 },
}

impl CellSpec {
    pub fn from_local(
        state: &CodecState,
        local: i64,
        offset: usize,
    ) -> Result<Self, ClearTextError> {
        let bits = match state.colour_mode {
            ColourMode::Indexed => {
                if local == 0 {
                    state.colour_index_bits
                } else if (1..=64).contains(&local) {
                    local as u8
                } else {
                    return Err(ClearTextError::ValueOutOfRange {
                        offset,
                        detail: format!("local colour precision {local} is not usable"),
                    });
                }
            }
            ColourMode::Direct => {
                if local == 0 {
                    state.colour_bits
                } else if local > 0 && local <= 255 {
                    // Direct colour values in CGM carry three components;
                    // the local precision value follows the binary
                    // encoding's bit-total convention (24 -> 8 bits per
                    // component) when it is a multiple of three.
                    let value = local as u8;
                    if value >= 3 && value.is_multiple_of(3) {
                        value / 3
                    } else {
                        value
                    }
                } else {
                    return Err(ClearTextError::ValueOutOfRange {
                        offset,
                        detail: format!("local colour precision {local} is not usable"),
                    });
                }
            }
        };
        if bits == 0 || bits > 64 {
            return Err(ClearTextError::ValueOutOfRange {
                offset,
                detail: "local colour precision yields zero-width cells".to_string(),
            });
        }
        Ok(match state.colour_mode {
            ColourMode::Indexed => CellSpec::Indexed { bits },
            ColourMode::Direct => CellSpec::Direct { bits },
        })
    }
}

/// A most-significant-bit-first bit writer for packed cell rows.
pub struct BitWriter {
    out: Vec<u8>,
    bit_len: usize,
}

impl BitWriter {
    pub fn new() -> Self {
        Self {
            out: Vec::new(),
            bit_len: 0,
        }
    }

    pub fn align_16(&mut self) {
        let remainder = self.bit_len % 16;
        if remainder != 0 {
            let pad = 16 - remainder;
            for _ in 0..pad {
                self.push_bit(false);
            }
        }
    }

    fn push_bit(&mut self, bit: bool) {
        let byte_index = self.bit_len / 8;
        if byte_index >= self.out.len() {
            self.out.push(0);
        }
        if bit {
            let bit_index = 7 - (self.bit_len % 8);
            self.out[byte_index] |= 1 << bit_index;
        }
        self.bit_len += 1;
    }

    pub fn push(&mut self, value: u64, bits: u8) {
        for shift in (0..bits).rev() {
            self.push_bit((value >> shift) & 1 != 0);
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        if !self.bit_len.is_multiple_of(8) {
            let pad = 8 - (self.bit_len % 8);
            for _ in 0..pad {
                self.push_bit(false);
            }
        }
        self.out
    }
}

/// A most-significant-bit-first bit reader over packed cell rows.
pub struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    pub fn align_16(&mut self) {
        let remainder = self.bit_pos % 16;
        if remainder != 0 {
            self.bit_pos += 16 - remainder;
        }
    }

    pub fn read(&mut self, bits: u8) -> Option<u64> {
        if self.bit_pos.checked_add(bits as usize)? > self.data.len() * 8 {
            return None;
        }
        let mut value = 0u64;
        for _ in 0..bits {
            let byte_index = self.bit_pos / 8;
            let bit_index = 7 - (self.bit_pos % 8);
            let bit = (self.data[byte_index] >> bit_index) & 1;
            value = (value << 1) | u64::from(bit);
            self.bit_pos += 1;
        }
        Some(value)
    }
}

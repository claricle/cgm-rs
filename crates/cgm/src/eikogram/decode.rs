//! Decoding the CGM element stream into the projection's raw drawing
//! operations (the CGM side of the `eikogram` projection).
//!
//! The binary encoding carries no fixed parameter widths: the precision
//! elements change the byte width of every parameter that follows them, and
//! the picture descriptor and control widths take their defaults again at
//! every `BEGIN PICTURE`. This module carries that state (mirroring the
//! eikogram/eikogram-cgm-ruby gem's parser state) and turns the drawing-relevant elements
//! into [`RawOp`] values in VDC space. Stream-level descriptors and
//! delimiters that do not affect drawing semantics are consumed as envelope
//! metadata; drawing content that the Eikogram Drawing Model cannot carry is
//! recorded in the [`LossReport`].

use std::collections::HashMap;

use ::eikogram::{Color, LossReport};

use crate::cleartext::numbers::BitReader;
use crate::{name_for, spec_for, Document};

/// A point in VDC space (the CGM coordinate system: y grows upward).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    pub x: f64,
    pub y: f64,
}

/// A VDC extent: the first and second corners of a rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Extent {
    pub p1: Point,
    pub p2: Point,
}

/// An abstraction-space colour as decoded from the stream: a direct RGB
/// colour (possibly quantised from a wider component precision), or an
/// indexed colour that the drawing model cannot resolve without a colour
/// table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Ink {
    Rgb { color: Color, lossy: bool },
    Indexed(i64),
}

impl Ink {
    pub(crate) const fn black() -> Self {
        Ink::Rgb {
            color: Color::new(0, 0, 0),
            lossy: false,
        }
    }
}

/// How a line/edge width value is interpreted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SizeMode {
    Absolute,
    Scaled,
    Fractional,
    Millimetres,
}

impl SizeMode {
    fn from_value(value: i64) -> Option<Self> {
        match value {
            0 => Some(SizeMode::Absolute),
            1 => Some(SizeMode::Scaled),
            2 => Some(SizeMode::Fractional),
            3 => Some(SizeMode::Millimetres),
            _ => None,
        }
    }
}

/// A width value together with the specification mode in force when it was
/// set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SizeValue {
    pub value: f64,
    pub mode: SizeMode,
}

/// The graphics state snapshot attached to a primitive.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Style {
    pub line_colour: Ink,
    pub line_width: SizeValue,
    pub line_type: i64,
    pub fill_colour: Ink,
    pub interior_style: i64,
    pub edge_colour: Ink,
    pub edge_width: SizeValue,
    pub edge_visible: bool,
    pub edge_type: i64,
    pub text_colour: Ink,
    pub character_height: Option<f64>,
    /// The character base vector (the x-direction of the text baseline).
    pub base_vector: (f64, f64),
    pub text_h_align: i64,
    pub text_v_align: i64,
    pub text_cont_h: f64,
    pub text_cont_v: f64,
    pub text_path: i64,
    pub font_index: i64,
    pub marker_colour: Ink,
    pub marker_type: i64,
    pub marker_size: SizeValue,
    pub hatch_index: i64,
    pub pattern_index: i64,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            line_colour: Ink::black(),
            line_width: SizeValue {
                value: 1.0,
                mode: SizeMode::Scaled,
            },
            line_type: 1,
            fill_colour: Ink::black(),
            interior_style: 0,
            edge_colour: Ink::black(),
            edge_width: SizeValue {
                value: 1.0,
                mode: SizeMode::Scaled,
            },
            edge_visible: false,
            edge_type: 1,
            text_colour: Ink::black(),
            character_height: None,
            base_vector: (1.0, 0.0),
            text_h_align: 0,
            text_v_align: 0,
            text_cont_h: 0.0,
            text_cont_v: 0.0,
            text_path: 0,
            font_index: 1,
            marker_colour: Ink::black(),
            marker_type: 1,
            marker_size: SizeValue {
                value: 1.0,
                mode: SizeMode::Scaled,
            },
            hatch_index: 1,
            pattern_index: 1,
        }
    }
}

/// How a closed arc closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseType {
    Pie,
    Chord,
}

impl CloseType {
    fn from_value(value: i64) -> Option<Self> {
        match value {
            0 => Some(CloseType::Pie),
            1 => Some(CloseType::Chord),
            _ => None,
        }
    }
}

/// One polygon of a `POLYGON SET`: its vertices plus the edge-out flag of
/// every vertex (the edge from that vertex to the next, or to the first
/// vertex for the closing entry).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PolySetPolygon {
    pub points: Vec<Point>,
    pub edge_visible: Vec<bool>,
}

/// One decodable primitive or display-list operation, still in VDC space.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RawOp {
    ClipRect {
        p1: Point,
        p2: Point,
    },
    ClipReset,
    StatePush,
    StatePop,
    Polyline {
        points: Vec<Point>,
        style: Style,
    },
    DisjointPolyline {
        points: Vec<Point>,
        style: Style,
    },
    Polygon {
        points: Vec<Point>,
        style: Style,
    },
    PolygonSet {
        polygons: Vec<PolySetPolygon>,
        style: Style,
    },
    Rect {
        p1: Point,
        p2: Point,
        style: Style,
    },
    Circle {
        centre: Point,
        radius: f64,
        style: Style,
    },
    Ellipse {
        centre: Point,
        p1: Point,
        p2: Point,
        style: Style,
    },
    CircularArc3 {
        start: Point,
        mid: Point,
        end: Point,
        close: Option<CloseType>,
        style: Style,
    },
    CircularArcCentre {
        centre: Point,
        start_vec: (f64, f64),
        end_vec: (f64, f64),
        radius: f64,
        close: Option<CloseType>,
        style: Style,
    },
    EllipticalArc {
        centre: Point,
        p1: Point,
        p2: Point,
        start_vec: (f64, f64),
        end_vec: (f64, f64),
        close: Option<CloseType>,
        style: Style,
    },
    Text {
        position: Point,
        content: String,
        face: Option<String>,
        style: Style,
    },
    PolyMarker {
        points: Vec<Point>,
        style: Style,
    },
    CellArray {
        p: Point,
        q: Point,
        r: Point,
        nx: usize,
        ny: usize,
        cells: Vec<Ink>,
    },
}

/// A decoded PATTERN TABLE: the pattern index's tile dimensions and cells
/// in row-major order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PatternTable {
    pub nx: usize,
    pub ny: usize,
    pub cells: Vec<Ink>,
}

#[derive(Clone, Debug, PartialEq)]
struct LineRep {
    line_type: i64,
    width: f64,
    colour: Ink,
}

#[derive(Clone, Debug, PartialEq)]
struct MarkerRep {
    marker_type: i64,
    size: f64,
    colour: Ink,
}

#[derive(Clone, Debug, PartialEq)]
struct TextRep {
    font: i64,
    expansion: f64,
    spacing: f64,
    colour: Ink,
}

#[derive(Clone, Debug, PartialEq)]
struct FillRep {
    interior_style: i64,
    colour: Ink,
    pattern: i64,
    hatch: i64,
}

#[derive(Clone, Debug, PartialEq)]
struct EdgeRep {
    edge_type: i64,
    width: f64,
    colour: Ink,
}

/// The decoded stream: the VDC extent chosen for the canvas, the raw
/// drawing operations in stream order, the pattern tables, and any losses
/// recorded while decoding.
pub(crate) struct Decoded {
    pub ops: Vec<RawOp>,
    pub extent: Extent,
    pub loss: LossReport,
    pub patterns: HashMap<i64, PatternTable>,
}

/// The ISO/IEC 8632 default maximum VDC extent, used when the stream
/// declares neither a VDC extent nor a clip rectangle.
const DEFAULT_EXTENT: Extent = Extent {
    p1: Point { x: 0.0, y: 0.0 },
    p2: Point {
        x: 32767.0,
        y: 32767.0,
    },
};

/// How reals are encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RealPrecision {
    Fixed {
        whole_bits: u8,
        fraction_bits: u8,
    },
    Floating {
        exponent_bits: u8,
        mantissa_bits: u8,
    },
}

impl Default for RealPrecision {
    fn default() -> Self {
        RealPrecision::Fixed {
            whole_bits: 16,
            fraction_bits: 16,
        }
    }
}

impl RealPrecision {
    pub(crate) fn from_parts(form: i64, first: i64, second: i64) -> Option<Self> {
        if first < 0 || second < 0 || first > 255 || second > 255 {
            return None;
        }
        match form {
            // The eikogram/eikogram-cgm-ruby gem's real-forms vocabulary: 0 fixed, 1 floating.
            0 => {
                let whole_bits = first as u8;
                let fraction_bits = second as u8;
                let total = u16::from(whole_bits) + u16::from(fraction_bits);
                ((total == 32 || total == 64)
                    && whole_bits.is_multiple_of(8)
                    && fraction_bits.is_multiple_of(8))
                .then_some(RealPrecision::Fixed {
                    whole_bits,
                    fraction_bits,
                })
            }
            1 => {
                let exponent_bits = first as u8;
                let mantissa_bits = second as u8;
                let total = 1 + u16::from(exponent_bits) + u16::from(mantissa_bits);
                ((total == 32 || total == 64) && (1..64).contains(&exponent_bits)).then_some(
                    RealPrecision::Floating {
                        exponent_bits,
                        mantissa_bits,
                    },
                )
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VdcType {
    Integer,
    Real,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColourSelectionMode {
    Indexed,
    Direct,
}

#[derive(Clone, Debug)]
struct DecodeState {
    integer_bits: u8,
    index_bits: u8,
    colour_bits: u8,
    colour_index_bits: u8,
    vdc_integer_bits: u8,
    real: RealPrecision,
    vdc_real: RealPrecision,
    vdc_type: VdcType,
    colour_selection_mode: ColourSelectionMode,
    line_width_spec_mode: SizeMode,
    marker_size_spec_mode: SizeMode,
    edge_width_spec_mode: SizeMode,
    style: Style,
    font_list: Vec<String>,
    style_stack: Vec<Style>,
    line_reps: HashMap<i64, LineRep>,
    marker_reps: HashMap<i64, MarkerRep>,
    text_reps: HashMap<i64, TextRep>,
    fill_reps: HashMap<i64, FillRep>,
    edge_reps: HashMap<i64, EdgeRep>,
    line_bundle_index: i64,
    marker_bundle_index: i64,
    text_bundle_index: i64,
    fill_bundle_index: i64,
    edge_bundle_index: i64,
}

impl Default for DecodeState {
    fn default() -> Self {
        DecodeState {
            integer_bits: 16,
            index_bits: 16,
            colour_bits: 8,
            colour_index_bits: 8,
            vdc_integer_bits: 16,
            real: RealPrecision::default(),
            vdc_real: RealPrecision::default(),
            vdc_type: VdcType::Integer,
            colour_selection_mode: ColourSelectionMode::Indexed,
            line_width_spec_mode: SizeMode::Scaled,
            marker_size_spec_mode: SizeMode::Scaled,
            edge_width_spec_mode: SizeMode::Scaled,
            style: Style::default(),
            font_list: Vec::new(),
            style_stack: Vec::new(),
            line_reps: HashMap::new(),
            marker_reps: HashMap::new(),
            text_reps: HashMap::new(),
            fill_reps: HashMap::new(),
            edge_reps: HashMap::new(),
            line_bundle_index: 1,
            marker_bundle_index: 1,
            text_bundle_index: 1,
            fill_bundle_index: 1,
            edge_bundle_index: 1,
        }
    }
}

impl DecodeState {
    /// The picture descriptor and control widths return to their defaults at
    /// every `BEGIN PICTURE`; the metafile descriptor widths (integer,
    /// real, index, colour, name precision) deliberately do not.
    fn reset_picture(&mut self) {
        self.vdc_integer_bits = 16;
        self.vdc_real = RealPrecision::default();
        self.colour_selection_mode = ColourSelectionMode::Indexed;
        self.line_width_spec_mode = SizeMode::Scaled;
        self.marker_size_spec_mode = SizeMode::Scaled;
        self.edge_width_spec_mode = SizeMode::Scaled;
        self.style = Style::default();
        self.style_stack.clear();
    }

    fn apply_line_bundle(&mut self) {
        if let Some(rep) = self.line_reps.get(&self.line_bundle_index).cloned() {
            self.style.line_type = rep.line_type;
            self.style.line_width = SizeValue {
                value: rep.width,
                mode: SizeMode::Scaled,
            };
            self.style.line_colour = rep.colour;
        }
    }

    fn apply_marker_bundle(&mut self) {
        if let Some(rep) = self.marker_reps.get(&self.marker_bundle_index).cloned() {
            self.style.marker_type = rep.marker_type;
            self.style.marker_size = SizeValue {
                value: rep.size,
                mode: SizeMode::Scaled,
            };
            self.style.marker_colour = rep.colour;
        }
    }

    fn apply_text_bundle(&mut self) {
        if let Some(rep) = self.text_reps.get(&self.text_bundle_index).cloned() {
            self.style.font_index = rep.font;
            self.style.text_cont_h = rep.spacing;
            self.style.text_cont_v = rep.expansion;
            self.style.text_colour = rep.colour;
        }
    }

    fn apply_fill_bundle(&mut self) {
        if let Some(rep) = self.fill_reps.get(&self.fill_bundle_index).cloned() {
            self.style.interior_style = rep.interior_style;
            self.style.fill_colour = rep.colour;
            self.style.pattern_index = rep.pattern;
            self.style.hatch_index = rep.hatch;
        }
    }

    fn apply_edge_bundle(&mut self) {
        if let Some(rep) = self.edge_reps.get(&self.edge_bundle_index).cloned() {
            self.style.edge_type = rep.edge_type;
            self.style.edge_width = SizeValue {
                value: rep.width,
                mode: SizeMode::Scaled,
            };
            self.style.edge_colour = rep.colour;
        }
    }

    fn current_face(&self) -> Option<String> {
        let index = self.style.font_index;
        if index < 1 {
            return None;
        }
        self.font_list
            .get((index - 1) as usize)
            .filter(|name| !name.is_empty())
            .cloned()
    }
}

/// A byte cursor over one parameter list.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Cursor { data, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn rest(&self) -> &'a [u8] {
        &self.data[self.pos.min(self.data.len())..]
    }

    fn consume_rest(&mut self) {
        self.pos = self.data.len();
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        if end > self.data.len() {
            return None;
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Some(slice)
    }

    fn read_unsigned(&mut self, bits: u8) -> Option<u64> {
        if bits == 0 {
            return Some(0);
        }
        if bits > 64 || !bits.is_multiple_of(8) {
            return None;
        }
        let width = usize::from(bits / 8);
        let bytes = self.take(width)?;
        let mut value = 0u64;
        for &byte in bytes {
            value = (value << 8) | u64::from(byte);
        }
        Some(value)
    }

    fn read_signed(&mut self, bits: u8) -> Option<i64> {
        if bits == 0 {
            return Some(0);
        }
        if bits > 64 || !bits.is_multiple_of(8) {
            return None;
        }
        let width = usize::from(bits / 8);
        let bytes = self.take(width)?;
        let mut raw = 0u64;
        for &byte in bytes {
            raw = (raw << 8) | u64::from(byte);
        }
        if bits == 64 {
            return Some(raw as i64);
        }
        let sign_bit = 1u64 << (bits - 1);
        if raw & sign_bit != 0 {
            let mask = (1u64 << bits) - 1;
            Some((raw | !mask) as i64)
        } else {
            Some(raw as i64)
        }
    }

    fn read_real(&mut self, precision: RealPrecision) -> Option<f64> {
        match precision {
            RealPrecision::Fixed {
                whole_bits,
                fraction_bits,
            } => {
                let whole = self.read_signed(whole_bits)?;
                let fraction = self.read_unsigned(fraction_bits)?;
                let denom = 2f64.powi(i32::from(fraction_bits));
                Some(whole as f64 + fraction as f64 / denom)
            }
            RealPrecision::Floating {
                exponent_bits,
                mantissa_bits,
            } => {
                let total = 1u16 + u16::from(exponent_bits) + u16::from(mantissa_bits);
                if total > 64 || !total.is_multiple_of(8) || exponent_bits == 0 {
                    return None;
                }
                let raw = self.read_unsigned(total as u8)?;
                let sign = (raw >> (total - 1)) & 1;
                let exponent_mask = (1u64 << exponent_bits) - 1;
                let exponent = (raw >> mantissa_bits) & exponent_mask;
                let fraction_mask = if mantissa_bits == 0 {
                    0
                } else {
                    (1u64 << mantissa_bits) - 1
                };
                let fraction = raw & fraction_mask;
                if exponent == exponent_mask {
                    return None;
                }
                if exponent == 0 {
                    return Some(0.0);
                }
                let bias = (1i64 << (exponent_bits - 1)) - 1;
                let mantissa = 1.0 + fraction as f64 / 2f64.powi(i32::from(mantissa_bits));
                let exponent_value = exponent as i64 - bias;
                let magnitude = if exponent_value > 1024 {
                    f64::INFINITY
                } else if exponent_value < -1074 {
                    0.0
                } else {
                    mantissa * 2f64.powi(exponent_value as i32)
                };
                Some(if sign == 1 { -magnitude } else { magnitude })
            }
        }
    }

    fn read_string(&mut self) -> Option<Vec<u8>> {
        let length = self.read_unsigned(8)? as usize;
        if length < 255 {
            return self.take(length).map(ToOwned::to_owned);
        }
        let mut out = Vec::new();
        loop {
            let word = self.read_unsigned(16)? as u16;
            let piece = usize::from(word & 0x7FFF);
            out.extend_from_slice(self.take(piece)?);
            if word & 0x8000 == 0 {
                break;
            }
        }
        Some(out)
    }

    fn read_vdc(&mut self, state: &DecodeState) -> Option<f64> {
        match state.vdc_type {
            VdcType::Integer => self.read_signed(state.vdc_integer_bits).map(|v| v as f64),
            VdcType::Real => self.read_real(state.vdc_real),
        }
    }

    fn read_point(&mut self, state: &DecodeState) -> Option<Point> {
        let x = self.read_vdc(state)?;
        let y = self.read_vdc(state)?;
        Some(Point { x, y })
    }

    fn read_extent(&mut self, state: &DecodeState) -> Option<Extent> {
        let p1 = self.read_point(state)?;
        let p2 = self.read_point(state)?;
        Some(Extent { p1, p2 })
    }

    fn read_ink(&mut self, state: &DecodeState) -> Option<Ink> {
        match state.colour_selection_mode {
            ColourSelectionMode::Direct => {
                let bits = state.colour_bits;
                let mut components = [0u8; 3];
                let mut lossy = false;
                for component in &mut components {
                    let value = self.read_unsigned(bits)?;
                    let (byte, quantised) = scale_component(value, bits);
                    *component = byte;
                    lossy |= quantised;
                }
                Some(Ink::Rgb {
                    color: Color::new(components[0], components[1], components[2]),
                    lossy,
                })
            }
            ColourSelectionMode::Indexed => {
                let index = self.read_unsigned(state.colour_index_bits)? as i64;
                Some(Ink::Indexed(index))
            }
        }
    }
}

fn scale_component(value: u64, bits: u8) -> (u8, bool) {
    if bits == 8 {
        return (value as u8, false);
    }
    let max = (1u64 << bits) - 1;
    let scaled = value.saturating_mul(255);
    let rounded = (scaled + max / 2) / max;
    (rounded.min(255) as u8, !scaled.is_multiple_of(max))
}

fn precision_bits(value: i64) -> Option<u8> {
    match value {
        8 | 16 | 24 | 32 => Some(value as u8),
        _ => None,
    }
}

fn decode_size(cursor: &mut Cursor, state: &DecodeState, mode: SizeMode) -> Option<SizeValue> {
    let value = match mode {
        SizeMode::Absolute => cursor.read_vdc(state)?,
        _ => cursor.read_real(state.real)?,
    };
    Some(SizeValue { value, mode })
}

/// The cell precision of a CELL ARRAY or PATTERN TABLE's cells.
fn cell_spec(state: &DecodeState, local: i64) -> Option<(bool, u8)> {
    match state.colour_selection_mode {
        ColourSelectionMode::Indexed => {
            let bits = if local == 0 {
                state.colour_index_bits
            } else if (1..=64).contains(&local) {
                local as u8
            } else {
                return None;
            };
            Some((false, bits))
        }
        ColourSelectionMode::Direct => {
            let bits = if local == 0 {
                state.colour_bits
            } else if (1..=255).contains(&local) {
                let value = local as u8;
                let value = if value >= 3 && value.is_multiple_of(3) {
                    value / 3
                } else {
                    value
                };
                if value > 32 {
                    return None;
                }
                value
            } else {
                return None;
            };
            Some((true, bits))
        }
    }
}

fn decode_cells(
    data: &[u8],
    state: &DecodeState,
    local: i64,
    nx: usize,
    ny: usize,
) -> Option<Vec<Ink>> {
    if nx == 0 || ny == 0 {
        return None;
    }
    let (direct, bits) = cell_spec(state, local)?;
    let cell_bits = if direct {
        usize::from(bits) * 3
    } else {
        usize::from(bits)
    };
    if bits == 0 || cell_bits == 0 {
        return None;
    }
    let count = nx.checked_mul(ny)?;
    // Every cell needs at least its bits; guard against absurd claimed
    // dimensions before allocating.
    if count > data.len().saturating_mul(8).max(1) {
        return None;
    }
    let mut reader = BitReader::new(data);
    let mut cells = Vec::with_capacity(count);
    for _ in 0..ny {
        reader.align_16();
        for _ in 0..nx {
            if direct {
                let mut components = [0u8; 3];
                let mut lossy = false;
                for component in &mut components {
                    let value = reader.read(bits)?;
                    let (byte, quantised) = scale_component(value, bits);
                    *component = byte;
                    lossy |= quantised;
                }
                cells.push(Ink::Rgb {
                    color: Color::new(components[0], components[1], components[2]),
                    lossy,
                });
            } else {
                let value = reader.read(bits)?;
                cells.push(Ink::Indexed(value as i64));
            }
        }
    }
    Some(cells)
}

fn decode_points(cursor: &mut Cursor, state: &DecodeState) -> Option<Vec<Point>> {
    let mut points = Vec::new();
    while !cursor.is_empty() {
        points.push(cursor.read_point(state)?);
    }
    Some(points)
}

fn decode_text_value(cursor: &mut Cursor, state: &DecodeState) -> Option<(Point, bool, Vec<u8>)> {
    let position = cursor.read_point(state)?;
    let final_flag = cursor.read_signed(state.integer_bits)?;
    if final_flag != 0 && final_flag != 1 {
        return None;
    }
    let characters = cursor.read_string()?;
    Some((position, final_flag == 1, characters))
}

fn decode_polygon_set(cursor: &mut Cursor, state: &DecodeState) -> Option<Vec<PolySetPolygon>> {
    let mut polygons = Vec::new();
    let mut points = Vec::new();
    let mut flags = Vec::new();
    while !cursor.is_empty() {
        let point = cursor.read_point(state)?;
        let flag = cursor.read_signed(state.integer_bits)?;
        let (visible, close) = match flag {
            0 => (false, false),
            1 => (true, false),
            2 => (false, true),
            3 => (true, true),
            _ => return None,
        };
        points.push(point);
        flags.push(visible);
        if close {
            polygons.push(PolySetPolygon {
                points: std::mem::take(&mut points),
                edge_visible: std::mem::take(&mut flags),
            });
        }
    }
    if !points.is_empty() {
        return None;
    }
    Some(polygons)
}

struct Decoder {
    state: DecodeState,
    ops: Vec<RawOp>,
    loss: LossReport,
    vdc_extent: Option<Extent>,
    max_extent: Option<Extent>,
    clip_extent: Option<Extent>,
    patterns: HashMap<i64, PatternTable>,
}

impl Decoder {
    fn new() -> Self {
        Decoder {
            state: DecodeState::default(),
            ops: Vec::new(),
            loss: LossReport::faithful(),
            vdc_extent: None,
            max_extent: None,
            clip_extent: None,
            patterns: HashMap::new(),
        }
    }

    fn decode_error(&mut self, class: u8, id: u8, detail: &str) {
        let name = name_for(class, id)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("CLASS {class} ELEMENT {id}"));
        self.loss.push("cgm-decode", format!("{name} ({detail})"));
    }

    fn unsupported(&mut self, class: u8, id: u8) {
        let name = name_for(class, id)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("CLASS {class} ELEMENT {id}"));
        self.loss.push(
            "cgm-unsupported-element",
            format!("{name} cannot be carried by the drawing model"),
        );
    }

    fn run(&mut self, class: u8, id: u8, params: &[u8]) {
        if spec_for(class, id).is_none() {
            self.loss.push(
                "cgm-unknown-element",
                format!("unknown element class {class} identifier {id}"),
            );
            return;
        }
        let mut cursor = Cursor::new(params);
        let name = name_for(class, id).unwrap_or("element");
        let losses_before = self.loss.entries().len();
        match (class, id) {
            // Stream delimiters.
            (0, 3) => {
                // BEGIN PICTURE: its name is envelope metadata.
                if cursor.read_string().is_none() {
                    self.decode_error(class, id, "string name");
                    return;
                }
                self.state.reset_picture();
            }
            (0, 0)
            | (0, 1)
            | (0, 2)
            | (0, 4)
            | (0, 5)
            | (0, 6)
            | (0, 7)
            | (0, 8)
            | (0, 9)
            | (0, 12)
            | (0, 13)
            | (0, 14)
            | (0, 15)
            | (0, 16)
            | (0, 17) => {}

            // Metafile descriptors.
            (1, 1) | (1, 2) | (1, 8) | (1, 9) | (1, 11) | (1, 12) | (1, 15) => {}
            (1, 3) => {
                let value = cursor.read_signed(self.state.integer_bits);
                match value {
                    Some(0) => self.state.vdc_type = VdcType::Integer,
                    Some(1) => self.state.vdc_type = VdcType::Real,
                    _ => self.decode_error(class, id, "VDC TYPE vocabulary"),
                }
            }
            (1, 4) | (1, 6) | (1, 7) | (1, 13) => {
                let bits = cursor.read_signed(self.state.integer_bits);
                match bits.and_then(precision_bits) {
                    Some(bits) => match (class, id) {
                        (1, 4) => self.state.integer_bits = bits,
                        (1, 6) => self.state.index_bits = bits,
                        (1, 7) => self.state.colour_bits = bits,
                        _ => {}
                    },
                    None => self.decode_error(class, id, "precision width"),
                }
            }
            (1, 5) | (3, 2) => {
                let form = cursor.read_signed(self.state.integer_bits);
                let first = cursor.read_signed(self.state.integer_bits);
                let second = cursor.read_signed(self.state.integer_bits);
                let precision = match (form, first, second) {
                    (Some(form), Some(first), Some(second)) => {
                        RealPrecision::from_parts(form, first, second)
                    }
                    _ => None,
                };
                match precision {
                    Some(precision) => {
                        if (class, id) == (1, 5) {
                            self.state.real = precision;
                        } else {
                            self.state.vdc_real = precision;
                        }
                    }
                    None => self.decode_error(class, id, "real precision form"),
                }
            }
            (1, 10) => {
                let mut fonts = Vec::new();
                let mut valid = true;
                while !cursor.is_empty() {
                    match cursor.read_string() {
                        Some(bytes) => match String::from_utf8(bytes) {
                            Ok(name) => fonts.push(name),
                            Err(_) => {
                                self.loss.push(
                                    "cgm-font-encoding",
                                    "FONT LIST entry is not valid UTF-8",
                                );
                                fonts.push(String::new());
                            }
                        },
                        None => {
                            valid = false;
                            break;
                        }
                    }
                }
                if valid {
                    self.state.font_list = fonts;
                } else {
                    self.decode_error(class, id, "font string list");
                }
            }
            (1, 14) => match cursor.read_extent(&self.state) {
                Some(extent) => {
                    if self.max_extent.is_none() {
                        self.max_extent = Some(extent);
                    }
                }
                None => self.decode_error(class, id, "extent"),
            },
            (1, 16) => self.unsupported(class, id),

            // Picture descriptors.
            (2, 1) => {
                let mode = cursor.read_signed(self.state.integer_bits);
                let factor = cursor.read_real(self.state.real);
                if mode.is_none() || factor.is_none() {
                    self.decode_error(class, id, "scaling mode parameters");
                }
            }
            (2, 2) => {
                let value = cursor.read_signed(self.state.integer_bits);
                match value {
                    Some(0) => self.state.colour_selection_mode = ColourSelectionMode::Indexed,
                    Some(1) => self.state.colour_selection_mode = ColourSelectionMode::Direct,
                    _ => self.decode_error(class, id, "colour selection mode vocabulary"),
                }
            }
            (2, 3) | (2, 4) | (2, 5) => {
                let value = cursor.read_signed(self.state.integer_bits);
                match value.and_then(SizeMode::from_value) {
                    Some(mode) => match (class, id) {
                        (2, 3) => self.state.line_width_spec_mode = mode,
                        (2, 4) => self.state.marker_size_spec_mode = mode,
                        (2, 5) => self.state.edge_width_spec_mode = mode,
                        _ => {}
                    },
                    None => self.decode_error(class, id, "width specification mode"),
                }
            }
            (2, 6) => match cursor.read_extent(&self.state) {
                Some(extent) => match self.vdc_extent {
                    None => self.vdc_extent = Some(extent),
                    Some(previous) if extent_differs(previous, extent) => self.loss.push(
                        "cgm-multiple-extents",
                        "a further VDC EXTENT differs from the canvas extent",
                    ),
                    Some(_) => {}
                },
                None => self.decode_error(class, id, "extent"),
            },
            (2, 7) => self.unsupported(class, id),
            (2, 11) => {
                let index = cursor.read_signed(self.state.index_bits);
                let line_type = cursor.read_signed(self.state.index_bits);
                let width = cursor.read_real(self.state.real);
                let colour = cursor.read_ink(&self.state);
                match (index, line_type, width, colour) {
                    (Some(index), Some(line_type), Some(width), Some(colour)) => {
                        self.state.line_reps.insert(
                            index,
                            LineRep {
                                line_type,
                                width,
                                colour,
                            },
                        );
                        if self.state.line_bundle_index == index {
                            self.state.apply_line_bundle();
                        }
                    }
                    _ => self.decode_error(class, id, "line representation parameters"),
                }
            }
            (2, 12) => {
                let index = cursor.read_signed(self.state.index_bits);
                let marker_type = cursor.read_signed(self.state.index_bits);
                let size = cursor.read_real(self.state.real);
                let colour = cursor.read_ink(&self.state);
                match (index, marker_type, size, colour) {
                    (Some(index), Some(marker_type), Some(size), Some(colour)) => {
                        self.state.marker_reps.insert(
                            index,
                            MarkerRep {
                                marker_type,
                                size,
                                colour,
                            },
                        );
                        if self.state.marker_bundle_index == index {
                            self.state.apply_marker_bundle();
                        }
                    }
                    _ => self.decode_error(class, id, "marker representation parameters"),
                }
            }
            (2, 13) => {
                let index = cursor.read_signed(self.state.index_bits);
                let font = cursor.read_signed(self.state.index_bits);
                let _precision = cursor.read_signed(self.state.index_bits);
                let spacing = cursor.read_real(self.state.real);
                let expansion = cursor.read_real(self.state.real);
                let colour = cursor.read_ink(&self.state);
                match (index, font, spacing, expansion, colour) {
                    (Some(index), Some(font), Some(spacing), Some(expansion), Some(colour)) => {
                        self.state.text_reps.insert(
                            index,
                            TextRep {
                                font,
                                expansion,
                                spacing,
                                colour,
                            },
                        );
                        if self.state.text_bundle_index == index {
                            self.state.apply_text_bundle();
                        }
                    }
                    _ => self.decode_error(class, id, "text representation parameters"),
                }
            }
            (2, 14) => {
                let index = cursor.read_signed(self.state.index_bits);
                let interior_style = cursor.read_signed(self.state.index_bits);
                let colour = cursor.read_ink(&self.state);
                let pattern = cursor.read_signed(self.state.index_bits);
                let hatch = cursor.read_signed(self.state.index_bits);
                match (index, interior_style, colour, pattern, hatch) {
                    (
                        Some(index),
                        Some(interior_style),
                        Some(colour),
                        Some(pattern),
                        Some(hatch),
                    ) => {
                        self.state.fill_reps.insert(
                            index,
                            FillRep {
                                interior_style,
                                colour,
                                pattern,
                                hatch,
                            },
                        );
                        if self.state.fill_bundle_index == index {
                            self.state.apply_fill_bundle();
                        }
                    }
                    _ => self.decode_error(class, id, "fill representation parameters"),
                }
            }
            (2, 15) => {
                let index = cursor.read_signed(self.state.index_bits);
                let edge_type = cursor.read_signed(self.state.index_bits);
                let width = cursor.read_real(self.state.real);
                let colour = cursor.read_ink(&self.state);
                match (index, edge_type, width, colour) {
                    (Some(index), Some(edge_type), Some(width), Some(colour)) => {
                        self.state.edge_reps.insert(
                            index,
                            EdgeRep {
                                edge_type,
                                width,
                                colour,
                            },
                        );
                        if self.state.edge_bundle_index == index {
                            self.state.apply_edge_bundle();
                        }
                    }
                    _ => self.decode_error(class, id, "edge representation parameters"),
                }
            }
            (2, 16) | (2, 17) => self.unsupported(class, id),
            (2, 18) => {
                let index = cursor.read_signed(self.state.index_bits);
                let nx = cursor.read_signed(self.state.integer_bits);
                let ny = cursor.read_signed(self.state.integer_bits);
                let local = cursor.read_signed(self.state.integer_bits);
                match (index, nx, ny, local) {
                    (Some(index), Some(nx), Some(ny), Some(local)) if nx > 0 && ny > 0 => {
                        match decode_cells(
                            cursor.rest(),
                            &self.state,
                            local,
                            nx as usize,
                            ny as usize,
                        ) {
                            Some(cells) => {
                                cursor.consume_rest();
                                self.patterns.insert(
                                    index,
                                    PatternTable {
                                        nx: nx as usize,
                                        ny: ny as usize,
                                        cells,
                                    },
                                );
                            }
                            None => self.decode_error(class, id, "pattern table cells"),
                        }
                    }
                    _ => self.decode_error(class, id, "pattern table parameters"),
                }
            }
            (2, 8) | (2, 9) | (2, 10) | (2, 19) | (2, 20) => {}

            // Control elements.
            (3, 1) => {
                let bits = cursor.read_signed(self.state.integer_bits);
                match bits.and_then(precision_bits) {
                    Some(bits) => self.state.vdc_integer_bits = bits,
                    None => self.decode_error(class, id, "precision width"),
                }
            }
            (3, 3) => {
                if cursor.read_ink(&self.state).is_none() {
                    self.decode_error(class, id, "colour");
                }
            }
            (3, 4) => {
                let value = cursor.read_signed(self.state.integer_bits);
                if !matches!(value, Some(0) | Some(1)) {
                    self.decode_error(class, id, "transparency vocabulary");
                }
            }
            (3, 5) => match cursor.read_extent(&self.state) {
                Some(extent) => {
                    if self.clip_extent.is_none() {
                        self.clip_extent = Some(extent);
                    }
                    self.ops.push(RawOp::ClipRect {
                        p1: extent.p1,
                        p2: extent.p2,
                    });
                }
                None => self.decode_error(class, id, "clip rectangle extent"),
            },
            (3, 6) => {
                let value = cursor.read_signed(self.state.integer_bits);
                match value {
                    Some(0) => self.ops.push(RawOp::ClipReset),
                    Some(1) => {}
                    _ => self.decode_error(class, id, "clip indicator vocabulary"),
                }
            }
            (3, 7) | (3, 8) | (3, 9) => {}
            (3, 10) => self.unsupported(class, id),
            (3, 11) => {
                let style = self.state.style.clone();
                self.state.style_stack.push(style);
                self.ops.push(RawOp::StatePush);
            }
            (3, 12) => {
                self.ops.push(RawOp::StatePop);
                if let Some(style) = self.state.style_stack.pop() {
                    self.state.style = style;
                }
            }

            // Graphical primitives.
            (4, 1) => match decode_points(&mut cursor, &self.state) {
                Some(points) => self.ops.push(RawOp::Polyline {
                    points,
                    style: self.state.style.clone(),
                }),
                None => self.decode_error(class, id, "point list"),
            },
            (4, 2) => match decode_points(&mut cursor, &self.state) {
                Some(points) => self.ops.push(RawOp::DisjointPolyline {
                    points,
                    style: self.state.style.clone(),
                }),
                None => self.decode_error(class, id, "point list"),
            },
            (4, 3) => match decode_points(&mut cursor, &self.state) {
                Some(points) => self.ops.push(RawOp::PolyMarker {
                    points,
                    style: self.state.style.clone(),
                }),
                None => self.decode_error(class, id, "point list"),
            },
            (4, 10) => self.unsupported(class, id),
            (4, 4) | (4, 6) => match decode_text_value(&mut cursor, &self.state) {
                Some((position, _final_flag, characters)) => match String::from_utf8(characters) {
                    Ok(content) => self.ops.push(RawOp::Text {
                        position,
                        content,
                        face: self.state.current_face(),
                        style: self.state.style.clone(),
                    }),
                    Err(_) => {
                        self.loss.push(
                            "cgm-text-encoding",
                            format!("{name} string is not valid UTF-8"),
                        );
                    }
                },
                None => self.decode_error(class, id, "text parameters"),
            },
            (4, 5) => {
                let delta_width = cursor.read_vdc(&self.state);
                let delta_height = cursor.read_vdc(&self.state);
                let text = decode_text_value(&mut cursor, &self.state);
                match (delta_width, delta_height, text) {
                    (Some(_), Some(_), Some((position, _final, characters))) => {
                        self.loss.push(
                            "cgm-restricted-text",
                            "RESTRICTED TEXT box dimensions are not carried; the text run is placed at its position",
                        );
                        if let Ok(content) = String::from_utf8(characters) {
                            self.ops.push(RawOp::Text {
                                position,
                                content,
                                face: self.state.current_face(),
                                style: self.state.style.clone(),
                            });
                        } else {
                            self.loss.push(
                                "cgm-text-encoding",
                                format!("{name} string is not valid UTF-8"),
                            );
                        }
                    }
                    _ => self.decode_error(class, id, "restricted text parameters"),
                }
            }
            (4, 7) => match decode_points(&mut cursor, &self.state) {
                Some(points) => self.ops.push(RawOp::Polygon {
                    points,
                    style: self.state.style.clone(),
                }),
                None => self.decode_error(class, id, "point list"),
            },
            (4, 8) => match decode_polygon_set(&mut cursor, &self.state) {
                Some(polygons) => self.ops.push(RawOp::PolygonSet {
                    polygons,
                    style: self.state.style.clone(),
                }),
                None => self.decode_error(class, id, "polygon set parameters"),
            },
            (4, 9) => {
                let p = cursor.read_point(&self.state);
                let q = cursor.read_point(&self.state);
                let r = cursor.read_point(&self.state);
                let nx = cursor.read_signed(self.state.integer_bits);
                let ny = cursor.read_signed(self.state.integer_bits);
                let local = cursor.read_signed(self.state.integer_bits);
                let mode = cursor.read_signed(self.state.integer_bits);
                match (p, q, r, nx, ny, local, mode) {
                    (Some(p), Some(q), Some(r), Some(nx), Some(ny), Some(local), Some(mode))
                        if nx > 0 && ny > 0 =>
                    {
                        if mode != 1 {
                            self.loss.push(
                                "cgm-cell-array",
                                format!(
                                    "CELL ARRAY cell representation mode {mode} cannot be carried; the raster is dropped"
                                ),
                            );
                        } else {
                            match decode_cells(
                                cursor.rest(),
                                &self.state,
                                local,
                                nx as usize,
                                ny as usize,
                            ) {
                                Some(cells) => {
                                    cursor.consume_rest();
                                    self.ops.push(RawOp::CellArray {
                                        p,
                                        q,
                                        r,
                                        nx: nx as usize,
                                        ny: ny as usize,
                                        cells,
                                    });
                                }
                                None => self.decode_error(class, id, "cell array cells"),
                            }
                        }
                    }
                    _ => self.decode_error(class, id, "cell array parameters"),
                }
            }
            (4, 11) => match cursor.read_extent(&self.state) {
                Some(extent) => self.ops.push(RawOp::Rect {
                    p1: extent.p1,
                    p2: extent.p2,
                    style: self.state.style.clone(),
                }),
                None => self.decode_error(class, id, "rectangle extent"),
            },
            (4, 12) => {
                let centre = cursor.read_point(&self.state);
                let radius = cursor.read_vdc(&self.state);
                match (centre, radius) {
                    (Some(centre), Some(radius)) => self.ops.push(RawOp::Circle {
                        centre,
                        radius,
                        style: self.state.style.clone(),
                    }),
                    _ => self.decode_error(class, id, "circle parameters"),
                }
            }
            (4, 13) | (4, 14) => {
                let start = cursor.read_point(&self.state);
                let mid = cursor.read_point(&self.state);
                let end = cursor.read_point(&self.state);
                let closed = (class, id) == (4, 14);
                let close = if closed {
                    cursor
                        .read_signed(self.state.integer_bits)
                        .and_then(CloseType::from_value)
                } else {
                    None
                };
                let close_valid = !closed || close.is_some();
                match (start, mid, end) {
                    (Some(start), Some(mid), Some(end)) if close_valid => {
                        self.ops.push(RawOp::CircularArc3 {
                            start,
                            mid,
                            end,
                            close,
                            style: self.state.style.clone(),
                        });
                    }
                    _ => self.decode_error(class, id, "circular arc parameters"),
                }
            }
            (4, 15) | (4, 16) => {
                let centre = cursor.read_point(&self.state);
                let sx = cursor.read_vdc(&self.state);
                let sy = cursor.read_vdc(&self.state);
                let ex = cursor.read_vdc(&self.state);
                let ey = cursor.read_vdc(&self.state);
                let radius = cursor.read_vdc(&self.state);
                let closed = (class, id) == (4, 16);
                let close = if closed {
                    cursor
                        .read_signed(self.state.integer_bits)
                        .and_then(CloseType::from_value)
                } else {
                    None
                };
                let close_valid = !closed || close.is_some();
                match (centre, sx, sy, ex, ey, radius) {
                    (Some(centre), Some(sx), Some(sy), Some(ex), Some(ey), Some(radius))
                        if close_valid =>
                    {
                        self.ops.push(RawOp::CircularArcCentre {
                            centre,
                            start_vec: (sx, sy),
                            end_vec: (ex, ey),
                            radius,
                            close,
                            style: self.state.style.clone(),
                        });
                    }
                    _ => self.decode_error(class, id, "circular arc centre parameters"),
                }
            }
            (4, 17) => {
                let centre = cursor.read_point(&self.state);
                let p1 = cursor.read_point(&self.state);
                let p2 = cursor.read_point(&self.state);
                match (centre, p1, p2) {
                    (Some(centre), Some(p1), Some(p2)) => self.ops.push(RawOp::Ellipse {
                        centre,
                        p1,
                        p2,
                        style: self.state.style.clone(),
                    }),
                    _ => self.decode_error(class, id, "ellipse parameters"),
                }
            }
            (4, 18) | (4, 19) => {
                let centre = cursor.read_point(&self.state);
                let p1 = cursor.read_point(&self.state);
                let p2 = cursor.read_point(&self.state);
                let sx = cursor.read_vdc(&self.state);
                let sy = cursor.read_vdc(&self.state);
                let ex = cursor.read_vdc(&self.state);
                let ey = cursor.read_vdc(&self.state);
                let close = if (class, id) == (4, 19) {
                    cursor
                        .read_signed(self.state.integer_bits)
                        .and_then(CloseType::from_value)
                } else {
                    None
                };
                let close_valid = (class, id) != (4, 19) || close.is_some();
                match (centre, p1, p2, sx, sy, ex, ey) {
                    (Some(centre), Some(p1), Some(p2), Some(sx), Some(sy), Some(ex), Some(ey))
                        if close_valid =>
                    {
                        let close = if (class, id) == (4, 19) { close } else { None };
                        self.ops.push(RawOp::EllipticalArc {
                            centre,
                            p1,
                            p2,
                            start_vec: (sx, sy),
                            end_vec: (ex, ey),
                            close,
                            style: self.state.style.clone(),
                        });
                    }
                    _ => self.decode_error(class, id, "elliptical arc parameters"),
                }
            }

            // Attributes.
            (5, 2) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.style.line_type = value;
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 3) => {
                let mode = self.state.line_width_spec_mode;
                match decode_size(&mut cursor, &self.state, mode) {
                    Some(size) => self.state.style.line_width = size,
                    None => self.decode_error(class, id, "line width"),
                }
            }
            (5, 4) => match cursor.read_ink(&self.state) {
                Some(ink) => self.state.style.line_colour = ink,
                None => self.decode_error(class, id, "line colour"),
            },
            (5, 1) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.line_bundle_index = value;
                    self.state.apply_line_bundle();
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 5) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.marker_bundle_index = value;
                    self.state.apply_marker_bundle();
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 6) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.style.marker_type = value;
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 7) => {
                let mode = self.state.marker_size_spec_mode;
                match decode_size(&mut cursor, &self.state, mode) {
                    Some(size) => self.state.style.marker_size = size,
                    None => self.decode_error(class, id, "marker size"),
                }
            }
            (5, 8) => match cursor.read_ink(&self.state) {
                Some(ink) => self.state.style.marker_colour = ink,
                None => self.decode_error(class, id, "marker colour"),
            },
            (5, 9) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.text_bundle_index = value;
                    self.state.apply_text_bundle();
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 21) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.fill_bundle_index = value;
                    self.state.apply_fill_bundle();
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 24) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.style.hatch_index = value;
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 25) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.style.pattern_index = value;
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 26) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.edge_bundle_index = value;
                    self.state.apply_edge_bundle();
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 10) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.style.font_index = value;
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 14) => match cursor.read_ink(&self.state) {
                Some(ink) => self.state.style.text_colour = ink,
                None => self.decode_error(class, id, "text colour"),
            },
            (5, 15) => {
                if let Some(value) = cursor.read_vdc(&self.state) {
                    self.state.style.character_height = Some(value);
                } else {
                    self.decode_error(class, id, "character height");
                }
            }
            (5, 16) => {
                let ux = cursor.read_vdc(&self.state);
                let uy = cursor.read_vdc(&self.state);
                let bx = cursor.read_vdc(&self.state);
                let by = cursor.read_vdc(&self.state);
                match (ux, uy, bx, by) {
                    (Some(_), Some(_), Some(bx), Some(by)) => {
                        self.state.style.base_vector = (bx, by);
                    }
                    _ => self.decode_error(class, id, "character orientation"),
                }
            }
            (5, 17) => {
                if let Some(value) = cursor.read_signed(self.state.integer_bits) {
                    self.state.style.text_path = value;
                } else {
                    self.decode_error(class, id, "text path");
                }
            }
            (5, 18) => {
                let h = cursor.read_signed(self.state.integer_bits);
                let v = cursor.read_signed(self.state.integer_bits);
                let ch = cursor.read_real(self.state.real);
                let cv = cursor.read_real(self.state.real);
                match (h, v, ch, cv) {
                    (Some(h), Some(v), Some(ch), Some(cv)) => {
                        self.state.style.text_h_align = h;
                        self.state.style.text_v_align = v;
                        self.state.style.text_cont_h = ch;
                        self.state.style.text_cont_v = cv;
                    }
                    _ => self.decode_error(class, id, "text alignment"),
                }
            }
            (5, 22) => {
                if let Some(value) = cursor.read_signed(self.state.integer_bits) {
                    self.state.style.interior_style = value;
                } else {
                    self.decode_error(class, id, "interior style");
                }
            }
            (5, 23) => match cursor.read_ink(&self.state) {
                Some(ink) => self.state.style.fill_colour = ink,
                None => self.decode_error(class, id, "fill colour"),
            },
            (5, 27) => {
                if let Some(value) = cursor.read_signed(self.state.index_bits) {
                    self.state.style.edge_type = value;
                } else {
                    self.decode_error(class, id, "index");
                }
            }
            (5, 28) => {
                let mode = self.state.edge_width_spec_mode;
                match decode_size(&mut cursor, &self.state, mode) {
                    Some(size) => self.state.style.edge_width = size,
                    None => self.decode_error(class, id, "edge width"),
                }
            }
            (5, 29) => match cursor.read_ink(&self.state) {
                Some(ink) => self.state.style.edge_colour = ink,
                None => self.decode_error(class, id, "edge colour"),
            },
            (5, 30) => {
                let value = cursor.read_signed(self.state.integer_bits);
                match value {
                    Some(0) => self.state.style.edge_visible = false,
                    Some(1) => self.state.style.edge_visible = true,
                    _ => self.decode_error(class, id, "edge visibility vocabulary"),
                }
            }
            (5, 11) | (5, 12) | (5, 13) | (5, 19) | (5, 20) => {}

            // External elements.
            (6, 1) => self.unsupported(class, id),
            (7, 1) | (7, 2) => {}

            _ => {
                if spec_for(class, id).is_some() {
                    self.unsupported(class, id);
                }
            }
        }
        // A decode helper consumed fewer bytes than the element carries:
        // the layout assumption did not match the stream. Untouched cursors
        // belong to metadata/unsupported elements that were not decoded.
        if cursor.pos > 0 && !cursor.is_empty() && self.loss.entries().len() == losses_before {
            self.decode_error(class, id, "trailing parameter octets");
        }
    }
}

fn extent_differs(a: Extent, b: Extent) -> bool {
    (a.p1.x - b.p1.x).abs() > 1e-9
        || (a.p1.y - b.p1.y).abs() > 1e-9
        || (a.p2.x - b.p2.x).abs() > 1e-9
        || (a.p2.y - b.p2.y).abs() > 1e-9
}

/// Decode every element of the document into the projection's raw
/// operations, retaining the extent chosen for the canvas.
pub(crate) fn decode(document: &Document) -> Decoded {
    let mut decoder = Decoder::new();
    let input = document.to_bytes();
    for element in document.elements() {
        let params = element.params(input);
        decoder.run(element.class, element.id, &params);
    }
    let extent = decoder
        .vdc_extent
        .or(decoder.max_extent)
        .or(decoder.clip_extent)
        .unwrap_or(DEFAULT_EXTENT);
    Decoded {
        ops: decoder.ops,
        extent,
        loss: decoder.loss,
        patterns: decoder.patterns,
    }
}

//! Lowering an [`eikogram::Drawing`] onto the CGM binary encoding.
//!
//! The lowering emits a canonical single-picture CGM stream: a metafile
//! envelope, a real-VDC picture whose extent is the drawing canvas
//! (`VDC EXTENT`), direct sRGB colours, absolute line/edge widths in body
//! units, and one primitive per drawn item. The encoding is deterministic;
//! anything the CGM model cannot express is recorded in the
//! [`LossReport`] (loud projection: a lossy drawing is refused).

use std::f64::consts::PI;

use ::eikogram::{
    BaselineMode, Color, Draw, DrawBody, Drawing, Fill, FillStyle, Item, LossReport, PathDraw,
    Stroke, TextAnchor, TextDraw, Width,
};

use crate::framing::{ElementHeader, CONTINUATION};

use super::decode::CloseType;

/// The VDC real precision the lowering selects for the picture body:
/// IEEE-style floating point, 11-bit exponent and 52-bit mantissa.
const VDC_REAL_EXPONENT_BITS: i64 = 11;
const VDC_REAL_MANTISSA_BITS: i64 = 52;

type Pt = (f64, f64);

#[derive(Default)]
struct Params(Vec<u8>);

impl Params {
    fn new() -> Self {
        Params(Vec::new())
    }

    fn signed(&mut self, value: i64, bits: u8) {
        let width = usize::from(bits / 8).clamp(1, 8);
        let full = value.to_be_bytes();
        self.0.extend_from_slice(&full[8 - width..]);
    }

    fn rgb(&mut self, color: Color) {
        self.0.push(color.red);
        self.0.push(color.green);
        self.0.push(color.blue);
    }

    fn string(&mut self, bytes: &[u8]) {
        if bytes.len() < 255 {
            self.0.push(bytes.len() as u8);
            self.0.extend_from_slice(bytes);
            return;
        }
        self.0.push(255);
        let mut chunks = bytes.chunks(0x7FFF).peekable();
        while let Some(chunk) = chunks.next() {
            let word =
                (chunk.len() as u16 & 0x7FFF) | if chunks.peek().is_some() { 0x8000 } else { 0 };
            self.0.extend_from_slice(&word.to_be_bytes());
            self.0.extend_from_slice(chunk);
        }
    }

    /// One VDC value in the real precision the lowering selects for the
    /// picture body (floating 64-bit: IEEE-style bits with no infinities or
    /// subnormals).
    fn vdc(&mut self, value: f64) -> bool {
        if !value.is_finite() {
            return false;
        }
        let bits = if value == 0.0 { 0 } else { value.to_bits() };
        self.0.extend_from_slice(&bits.to_be_bytes());
        true
    }

    fn point(&mut self, point: Pt) -> bool {
        self.vdc(point.0) && self.vdc(point.1)
    }

    /// One fixed 16.16 value (the default VDC real precision at the picture
    /// descriptor stage, before the `VDC REAL PRECISION` control element).
    fn fixed16_16(&mut self, value: f64) -> bool {
        let Some(bytes) = encode_fixed16_16(value) else {
            return false;
        };
        self.0.extend_from_slice(&bytes);
        true
    }
}

fn encode_fixed16_16(value: f64) -> Option<[u8; 4]> {
    if !value.is_finite() {
        return None;
    }
    let whole = value.floor();
    let fraction = ((value - whole) * 65536.0).round();
    let (whole, fraction) = if fraction >= 65536.0 {
        (whole + 1.0, 0.0)
    } else {
        (whole, fraction)
    };
    if !(-32768.0..=32767.0).contains(&whole) {
        return None;
    }
    let whole_i = whole as i16;
    let fraction_u = fraction as u16;
    let decoded = f64::from(whole_i) + f64::from(fraction_u) / 65536.0;
    if (decoded - value).abs() > 1e-9 {
        return None;
    }
    let mut out = [0u8; 4];
    out[..2].copy_from_slice(&whole_i.to_be_bytes());
    out[2..].copy_from_slice(&fraction_u.to_be_bytes());
    Some(out)
}

struct Lowerer<'a> {
    drawing: &'a Drawing,
    width: f64,
    height: f64,
    bytes: Vec<u8>,
    loss: LossReport,
    named_fonts: Vec<String>,
    unnamed_font_index: Option<i64>,
}

impl<'a> Lowerer<'a> {
    fn new(drawing: &'a Drawing) -> Self {
        let mut named_fonts = Vec::new();
        let mut has_unnamed = false;
        for item in &drawing.items {
            if let Item::Draw(Draw {
                body: DrawBody::Text(text),
                ..
            }) = item
            {
                match text.face.as_deref().filter(|name| !name.is_empty()) {
                    Some(name) => {
                        if !named_fonts.iter().any(|existing| existing == name) {
                            named_fonts.push(name.to_string());
                        }
                    }
                    None => has_unnamed = true,
                }
            }
        }
        let unnamed_font_index =
            (has_unnamed && !named_fonts.is_empty()).then_some(named_fonts.len() as i64 + 1);
        Lowerer {
            drawing,
            width: 0.0,
            height: 0.0,
            bytes: Vec::new(),
            loss: LossReport::faithful(),
            named_fonts,
            unnamed_font_index,
        }
    }

    fn face_index(&self, face: &Option<String>) -> Option<i64> {
        if self.named_fonts.is_empty() {
            return None;
        }
        match face.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => self
                .named_fonts
                .iter()
                .position(|existing| existing == name)
                .map(|index| index as i64 + 1),
            None => self.unnamed_font_index,
        }
    }

    fn element(&mut self, class: u8, id: u8, params: &[u8]) {
        if params.len() <= 30 {
            self.bytes
                .extend_from_slice(&ElementHeader::encode(class, id, params.len() as u8));
            self.bytes.extend_from_slice(params);
            if params.len() % 2 == 1 {
                self.bytes.push(0);
            }
            return;
        }
        self.bytes
            .extend_from_slice(&ElementHeader::encode_long(class, id));
        let mut chunks = params.chunks(0x7FFF).peekable();
        while let Some(chunk) = chunks.next() {
            let word = (chunk.len() as u16)
                | if chunks.peek().is_some() {
                    CONTINUATION
                } else {
                    0
                };
            self.bytes.extend_from_slice(&word.to_be_bytes());
            self.bytes.extend_from_slice(chunk);
            if chunk.len() % 2 == 1 {
                self.bytes.push(0);
            }
        }
    }

    fn empty(&mut self, class: u8, id: u8) {
        self.element(class, id, &[]);
    }

    fn enum_value(&mut self, class: u8, id: u8, value: i64) {
        let mut params = Params::new();
        params.signed(value, 16);
        self.element(class, id, &params.0);
    }

    fn index_value(&mut self, class: u8, id: u8, value: i64) {
        let mut params = Params::new();
        params.signed(value, 16);
        self.element(class, id, &params.0);
    }

    fn colour(&mut self, class: u8, id: u8, color: Color) {
        let mut params = Params::new();
        params.rgb(color);
        self.element(class, id, &params.0);
    }

    fn vdc_single(&mut self, class: u8, id: u8, value: f64) -> bool {
        let mut params = Params::new();
        if !params.vdc(value) {
            self.loss.push(
                "cgm-lower-coordinate",
                format!("a non-finite value cannot be encoded in {class}-{id}"),
            );
            return false;
        }
        self.element(class, id, &params.0);
        true
    }

    fn points_element(&mut self, class: u8, id: u8, points: &[Pt]) {
        let mut params = Params::new();
        let mut valid = true;
        for point in points {
            valid &= params.point(*point);
        }
        if !valid {
            self.loss.push(
                "cgm-lower-coordinate",
                format!("a non-finite point cannot be encoded in {class}-{id}"),
            );
        }
        self.element(class, id, &params.0);
    }

    fn to_vdc(&self, point: Pt) -> Pt {
        (point.0, self.height - point.1)
    }

    fn emit(&mut self) {
        self.emit_envelope_and_header();
        let items = self.drawing.items.clone();
        for item in &items {
            self.emit_item(item);
        }
        self.empty(0, 5); // END PICTURE
        self.empty(0, 2); // END METAFILE
    }

    fn emit_envelope_and_header(&mut self) {
        let canvas = self.drawing.canvas.clone();
        let mut width = canvas.width;
        let mut height = canvas.height;
        if !width.is_finite() || width < 0.0 {
            self.loss.push(
                "cgm-lower-canvas",
                format!("canvas width {width} is not a finite non-negative number"),
            );
            width = if width.is_finite() { width.abs() } else { 0.0 };
        }
        if !height.is_finite() || height < 0.0 {
            self.loss.push(
                "cgm-lower-canvas",
                format!("canvas height {height} is not a finite non-negative number"),
            );
            height = if height.is_finite() {
                height.abs()
            } else {
                0.0
            };
        }
        self.width = width;
        self.height = height;
        if canvas.preamble.tx != 0.0 || canvas.preamble.ty != 0.0 {
            self.loss.push(
                "cgm-lower-canvas",
                "the canvas preamble anchor cannot be carried",
            );
        }
        if canvas.degenerate_y_repair || canvas.alias_namespace || canvas.scale != 1 {
            self.loss.push(
                "cgm-lower-canvas",
                "canvas repair, alias, or scale flags cannot be carried",
            );
        }

        let mut params = Params::new();
        params.string(b"eikogram");
        self.element(0, 1, &params.0); // BEGIN METAFILE
        let mut params = Params::new();
        params.signed(1, 16);
        self.element(1, 1, &params.0); // METAFILE VERSION 1
        let mut params = Params::new();
        params.signed(8, 16);
        self.element(1, 7, &params.0); // COLOUR PRECISION 8
        if !self.named_fonts.is_empty() {
            let mut params = Params::new();
            for name in &self.named_fonts {
                params.string(name.as_bytes());
            }
            if self.unnamed_font_index.is_some() {
                params.string(b"");
            }
            self.element(1, 10, &params.0); // FONT LIST
        }
        // Real VDC: the extent is encoded at the default fixed 16.16
        // precision (control elements only start after BEGIN PICTURE BODY).
        self.enum_value(1, 3, 1); // VDC TYPE real
        let mut params = Params::new();
        params.string(b"");
        self.element(0, 3, &params.0); // BEGIN PICTURE
        self.enum_value(2, 2, 1); // COLOUR SELECTION MODE direct
        let mut params = Params::new();
        let extent_ok = params.fixed16_16(0.0)
            && params.fixed16_16(0.0)
            && params.fixed16_16(width)
            && params.fixed16_16(height);
        if !extent_ok {
            self.loss.push(
                "cgm-lower-canvas",
                format!(
                    "canvas extent {width}x{height} cannot be encoded at the default fixed 16.16 VDC precision"
                ),
            );
        }
        self.element(2, 6, &params.0); // VDC EXTENT
        self.enum_value(2, 3, 0); // LINE WIDTH SPECIFICATION MODE absolute
        self.enum_value(2, 5, 0); // EDGE WIDTH SPECIFICATION MODE absolute
        self.empty(0, 4); // BEGIN PICTURE BODY
        let mut params = Params::new();
        params.signed(1, 16);
        params.signed(VDC_REAL_EXPONENT_BITS, 16);
        params.signed(VDC_REAL_MANTISSA_BITS, 16);
        self.element(3, 2, &params.0); // VDC REAL PRECISION floating 11/52
    }

    fn emit_item(&mut self, item: &Item) {
        match item {
            Item::GroupOpen { transform } => {
                let identity = transform.m11 == 1.0
                    && transform.m12 == 0.0
                    && transform.m21 == 0.0
                    && transform.m22 == 1.0
                    && transform.dx == 0.0
                    && transform.dy == 0.0;
                if !identity {
                    self.loss.push(
                        "cgm-lower-transform",
                        "a group transform cannot be carried; the group's content is emitted untransformed",
                    );
                }
            }
            Item::GroupClose => {}
            Item::StatePush => self.empty(3, 11),
            Item::StatePop => self.empty(3, 12),
            Item::DefineClip(_) => self.loss.push(
                "cgm-lower-clip",
                "a clip definition cannot be carried; CGM carries the current clip rectangle only",
            ),
            Item::DefineRasterPattern(_) => self.loss.push(
                "cgm-lower-pattern",
                "a raster pattern definition cannot be carried",
            ),
            Item::DefineHatchPattern(_) => self.loss.push(
                "cgm-lower-pattern",
                "a hatch pattern definition cannot be carried",
            ),
            Item::ClipRectangle(rect) => {
                let x1 = rect.left as f64;
                let x2 = rect.right as f64;
                let y_bottom = self.height - rect.bottom as f64;
                let y_top = self.height - rect.top as f64;
                let mut params = Params::new();
                let ok = params.point((x1.min(x2), y_bottom.min(y_top)))
                    && params.point((x1.max(x2), y_bottom.max(y_top)));
                if !ok {
                    self.loss.push(
                        "cgm-lower-coordinate",
                        "a clip rectangle coordinate is not finite",
                    );
                }
                self.element(3, 5, &params.0);
            }
            Item::ClipReset => self.enum_value(3, 6, 0),
            Item::ClipFromPath => self.loss.push(
                "cgm-lower-clip",
                "a clip derived from the current path cannot be carried",
            ),
            Item::Draw(draw) => self.emit_draw(draw),
        }
    }

    fn emit_draw(&mut self, draw: &Draw) {
        if draw.origin.is_some()
            || draw.scale.is_some()
            || draw.clip_bracket.is_some()
            || draw.clip_join
            || draw.world_transform.is_some()
            || draw.provenance.is_some()
            || draw.device_paint.is_some()
        {
            self.loss.push(
                "cgm-lower-draw-field",
                "a carried device-space field or provenance payload cannot be expressed in CGM",
            );
        }
        if draw.paint.clip.is_some() || draw.paint.stroke_from_fill {
            self.loss.push(
                "cgm-lower-paint",
                "a clip reference or stroke-from-fill flag cannot be expressed in CGM",
            );
        }
        match &draw.body {
            DrawBody::Shape(shape) => self.emit_shape(&shape.kind, &draw.paint),
            DrawBody::Path(path) => {
                self.emit_path(path, &draw.paint);
            }
            DrawBody::Text(text) => self.emit_text(text),
            DrawBody::Image(_) => self.loss.push(
                "cgm-lower-image",
                "an embedded raster cannot be expressed as a CGM primitive",
            ),
            DrawBody::BareRect(_) => self.loss.push(
                "cgm-lower-bare-rect",
                "a carried textual rectangle provenance cannot be expressed in CGM",
            ),
        }
    }

    fn emit_shape(&mut self, kind: &::eikogram::ShapeKind, paint: &::eikogram::PathPaint) {
        match *kind {
            ::eikogram::ShapeKind::Rect {
                x,
                y,
                width,
                height,
            } => {
                if !(x.is_finite() && y.is_finite() && width.is_finite() && height.is_finite()) {
                    self.loss.push(
                        "cgm-lower-coordinate",
                        "a non-finite rectangle cannot be encoded",
                    );
                    return;
                }
                let (x0, x1, y0, y1) = if width >= 0.0 && height >= 0.0 {
                    (x, x + width, y, y + height)
                } else {
                    self.loss.push(
                        "cgm-lower-shape",
                        "a rectangle with negative extent has its corners normalised",
                    );
                    (
                        x.min(x + width),
                        x.max(x + width),
                        y.min(y + height),
                        y.max(y + height),
                    )
                };
                let stroke = self.lower_stroke_for_area(paint.stroke.as_ref());
                self.emit_area_attrs(paint.fill.as_ref(), stroke);
                let p1 = self.to_vdc((x0, y0));
                let p2 = self.to_vdc((x1, y1));
                let mut params = Params::new();
                let ok = params.point(p1) && params.point(p2);
                if !ok {
                    self.loss.push(
                        "cgm-lower-coordinate",
                        "a non-finite rectangle coordinate cannot be encoded",
                    );
                }
                self.element(4, 11, &params.0); // RECTANGLE
            }
            ::eikogram::ShapeKind::RoundedRect { .. } => self.loss.push(
                "cgm-lower-shape",
                "a rounded rectangle has no CGM primitive and is dropped",
            ),
            ::eikogram::ShapeKind::Ellipse { cx, cy, rx, ry } => {
                if !(cx.is_finite() && cy.is_finite() && rx.is_finite() && ry.is_finite()) {
                    self.loss.push(
                        "cgm-lower-coordinate",
                        "a non-finite ellipse cannot be encoded",
                    );
                    return;
                }
                let rx = rx.abs();
                let ry = ry.abs();
                let stroke = self.lower_stroke_for_area(paint.stroke.as_ref());
                self.emit_area_attrs(paint.fill.as_ref(), stroke);
                let centre = self.to_vdc((cx, cy));
                if rx == ry {
                    let mut params = Params::new();
                    let ok = params.point(centre) && params.vdc(rx);
                    if !ok {
                        self.loss.push(
                            "cgm-lower-coordinate",
                            "a non-finite circle value cannot be encoded",
                        );
                    }
                    self.element(4, 12, &params.0); // CIRCLE
                } else {
                    let p1 = (centre.0 + rx, centre.1);
                    let p2 = (centre.0, centre.1 + ry);
                    let mut params = Params::new();
                    let ok = params.point(centre) && params.point(p1) && params.point(p2);
                    if !ok {
                        self.loss.push(
                            "cgm-lower-coordinate",
                            "a non-finite ellipse value cannot be encoded",
                        );
                    }
                    self.element(4, 17, &params.0); // ELLIPSE
                }
            }
        }
    }

    fn lower_stroke_for_area(&mut self, stroke: Option<&Stroke>) -> Option<(Color, f64)> {
        match stroke {
            None | Some(Stroke::NoneWithZeroWidth) => None,
            Some(Stroke::FromFill { color }) => {
                self.loss.push(
                    "cgm-lower-stroke",
                    "the unpainted-pen fallback cannot be carried; a solid edge is emitted",
                );
                Some((*color, 1.0))
            }
            Some(Stroke::Solid {
                color,
                width,
                dash,
                cap,
                join,
            }) => {
                if dash.is_some() || cap.is_some() || join.is_some() {
                    self.loss.push(
                        "cgm-lower-line-style",
                        "a dash pattern, line cap, or line join cannot be carried",
                    );
                }
                let width = width_to_f64(*width);
                if !width.is_finite() || width < 0.0 {
                    self.loss.push(
                        "cgm-lower-width",
                        format!("a stroke width {width} cannot be encoded"),
                    );
                    return Some((*color, 0.0));
                }
                Some((*color, width))
            }
        }
    }

    fn lower_stroke_for_open(&mut self, stroke: Option<&Stroke>) -> Option<(Color, f64)> {
        match stroke {
            None => {
                self.loss.push(
                    "cgm-lower-stroke",
                    "an open path without a stroke is invisible and is dropped",
                );
                None
            }
            Some(Stroke::NoneWithZeroWidth) => {
                self.loss.push(
                    "cgm-lower-stroke",
                    "a zero-width suppressed stroke cannot be expressed on an open path; dropped",
                );
                None
            }
            Some(stroke) => self.lower_stroke_for_area(Some(stroke)),
        }
    }

    fn emit_area_attrs(&mut self, fill: Option<&Fill>, stroke: Option<(Color, f64)>) {
        match fill.map(|fill| &fill.style) {
            Some(FillStyle::Solid { color }) => {
                self.enum_value(5, 22, 1); // INTERIOR STYLE solid
                self.colour(5, 23, *color);
            }
            Some(FillStyle::None) | None => self.enum_value(5, 22, 0), // INTERIOR STYLE hollow
            Some(FillStyle::PatternRef { .. }) | Some(FillStyle::HatchRef { .. }) => {
                self.loss.push(
                    "cgm-lower-fill",
                    "pattern or hatch references cannot be carried; the interior is left unfilled",
                );
                self.enum_value(5, 22, 0);
            }
        }
        match stroke {
            Some((color, width)) => {
                self.enum_value(5, 30, 1); // EDGE VISIBILITY on
                self.colour(5, 29, color);
                self.vdc_single(5, 28, width); // EDGE WIDTH
                self.index_value(5, 27, 1); // EDGE TYPE solid
            }
            None => self.enum_value(5, 30, 0), // EDGE VISIBILITY off
        }
    }

    fn emit_line_attrs(&mut self, color: Color, width: f64) {
        self.colour(5, 4, color); // LINE COLOUR
        self.vdc_single(5, 3, width); // LINE WIDTH
        self.index_value(5, 2, 1); // LINE TYPE solid
    }

    fn emit_path(&mut self, path: &PathDraw, paint: &::eikogram::PathPaint) {
        if path.geometry.join != ::eikogram::CoordJoin::Tuple {
            self.loss.push(
                "cgm-lower-coord-join",
                "the linear coordinate join style cannot be carried",
            );
        }
        let segments = &path.geometry.segments;
        if segments.is_empty() {
            self.loss.push("cgm-lower-path", "an empty path is dropped");
            return;
        }
        if let Some(arc) = parse_arc_path(segments) {
            self.emit_arc(&arc, paint);
            return;
        }
        let Some(contours) = line_contours(segments) else {
            self.loss.push(
                "cgm-lower-path",
                "a path with curve segments other than a single arc cannot be carried",
            );
            return;
        };
        if let Some(PathShape::Disjoint(points)) = disjoint_points(&contours, path.program) {
            let stroke = self.lower_stroke_for_open(paint.stroke.as_ref());
            let Some((color, width)) = stroke else {
                return;
            };
            self.emit_line_attrs(color, width);
            let vdc: Vec<Pt> = points.iter().map(|p| self.to_vdc(*p)).collect();
            self.points_element(4, 2, &vdc); // DISJOINT POLYLINE
            return;
        }
        if contours.len() > 1 {
            self.loss.push(
                "cgm-lower-path",
                "a multi-contour path is split into separate line primitives",
            );
        }
        let closed = |contour: &(Vec<Pt>, bool)| -> bool {
            contour.1 || matches!(path.program, Some(::eikogram::PathProgram::Polygon))
        };
        for contour in &contours {
            let (points, _) = contour;
            if points.len() < 2 {
                self.loss.push(
                    "cgm-lower-path",
                    "a contour with fewer than two points is dropped",
                );
                continue;
            }
            if closed(contour) {
                if points.len() < 3 {
                    self.loss.push(
                        "cgm-lower-path",
                        "a closed contour with fewer than three points is dropped",
                    );
                    continue;
                }
                let stroke = self.lower_stroke_for_area(paint.stroke.as_ref());
                self.emit_area_attrs(paint.fill.as_ref(), stroke);
                let vdc: Vec<Pt> = points.iter().map(|p| self.to_vdc(*p)).collect();
                self.points_element(4, 7, &vdc); // POLYGON
            } else {
                let stroke = self.lower_stroke_for_open(paint.stroke.as_ref());
                let Some((color, width)) = stroke else {
                    continue;
                };
                self.emit_line_attrs(color, width);
                let vdc: Vec<Pt> = points.iter().map(|p| self.to_vdc(*p)).collect();
                self.points_element(4, 1, &vdc); // POLYLINE
            }
        }
    }

    fn emit_arc(&mut self, arc: &ArcSpec, paint: &::eikogram::PathPaint) {
        let Some(centre) = arc_centre_svg(
            arc.start,
            arc.end,
            arc.rx,
            arc.ry,
            arc.rotation,
            arc.large,
            arc.sweep,
        ) else {
            self.loss
                .push("cgm-lower-arc", "a degenerate arc cannot be encoded");
            return;
        };
        let circular =
            (arc.rx - arc.ry).abs() <= 1e-9 * arc.rx.abs().max(1.0) && arc.rotation == 0.0;
        if circular {
            let radius = arc.rx.abs().max(arc.ry.abs());
            if radius == 0.0 {
                self.loss
                    .push("cgm-lower-arc", "a zero-radius arc is dropped");
                return;
            }
            let start_angle = (arc.start.1 - centre.1).atan2(arc.start.0 - centre.0);
            let end_angle = (arc.end.1 - centre.1).atan2(arc.end.0 - centre.0);
            let mut delta = if arc.sweep {
                (end_angle - start_angle).rem_euclid(2.0 * PI)
            } else {
                (start_angle - end_angle).rem_euclid(2.0 * PI)
            };
            if delta < 1e-12 {
                delta = 2.0 * PI;
            }
            let mid_angle = if arc.sweep {
                start_angle + delta / 2.0
            } else {
                start_angle - delta / 2.0
            };
            let mid = (
                centre.0 + radius * mid_angle.cos(),
                centre.1 + radius * mid_angle.sin(),
            );
            let start_vdc = self.to_vdc(arc.start);
            let mid_vdc = self.to_vdc(mid);
            let end_vdc = self.to_vdc(arc.end);
            match arc.close {
                None => {
                    let stroke = self.lower_stroke_for_open(paint.stroke.as_ref());
                    let Some((color, width)) = stroke else {
                        return;
                    };
                    self.emit_line_attrs(color, width);
                    let mut params = Params::new();
                    let ok =
                        params.point(start_vdc) && params.point(mid_vdc) && params.point(end_vdc);
                    if !ok {
                        self.loss.push(
                            "cgm-lower-coordinate",
                            "a non-finite arc point cannot be encoded",
                        );
                    }
                    self.element(4, 13, &params.0); // CIRCULAR ARC 3 POINT
                }
                Some(close) => {
                    let stroke = self.lower_stroke_for_area(paint.stroke.as_ref());
                    self.emit_area_attrs(paint.fill.as_ref(), stroke);
                    let mut params = Params::new();
                    let ok =
                        params.point(start_vdc) && params.point(mid_vdc) && params.point(end_vdc);
                    if !ok {
                        self.loss.push(
                            "cgm-lower-coordinate",
                            "a non-finite arc point cannot be encoded",
                        );
                    }
                    params.signed(close_type_value(close), 16);
                    self.element(4, 14, &params.0); // CIRCULAR ARC 3 POINT CLOSE
                }
            }
            return;
        }
        self.emit_elliptical_arc(arc, centre, paint);
    }

    fn emit_elliptical_arc(&mut self, arc: &ArcSpec, centre: Pt, paint: &::eikogram::PathPaint) {
        let rotation = arc.rotation.to_radians();
        let (sin_r, cos_r) = (rotation.sin(), rotation.cos());
        let rx = arc.rx.abs();
        let ry = arc.ry.abs();
        if rx == 0.0 || ry == 0.0 {
            self.loss
                .push("cgm-lower-arc", "a zero-axis elliptical arc is dropped");
            return;
        }
        // Principal axes in output space; the conjugate radius v is signed
        // so that increasing parameter t follows the arc's sweep direction.
        let u = (cos_r * rx, sin_r * rx);
        let v = if arc.sweep {
            (-sin_r * ry, cos_r * ry)
        } else {
            (sin_r * ry, -cos_r * ry)
        };
        let centre_vdc = self.to_vdc(centre);
        let p1_vdc = (centre_vdc.0 + u.0, centre_vdc.1 - u.1);
        let p2_vdc = (centre_vdc.0 + v.0, centre_vdc.1 - v.1);
        let start_vec = (arc.start.0 - centre.0, -(arc.start.1 - centre.1));
        let end_vec = (arc.end.0 - centre.0, -(arc.end.1 - centre.1));
        match arc.close {
            None => {
                let stroke = self.lower_stroke_for_open(paint.stroke.as_ref());
                let Some((color, width)) = stroke else {
                    return;
                };
                self.emit_line_attrs(color, width);
                let mut params = Params::new();
                let ok = params.point(centre_vdc)
                    && params.point(p1_vdc)
                    && params.point(p2_vdc)
                    && params.vdc(start_vec.0)
                    && params.vdc(start_vec.1)
                    && params.vdc(end_vec.0)
                    && params.vdc(end_vec.1);
                if !ok {
                    self.loss.push(
                        "cgm-lower-coordinate",
                        "a non-finite elliptical arc value cannot be encoded",
                    );
                }
                self.element(4, 18, &params.0); // ELLIPTICAL ARC
            }
            Some(close) => {
                let stroke = self.lower_stroke_for_area(paint.stroke.as_ref());
                self.emit_area_attrs(paint.fill.as_ref(), stroke);
                let mut params = Params::new();
                let ok = params.point(centre_vdc)
                    && params.point(p1_vdc)
                    && params.point(p2_vdc)
                    && params.vdc(start_vec.0)
                    && params.vdc(start_vec.1)
                    && params.vdc(end_vec.0)
                    && params.vdc(end_vec.1);
                if !ok {
                    self.loss.push(
                        "cgm-lower-coordinate",
                        "a non-finite elliptical arc value cannot be encoded",
                    );
                }
                params.signed(close_type_value(close), 16);
                self.element(4, 19, &params.0); // ELLIPTICAL ARC CLOSE
            }
        }
    }

    fn emit_text(&mut self, text: &TextDraw) {
        if text.italic || text.underline || text.strikeout || text.weight != 0 {
            self.loss.push(
                "cgm-lower-text",
                "italic, underline, strikeout, and weight cannot be carried",
            );
        }
        if text.native.is_some()
            || text.font_continuation
            || text.device_run.is_some()
            || text.rotation == Some(0)
        {
            self.loss.push(
                "cgm-lower-text",
                "native font facts, font continuation, device run, or zero rotation cannot be carried",
            );
        }
        if !(text.x.is_finite() && text.y.is_finite() && text.font_height.is_finite())
            || text.font_height < 0.0
        {
            self.loss.push(
                "cgm-lower-coordinate",
                "a non-finite or negative text placement cannot be encoded",
            );
            return;
        }
        self.colour(5, 14, text.color); // TEXT COLOUR
        self.vdc_single(5, 15, text.font_height); // CHARACTER HEIGHT
        let rotation = text.rotation.unwrap_or(0);
        let angle = -(rotation as f64).to_radians();
        let (sin_a, cos_a) = (angle.sin(), angle.cos());
        // Up vector (first) and base vector (second) in y-up VDC space.
        let mut params = Params::new();
        let up = (-sin_a, cos_a);
        let base = (cos_a, sin_a);
        let ok = params.vdc(up.0) && params.vdc(up.1) && params.vdc(base.0) && params.vdc(base.1);
        if !ok {
            self.loss.push(
                "cgm-lower-coordinate",
                "a non-finite character orientation cannot be encoded",
            );
        }
        self.element(5, 16, &params.0); // CHARACTER ORIENTATION
        let h = match text.anchor {
            TextAnchor::Start => 1,
            TextAnchor::Middle => 2,
            TextAnchor::End => 3,
        };
        let v = match text.baseline {
            BaselineMode::AtY => 4,
            BaselineMode::Raised => 1,
        };
        let mut params = Params::new();
        params.signed(h, 16);
        params.signed(v, 16);
        let _ = params.fixed16_16(0.0);
        let _ = params.fixed16_16(0.0);
        self.element(5, 18, &params.0); // TEXT ALIGNMENT
        self.enum_value(5, 17, 0); // TEXT PATH right
        if let Some(index) = self.face_index(&text.face) {
            self.index_value(5, 10, index); // TEXT FONT INDEX
        }
        let position = self.to_vdc((text.x, text.y));
        let mut params = Params::new();
        let ok = params.point(position);
        params.signed(1, 16); // final flag
        params.string(text.content.as_bytes());
        if !ok {
            self.loss.push(
                "cgm-lower-coordinate",
                "a non-finite text position cannot be encoded",
            );
        }
        self.element(4, 4, &params.0); // TEXT
    }
}

fn width_to_f64(width: Width) -> f64 {
    match width {
        Width::OnePixel | Width::OneLegacy => 1.0,
        Width::Scaled(value) => value,
        Width::Count(value) => value as f64,
        Width::Zero => 0.0,
    }
}

fn close_type_value(close: CloseType) -> i64 {
    match close {
        CloseType::Pie => 0,
        CloseType::Chord => 1,
    }
}

struct ArcSpec {
    start: Pt,
    end: Pt,
    rx: f64,
    ry: f64,
    rotation: f64,
    large: bool,
    sweep: bool,
    close: Option<CloseType>,
}

/// Recognises the single-arc path shape our projection produces (and the
/// natural representation of an arc drawing): MoveTo, ArcTo, and optionally
/// a LineTo-centre plus Close (pie) or Close (chord).
fn parse_arc_path(segments: &[::eikogram::Segment]) -> Option<ArcSpec> {
    use ::eikogram::Segment;
    let Segment::MoveTo { x: sx, y: sy } = segments.first()? else {
        return None;
    };
    let Segment::ArcTo {
        rx,
        ry,
        rotation,
        large,
        sweep,
        x: ex,
        y: ey,
    } = segments.get(1)?
    else {
        return None;
    };
    let start = (*sx, *sy);
    let end = (*ex, *ey);
    let rest = &segments[2..];
    let close = match rest {
        [] => None,
        [Segment::Close] => Some(CloseType::Chord),
        [Segment::LineTo { x, y }, Segment::Close] => {
            let centre = arc_centre_svg(start, end, *rx, *ry, *rotation, *large, *sweep)?;
            if (x - centre.0).abs() <= 1e-3 && (y - centre.1).abs() <= 1e-3 {
                Some(CloseType::Pie)
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some(ArcSpec {
        start,
        end,
        rx: *rx,
        ry: *ry,
        rotation: *rotation,
        large: *large,
        sweep: *sweep,
        close,
    })
}

fn line_contours(segments: &[::eikogram::Segment]) -> Option<Vec<(Vec<Pt>, bool)>> {
    use ::eikogram::Segment;
    let mut contours: Vec<(Vec<Pt>, bool)> = Vec::new();
    let mut current: Option<(Vec<Pt>, bool)> = None;
    for segment in segments {
        match segment {
            Segment::MoveTo { x, y } => {
                if let Some(contour) = current.take() {
                    contours.push(contour);
                }
                current = Some((vec![(*x, *y)], false));
            }
            Segment::LineTo { x, y } => {
                let contour = current.as_mut()?;
                contour.0.push((*x, *y));
            }
            Segment::Close => {
                let contour = current.as_mut()?;
                contour.1 = true;
            }
            _ => return None,
        }
    }
    if let Some(contour) = current {
        contours.push(contour);
    }
    Some(contours)
}

enum PathShape {
    Disjoint(Vec<Pt>),
}

fn disjoint_points(
    contours: &[(Vec<Pt>, bool)],
    program: Option<::eikogram::PathProgram>,
) -> Option<PathShape> {
    let is_multi = matches!(
        program,
        Some(::eikogram::PathProgram::MultiContour { closed: false })
    );
    if !is_multi {
        return None;
    }
    if contours.is_empty()
        || contours
            .iter()
            .any(|(points, closed)| points.len() != 2 || *closed)
    {
        return None;
    }
    let mut points = Vec::with_capacity(contours.len() * 2);
    for (contour, _) in contours {
        points.push(contour[0]);
        points.push(contour[1]);
    }
    Some(PathShape::Disjoint(points))
}

fn arc_centre_svg(
    start: Pt,
    end: Pt,
    rx: f64,
    ry: f64,
    rotation_deg: f64,
    large: bool,
    sweep: bool,
) -> Option<Pt> {
    let rx = rx.abs();
    let ry = ry.abs();
    if rx == 0.0 || ry == 0.0 {
        return None;
    }
    let phi = rotation_deg.to_radians();
    let (sin_phi, cos_phi) = (phi.sin(), phi.cos());
    let dx = (start.0 - end.0) / 2.0;
    let dy = (start.1 - end.1) / 2.0;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;
    let mut rx = rx;
    let mut ry = ry;
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
    }
    let sign = if large != sweep { 1.0 } else { -1.0 };
    let num = (rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p).max(0.0);
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    if den == 0.0 {
        return None;
    }
    let coef = sign * (num / den).sqrt();
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * (-ry * x1p / rx);
    let cx = cos_phi * cxp - sin_phi * cyp + (start.0 + end.0) / 2.0;
    let cy = sin_phi * cxp + cos_phi * cyp + (start.1 + end.1) / 2.0;
    if !cx.is_finite() || !cy.is_finite() {
        return None;
    }
    Some((cx, cy))
}

/// Lowers a drawing to the canonical CGM binary stream.
pub(crate) fn encode(drawing: &Drawing) -> Result<Vec<u8>, LossReport> {
    let mut lower = Lowerer::new(drawing);
    lower.emit();
    if lower.loss.is_faithful() {
        Ok(lower.bytes)
    } else {
        Err(lower.loss)
    }
}

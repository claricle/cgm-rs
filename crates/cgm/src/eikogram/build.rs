//! Building an [`eikogram::Drawing`] from the decoded CGM operations.
//!
//! The CGM VDC space is y-up; the Eikogram Drawing Model's output space is
//! y-down document pixels. The VDC extent chosen by the decoder becomes the
//! canvas (width and height); every coordinate is mapped
//! `x_out = x_vdc - x_min`, `y_out = y_max - y_vdc`. Paint and text
//! attributes are resolved against the CGM graphics state snapshotted on
//! each primitive. Anything the drawing model cannot carry is recorded in
//! the [`LossReport`] with a stable code and a human-readable detail.

use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;

use ::eikogram::{
    Arrangement, BaselineMode, Canvas, Color, CoordJoin, DeviceRect, Draw, DrawBody, Drawing, Fill,
    FillStyle, HatchPatternDef, HatchStyle, ImageArrangement, ImageDraw, Item, LossReport,
    PathDraw, PathGeometry, PathPaint, PathProgram, Preamble, Raster, RasterFormat,
    RasterPatternDef, Segment, ShapeDraw, ShapeKind, Stroke, TextAnchor, TextDraw, Width,
};

use super::decode::{
    CloseType, Decoded, Extent, Ink, PatternTable, Point, RawOp, SizeMode, SizeValue, Style,
};

/// The built drawing plus the losses recorded while building it.
pub(crate) struct Built {
    pub drawing: Drawing,
    pub loss: LossReport,
}

type Pt = (f64, f64);

fn map_point(p: Point, xmin: f64, ymax: f64) -> Pt {
    (p.x - xmin, ymax - p.y)
}

fn draw_item(paint: PathPaint, arrangement: Arrangement, body: DrawBody) -> Item {
    Item::Draw(Draw {
        paint,
        arrangement,
        body,
        origin: None,
        scale: None,
        clip_bracket: None,
        clip_join: false,
        world_transform: None,
        provenance: None,
        device_paint: None,
    })
}

fn path_item(
    geometry: PathGeometry,
    program: Option<PathProgram>,
    paint: PathPaint,
    arrangement: Arrangement,
) -> Item {
    draw_item(
        paint,
        arrangement,
        DrawBody::Path(PathDraw { geometry, program }),
    )
}

fn shape_item(kind: ShapeKind, paint: PathPaint, arrangement: Arrangement) -> Item {
    draw_item(paint, arrangement, DrawBody::Shape(ShapeDraw { kind }))
}

struct Builder {
    xmin: f64,
    ymax: f64,
    width: f64,
    height: f64,
    items: Vec<Item>,
    loss: LossReport,
    patterns: HashMap<i64, PatternTable>,
    emitted_hatches: HashSet<i64>,
    emitted_patterns: HashSet<i64>,
}

impl Builder {
    fn colour(&mut self, ink: Ink, what: &str) -> Color {
        match ink {
            Ink::Rgb { color, lossy } => {
                if lossy {
                    self.loss.push(
                        "cgm-colour-precision",
                        format!("{what} direct colour is quantised to 8-bit sRGB"),
                    );
                }
                color
            }
            Ink::Indexed(index) => {
                self.loss.push(
                    "cgm-indexed-colour",
                    format!(
                        "{what} uses colour index {index}; the drawing model carries RGB colours only"
                    ),
                );
                let grey = (index & 0xFF) as u8;
                Color::new(grey, grey, grey)
            }
        }
    }

    fn width_value(&mut self, size: SizeValue, what: &str) -> f64 {
        let value = match size.mode {
            SizeMode::Absolute | SizeMode::Scaled => size.value,
            SizeMode::Fractional => size.value * self.width.max(self.height),
            SizeMode::Millimetres => size.value * 96.0 / 25.4,
        };
        if !value.is_finite() || value < 0.0 {
            self.loss.push(
                "cgm-width",
                format!(
                    "{what} value {} cannot be carried as a stroke width",
                    size.value
                ),
            );
            return 0.0;
        }
        value
    }

    fn line_stroke(&mut self, style: &Style) -> Stroke {
        if style.line_type != 1 {
            self.loss.push(
                "cgm-line-type",
                format!(
                    "LINE TYPE index {} cannot be carried; the stroke is drawn solid",
                    style.line_type
                ),
            );
        }
        let color = self.colour(style.line_colour, "LINE COLOUR");
        let width = self.width_value(style.line_width, "LINE WIDTH");
        Stroke::Solid {
            color,
            width: Width::Scaled(width),
            dash: None,
            cap: None,
            join: None,
        }
    }

    fn edge_stroke(&mut self, style: &Style) -> Option<Stroke> {
        if !style.edge_visible {
            return None;
        }
        if style.edge_type != 1 {
            self.loss.push(
                "cgm-line-type",
                format!(
                    "EDGE TYPE index {} cannot be carried; the edge is drawn solid",
                    style.edge_type
                ),
            );
        }
        let color = self.colour(style.edge_colour, "EDGE COLOUR");
        let width = self.width_value(style.edge_width, "EDGE WIDTH");
        Some(Stroke::Solid {
            color,
            width: Width::Scaled(width),
            dash: None,
            cap: None,
            join: None,
        })
    }

    fn area_fill(&mut self, style: &Style) -> Fill {
        match style.interior_style {
            0 | 4 => Fill::none(),
            1 => Fill::solid(self.colour(style.fill_colour, "FILL COLOUR")),
            2 => self.pattern_fill(style),
            3 => self.hatch_fill(style),
            other => {
                self.loss.push(
                    "cgm-interior-style",
                    format!(
                        "INTERIOR STYLE {other} cannot be carried by the drawing model; the interior is left unfilled"
                    ),
                );
                Fill::none()
            }
        }
    }

    fn hatch_fill(&mut self, style: &Style) -> Fill {
        let Some(hatch_style) = hatch_style(style.hatch_index) else {
            self.loss.push(
                "cgm-hatch",
                format!(
                    "HATCH INDEX {} cannot be carried; the interior is left unfilled",
                    style.hatch_index
                ),
            );
            return Fill::none();
        };
        let colour = self.colour(style.fill_colour, "FILL COLOUR");
        let id = format!("cgm-hatch-{}", style.hatch_index);
        if self.emitted_hatches.insert(style.hatch_index) {
            self.items.push(Item::DefineHatchPattern(HatchPatternDef {
                id: id.clone(),
                style: hatch_style,
                foreground: colour,
                background: None,
            }));
        }
        Fill {
            style: FillStyle::HatchRef { id },
        }
    }

    fn pattern_fill(&mut self, style: &Style) -> Fill {
        let index = style.pattern_index;
        let Some(table) = self.patterns.get(&index).cloned() else {
            self.loss.push(
                "cgm-pattern",
                format!(
                    "PATTERN INDEX {index} has no decoded PATTERN TABLE; the interior is left unfilled"
                ),
            );
            return Fill::none();
        };
        if table.cells.len() != table.nx.saturating_mul(table.ny) {
            self.loss.push(
                "cgm-pattern",
                format!(
                    "PATTERN TABLE {index} has {} cells for {}x{} dimensions; the interior is left unfilled",
                    table.cells.len(),
                    table.nx,
                    table.ny
                ),
            );
            return Fill::none();
        }
        let mut pixels = Vec::with_capacity(table.cells.len());
        let mut lossy = false;
        let mut indexed = false;
        for ink in &table.cells {
            match ink {
                Ink::Rgb { color, lossy: l } => {
                    lossy |= *l;
                    pixels.push([color.red, color.green, color.blue]);
                }
                Ink::Indexed(_) => indexed = true,
            }
        }
        if indexed {
            self.loss.push(
                "cgm-indexed-colour",
                format!(
                    "PATTERN TABLE {index} uses indexed colours; the drawing model carries RGB colours only, so the interior is left unfilled"
                ),
            );
            return Fill::none();
        }
        if lossy {
            self.loss.push(
                "cgm-colour-precision",
                format!("PATTERN TABLE {index} direct colours are quantised to 8-bit sRGB"),
            );
        }
        let raster_id = u32::try_from(index).unwrap_or(0);
        let id = format!("cgm-pattern-{raster_id}");
        if self.emitted_patterns.insert(index) {
            let payload = crate::png::encode_rgb(table.nx as u32, table.ny as u32, &pixels);
            self.items.push(Item::DefineRasterPattern(RasterPatternDef {
                id: raster_id,
                raster: Raster {
                    format: RasterFormat::Png,
                    payload,
                },
                width: table.nx as i64,
                height: table.ny as i64,
            }));
        }
        Fill {
            style: FillStyle::PatternRef { id },
        }
    }

    fn open_paint(&mut self, style: &Style) -> PathPaint {
        PathPaint {
            fill: None,
            stroke: Some(self.line_stroke(style)),
            clip: None,
            stroke_from_fill: false,
        }
    }

    fn area_paint(&mut self, style: &Style) -> PathPaint {
        let fill = self.area_fill(style);
        let stroke = self.edge_stroke(style);
        PathPaint {
            fill: Some(fill),
            stroke,
            clip: None,
            stroke_from_fill: false,
        }
    }

    fn device_coord(&mut self, value: f64, what: &str) -> i64 {
        if !value.is_finite() {
            self.loss.push(
                "cgm-device-precision",
                format!("{what} coordinate is not finite"),
            );
            return 0;
        }
        let rounded = value.round();
        if (value - rounded).abs() > 1e-6 {
            self.loss.push(
                "cgm-device-precision",
                format!(
                    "{what} coordinate {value} is rounded to the device rectangle's integer grid"
                ),
            );
        }
        if rounded < i64::MIN as f64 || rounded > i64::MAX as f64 {
            self.loss.push(
                "cgm-device-precision",
                format!("{what} coordinate {value} is out of range"),
            );
            return 0;
        }
        rounded as i64
    }

    fn text_rotation(&mut self, style: &Style) -> Option<i32> {
        let (bx, by) = style.base_vector;
        if bx == 0.0 && by == 0.0 {
            self.loss.push(
                "cgm-character-orientation",
                "CHARACTER ORIENTATION base vector is zero; the text is unrotated",
            );
            return None;
        }
        let angle_vdc = by.atan2(bx).to_degrees();
        let mut rotation = normalize_angle(-angle_vdc);
        if rotation.abs() < 1e-9 {
            return None;
        }
        let rounded = rotation.round();
        if (rotation - rounded).abs() > 1e-4 {
            self.loss.push(
                "cgm-character-orientation",
                format!(
                    "CHARACTER ORIENTATION angle {rotation} degrees is rounded to whole degrees"
                ),
            );
        }
        rotation = rounded;
        if rotation == 0.0 {
            None
        } else {
            Some(rotation as i32)
        }
    }

    fn text_anchor(&mut self, style: &Style) -> (TextAnchor, BaselineMode) {
        let anchor = match style.text_h_align {
            0 | 1 => TextAnchor::Start,
            2 => TextAnchor::Middle,
            3 => TextAnchor::End,
            4 => {
                self.loss.push(
                    "cgm-continuous-alignment",
                    "continuous horizontal alignment cannot be carried; the text is left aligned",
                );
                TextAnchor::Start
            }
            other => {
                self.loss.push(
                    "cgm-text-alignment",
                    format!("unknown horizontal alignment {other}; the text is left aligned"),
                );
                TextAnchor::Start
            }
        };
        let baseline = match style.text_v_align {
            0 | 4 | 5 => BaselineMode::AtY,
            1..=3 => BaselineMode::Raised,
            6 => {
                self.loss.push(
                    "cgm-continuous-alignment",
                    "continuous vertical alignment cannot be carried; the text sits at its y",
                );
                BaselineMode::AtY
            }
            other => {
                self.loss.push(
                    "cgm-text-alignment",
                    format!("unknown vertical alignment {other}; the text sits at its y"),
                );
                BaselineMode::AtY
            }
        };
        (anchor, baseline)
    }

    fn build_op(&mut self, op: RawOp) {
        match op {
            RawOp::ClipRect { p1, p2 } => {
                let a = map_point(p1, self.xmin, self.ymax);
                let b = map_point(p2, self.xmin, self.ymax);
                let left = self.device_coord(a.0.min(b.0), "clip rectangle");
                let right = self.device_coord(a.0.max(b.0), "clip rectangle");
                let top = self.device_coord(a.1.min(b.1), "clip rectangle");
                let bottom = self.device_coord(a.1.max(b.1), "clip rectangle");
                self.items.push(Item::ClipRectangle(DeviceRect {
                    left,
                    top,
                    right,
                    bottom,
                }));
            }
            RawOp::ClipReset => self.items.push(Item::ClipReset),
            RawOp::StatePush => self.items.push(Item::StatePush),
            RawOp::StatePop => self.items.push(Item::StatePop),
            RawOp::Polyline { points, style } => {
                if points.len() < 2 {
                    self.loss.push(
                        "cgm-polyline",
                        "POLYLINE has fewer than two points and is dropped",
                    );
                    return;
                }
                let mut geometry = PathGeometry::new(CoordJoin::Tuple);
                for (index, point) in points.into_iter().enumerate() {
                    let (x, y) = map_point(point, self.xmin, self.ymax);
                    if index == 0 {
                        geometry.push(Segment::MoveTo { x, y });
                    } else {
                        geometry.push(Segment::LineTo { x, y });
                    }
                }
                let paint = self.open_paint(&style);
                self.items.push(path_item(
                    geometry,
                    Some(PathProgram::Polyline),
                    paint,
                    Arrangement::ContourOpen {
                        leading_fill_space: false,
                    },
                ));
            }
            RawOp::DisjointPolyline { points, style } => {
                if points.len() < 2 || points.len() % 2 != 0 {
                    self.loss.push(
                        "cgm-disjoint-polyline",
                        "DISJOINT POLYLINE does not carry an even number of at least two points",
                    );
                    return;
                }
                let mut geometry = PathGeometry::new(CoordJoin::Tuple);
                for pair in points.chunks(2) {
                    let (x0, y0) = map_point(pair[0], self.xmin, self.ymax);
                    let (x1, y1) = map_point(pair[1], self.xmin, self.ymax);
                    geometry.push(Segment::MoveTo { x: x0, y: y0 });
                    geometry.push(Segment::LineTo { x: x1, y: y1 });
                }
                let paint = self.open_paint(&style);
                self.items.push(path_item(
                    geometry,
                    Some(PathProgram::MultiContour { closed: false }),
                    paint,
                    Arrangement::ContourOpen {
                        leading_fill_space: false,
                    },
                ));
            }
            RawOp::Polygon { points, style } => {
                if points.len() < 3 {
                    self.loss.push(
                        "cgm-polygon",
                        "POLYGON has fewer than three points and is dropped",
                    );
                    return;
                }
                let geometry = polygon_geometry(&points, self.xmin, self.ymax);
                let paint = self.area_paint(&style);
                self.items.push(path_item(
                    geometry,
                    Some(PathProgram::Polygon),
                    paint,
                    Arrangement::RegionFillFirst,
                ));
            }
            RawOp::PolygonSet { polygons, style } => {
                for polygon in polygons {
                    if polygon.points.len() < 3 {
                        self.loss.push(
                            "cgm-polygon-set",
                            "a POLYGON SET polygon has fewer than three points and is dropped",
                        );
                        continue;
                    }
                    let visible = polygon.edge_visible.iter().filter(|v| **v).count();
                    let stroke_visible = if visible == polygon.edge_visible.len() {
                        true
                    } else if visible == 0 {
                        false
                    } else {
                        self.loss.push(
                            "cgm-polygon-set-edges",
                            "POLYGON SET mixes visible and invisible edges; the visible edges are drawn",
                        );
                        true
                    };
                    let fill = self.area_fill(&style);
                    let stroke = if stroke_visible {
                        self.edge_stroke(&style)
                    } else {
                        None
                    };
                    let paint = PathPaint {
                        fill: Some(fill),
                        stroke,
                        clip: None,
                        stroke_from_fill: false,
                    };
                    let geometry = polygon_geometry(&polygon.points, self.xmin, self.ymax);
                    self.items.push(path_item(
                        geometry,
                        Some(PathProgram::Polygon),
                        paint,
                        Arrangement::RegionFillFirst,
                    ));
                }
            }
            RawOp::Rect { p1, p2, style } => {
                let a = map_point(p1, self.xmin, self.ymax);
                let b = map_point(p2, self.xmin, self.ymax);
                let x = a.0.min(b.0);
                let y = a.1.min(b.1);
                let width = (a.0 - b.0).abs();
                let height = (a.1 - b.1).abs();
                let paint = self.area_paint(&style);
                self.items.push(shape_item(
                    ShapeKind::Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                    paint,
                    Arrangement::RegionFillFirst,
                ));
            }
            RawOp::Circle {
                centre,
                radius,
                style,
            } => {
                let (cx, cy) = map_point(centre, self.xmin, self.ymax);
                let radius = if radius < 0.0 {
                    self.loss.push(
                        "cgm-circle",
                        "CIRCLE radius is negative; its magnitude is used",
                    );
                    radius.abs()
                } else {
                    radius
                };
                if !radius.is_finite() {
                    self.loss
                        .push("cgm-circle", "CIRCLE radius is not finite; dropped");
                    return;
                }
                let paint = self.area_paint(&style);
                self.items.push(shape_item(
                    ShapeKind::Ellipse {
                        cx,
                        cy,
                        rx: radius,
                        ry: radius,
                    },
                    paint,
                    Arrangement::RegionFillFirst,
                ));
            }
            RawOp::Ellipse {
                centre,
                p1,
                p2,
                style,
            } => {
                let (cx, cy) = map_point(centre, self.xmin, self.ymax);
                let p1 = map_point(p1, self.xmin, self.ymax);
                let p2 = map_point(p2, self.xmin, self.ymax);
                let u = (p1.0 - cx, p1.1 - cy);
                let v = (p2.0 - cx, p2.1 - cy);
                let sxx = u.0 * u.0 + v.0 * v.0;
                let syy = u.1 * u.1 + v.1 * v.1;
                let sxy = u.0 * u.1 + v.0 * v.1;
                let scale = (sxx.abs() + syy.abs()).max(1.0);
                let (rx, ry) = if sxy.abs() > 1e-9 * scale {
                    // The principal axes of a rotated ellipse: the drawing
                    // model's ShapeKind::Ellipse carries no rotation.
                    let trace = sxx + syy;
                    let disc = ((sxx - syy).powi(2) + 4.0 * sxy * sxy).sqrt();
                    let a = ((trace + disc) / 2.0).max(0.0).sqrt();
                    let b = ((trace - disc) / 2.0).max(0.0).sqrt();
                    self.loss.push(
                        "cgm-ellipse-rotated",
                        "ELLIPSE is rotated; the drawing model carries axis-aligned ellipses only, so its principal axes are used without rotation",
                    );
                    (a, b)
                } else {
                    (sxx.max(0.0).sqrt(), syy.max(0.0).sqrt())
                };
                if !rx.is_finite() || !ry.is_finite() || rx == 0.0 || ry == 0.0 {
                    self.loss.push(
                        "cgm-ellipse-degenerate",
                        "ELLIPSE has a zero or non-finite conjugate radius and is dropped",
                    );
                    return;
                }
                let paint = self.area_paint(&style);
                self.items.push(shape_item(
                    ShapeKind::Ellipse { cx, cy, rx, ry },
                    paint,
                    Arrangement::RegionFillFirst,
                ));
            }
            RawOp::CircularArc3 {
                start,
                mid,
                end,
                close,
                style,
            } => {
                let start = map_point(start, self.xmin, self.ymax);
                let mid = map_point(mid, self.xmin, self.ymax);
                let end = map_point(end, self.xmin, self.ymax);
                let Some((centre, radius)) = circle_through(start, mid, end) else {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "CIRCULAR ARC 3 POINT's three points are collinear; dropped",
                    );
                    return;
                };
                let Some((large, sweep)) = arc_flags(centre, start, mid, end) else {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "CIRCULAR ARC 3 POINT's start and end coincide; dropped",
                    );
                    return;
                };
                let geometry =
                    arc_geometry(start, end, centre, radius, radius, 0.0, large, sweep, close);
                let paint = self.arc_paint(&style, close.is_some());
                let arrangement = if close.is_some() {
                    Arrangement::RegionFillFirst
                } else {
                    Arrangement::ContourOpen {
                        leading_fill_space: false,
                    }
                };
                self.items
                    .push(path_item(geometry, None, paint, arrangement));
            }
            RawOp::CircularArcCentre {
                centre,
                start_vec,
                end_vec,
                radius,
                close,
                style,
            } => {
                let start_len = start_vec.0.hypot(start_vec.1);
                let end_len = end_vec.0.hypot(end_vec.1);
                if start_len == 0.0 || end_len == 0.0 {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "CIRCULAR ARC CENTRE has a zero start or end vector; dropped",
                    );
                    return;
                }
                let radius = if radius < 0.0 {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "CIRCULAR ARC CENTRE radius is negative; its magnitude is used",
                    );
                    radius.abs()
                } else {
                    radius
                };
                if !radius.is_finite() || radius == 0.0 {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "CIRCULAR ARC CENTRE has a zero or non-finite radius; dropped",
                    );
                    return;
                }
                let start_angle = start_vec.1.atan2(start_vec.0);
                let end_angle = end_vec.1.atan2(end_vec.0);
                let delta = (end_angle - start_angle).rem_euclid(2.0 * PI);
                if delta < 1e-12 {
                    self.loss.push(
                        "cgm-arc-coincident-rays",
                        "CIRCULAR ARC CENTRE start and end rays coincide; dropped",
                    );
                    return;
                }
                let large = delta > PI;
                let start_vdc = Point {
                    x: centre.x + radius * start_vec.0 / start_len,
                    y: centre.y + radius * start_vec.1 / start_len,
                };
                let end_vdc = Point {
                    x: centre.x + radius * end_vec.0 / end_len,
                    y: centre.y + radius * end_vec.1 / end_len,
                };
                let centre_out = map_point(centre, self.xmin, self.ymax);
                let start = map_point(start_vdc, self.xmin, self.ymax);
                let end = map_point(end_vdc, self.xmin, self.ymax);
                // The y flip reverses the angular direction: positive
                // rotation in the y-up VDC becomes clockwise (sweep false)
                // in the y-down output space.
                let geometry = arc_geometry(
                    start, end, centre_out, radius, radius, 0.0, large, false, close,
                );
                let paint = self.arc_paint(&style, close.is_some());
                let arrangement = if close.is_some() {
                    Arrangement::RegionFillFirst
                } else {
                    Arrangement::ContourOpen {
                        leading_fill_space: false,
                    }
                };
                self.items
                    .push(path_item(geometry, None, paint, arrangement));
            }
            RawOp::EllipticalArc {
                centre,
                p1,
                p2,
                start_vec,
                end_vec,
                close,
                style,
            } => {
                let centre_out = map_point(centre, self.xmin, self.ymax);
                let p1_out = map_point(p1, self.xmin, self.ymax);
                let p2_out = map_point(p2, self.xmin, self.ymax);
                let u = (p1_out.0 - centre_out.0, p1_out.1 - centre_out.1);
                let v = (p2_out.0 - centre_out.0, p2_out.1 - centre_out.1);
                let det = u.0 * v.1 - u.1 * v.0;
                if det.abs() < 1e-12 {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "ELLIPTICAL ARC's conjugate radii are collinear; dropped",
                    );
                    return;
                }
                let start_dir = (start_vec.0, -start_vec.1);
                let end_dir = (end_vec.0, -end_vec.1);
                let Some(t_start) = ellipse_parameter(u, v, det, start_dir) else {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "ELLIPTICAL ARC start vector is zero; dropped",
                    );
                    return;
                };
                let Some(t_end) = ellipse_parameter(u, v, det, end_dir) else {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "ELLIPTICAL ARC end vector is zero; dropped",
                    );
                    return;
                };
                let delta = (t_end - t_start).rem_euclid(2.0 * PI);
                if delta < 1e-12 {
                    self.loss.push(
                        "cgm-arc-coincident-rays",
                        "ELLIPTICAL ARC start and end rays coincide; dropped",
                    );
                    return;
                }
                let sxx = u.0 * u.0 + v.0 * v.0;
                let syy = u.1 * u.1 + v.1 * v.1;
                let sxy = u.0 * u.1 + v.0 * v.1;
                let trace = sxx + syy;
                let disc = ((sxx - syy).powi(2) + 4.0 * sxy * sxy).sqrt();
                let a = ((trace + disc) / 2.0).max(0.0).sqrt();
                let b = ((trace - disc) / 2.0).max(0.0).sqrt();
                if a == 0.0 || b == 0.0 || !a.is_finite() || !b.is_finite() {
                    self.loss.push(
                        "cgm-arc-degenerate",
                        "ELLIPTICAL ARC's ellipse is degenerate; dropped",
                    );
                    return;
                }
                let theta = 0.5 * (2.0 * sxy).atan2(sxx - syy);
                let rotation = theta.to_degrees();
                let start = (
                    centre_out.0 + u.0 * t_start.cos() + v.0 * t_start.sin(),
                    centre_out.1 + u.1 * t_start.cos() + v.1 * t_start.sin(),
                );
                let end = (
                    centre_out.0 + u.0 * t_end.cos() + v.0 * t_end.sin(),
                    centre_out.1 + u.1 * t_end.cos() + v.1 * t_end.sin(),
                );
                let sweep = det > 0.0;
                let large = delta > PI;
                let geometry =
                    arc_geometry(start, end, centre_out, a, b, rotation, large, sweep, close);
                let paint = self.arc_paint(&style, close.is_some());
                let arrangement = if close.is_some() {
                    Arrangement::RegionFillFirst
                } else {
                    Arrangement::ContourOpen {
                        leading_fill_space: false,
                    }
                };
                self.items
                    .push(path_item(geometry, None, paint, arrangement));
            }
            RawOp::PolyMarker { points, style } => {
                if points.is_empty() {
                    self.loss
                        .push("cgm-polymarker", "POLYMARKER has no points and is dropped");
                    return;
                }
                if !(1..=5).contains(&style.marker_type) {
                    self.loss.push(
                        "cgm-polymarker",
                        format!(
                            "MARKER TYPE {} cannot be carried; the marker is dropped",
                            style.marker_type
                        ),
                    );
                    return;
                }
                let size = self.width_value(style.marker_size, "MARKER SIZE");
                if size.is_nan() || size <= 0.0 {
                    self.loss.push(
                        "cgm-polymarker",
                        "MARKER SIZE is not positive; the marker is dropped",
                    );
                    return;
                }
                let color = self.colour(style.marker_colour, "MARKER COLOUR");
                for point in points {
                    let (cx, cy) = map_point(point, self.xmin, self.ymax);
                    let radius = size / 2.0;
                    match style.marker_type {
                        1 => {
                            self.items.push(shape_item(
                                ShapeKind::Ellipse {
                                    cx,
                                    cy,
                                    rx: radius,
                                    ry: radius,
                                },
                                PathPaint {
                                    fill: Some(Fill::solid(color)),
                                    stroke: None,
                                    clip: None,
                                    stroke_from_fill: false,
                                },
                                Arrangement::RegionFillFirst,
                            ));
                        }
                        4 => {
                            let stroke = Stroke::Solid {
                                color,
                                width: Width::Scaled(1.0),
                                dash: None,
                                cap: None,
                                join: None,
                            };
                            self.items.push(shape_item(
                                ShapeKind::Ellipse {
                                    cx,
                                    cy,
                                    rx: radius,
                                    ry: radius,
                                },
                                PathPaint {
                                    fill: Some(Fill::none()),
                                    stroke: Some(stroke),
                                    clip: None,
                                    stroke_from_fill: false,
                                },
                                Arrangement::RegionFillFirst,
                            ));
                        }
                        marker_type => {
                            let mut geometry = PathGeometry::new(CoordJoin::Tuple);
                            let horizontal = ((cx - radius, cy), (cx + radius, cy));
                            let vertical = ((cx, cy - radius), (cx, cy + radius));
                            let diagonal_a =
                                ((cx - radius, cy - radius), (cx + radius, cy + radius));
                            let diagonal_b =
                                ((cx - radius, cy + radius), (cx + radius, cy - radius));
                            match marker_type {
                                2 => {
                                    push_line_segment(&mut geometry, horizontal.0, horizontal.1);
                                    push_line_segment(&mut geometry, vertical.0, vertical.1);
                                }
                                3 => {
                                    push_line_segment(&mut geometry, horizontal.0, horizontal.1);
                                    push_line_segment(&mut geometry, vertical.0, vertical.1);
                                    push_line_segment(&mut geometry, diagonal_a.0, diagonal_a.1);
                                    push_line_segment(&mut geometry, diagonal_b.0, diagonal_b.1);
                                }
                                _ => {
                                    push_line_segment(&mut geometry, diagonal_a.0, diagonal_a.1);
                                    push_line_segment(&mut geometry, diagonal_b.0, diagonal_b.1);
                                }
                            }
                            let stroke = Stroke::Solid {
                                color,
                                width: Width::Scaled(1.0),
                                dash: None,
                                cap: None,
                                join: None,
                            };
                            let paint = PathPaint {
                                fill: None,
                                stroke: Some(stroke),
                                clip: None,
                                stroke_from_fill: false,
                            };
                            self.items.push(path_item(
                                geometry,
                                Some(PathProgram::MultiContour { closed: false }),
                                paint,
                                Arrangement::ContourOpen {
                                    leading_fill_space: false,
                                },
                            ));
                        }
                    }
                }
            }
            RawOp::CellArray {
                p,
                q,
                r,
                nx,
                ny,
                cells,
            } => {
                if nx == 0 || ny == 0 || cells.len() != nx.saturating_mul(ny) {
                    self.loss.push(
                        "cgm-cell-array",
                        "CELL ARRAY dimensions do not match its cell count; the raster is dropped",
                    );
                    return;
                }
                let mut pixels = Vec::with_capacity(cells.len());
                let mut lossy = false;
                let mut indexed = false;
                for ink in &cells {
                    match ink {
                        Ink::Rgb { color, lossy: l } => {
                            lossy |= *l;
                            pixels.push([color.red, color.green, color.blue]);
                        }
                        Ink::Indexed(_) => indexed = true,
                    }
                }
                if indexed {
                    self.loss.push(
                        "cgm-indexed-colour",
                        "CELL ARRAY uses indexed colours; the drawing model carries RGB colours only, so the raster is dropped",
                    );
                    return;
                }
                if lossy {
                    self.loss.push(
                        "cgm-colour-precision",
                        "CELL ARRAY direct colours are quantised to 8-bit sRGB",
                    );
                }
                let po = map_point(p, self.xmin, self.ymax);
                let qo = map_point(q, self.xmin, self.ymax);
                let ro = map_point(r, self.xmin, self.ymax);
                let column_vec = (qo.0 - po.0, qo.1 - po.1);
                let row_vec = (ro.0 - po.0, ro.1 - po.1);
                let scale = self.width.max(self.height).max(1.0);
                let eps = 1e-9 * scale;
                if column_vec.1.abs() > eps
                    || row_vec.0.abs() > eps
                    || column_vec.0.abs() <= eps
                    || row_vec.1.abs() <= eps
                {
                    self.loss.push(
                        "cgm-cell-array",
                        "CELL ARRAY is rotated or skewed; the drawing model carries axis-aligned rasters only, so the raster is dropped",
                    );
                    return;
                }
                let flip_columns = column_vec.0 < 0.0;
                let flip_rows = row_vec.1 < 0.0;
                let mut oriented = pixels;
                if flip_columns {
                    for row in oriented.chunks_mut(nx) {
                        row.reverse();
                    }
                }
                if flip_rows {
                    let mut flipped = Vec::with_capacity(oriented.len());
                    for row in (0..ny).rev() {
                        flipped.extend_from_slice(&oriented[row * nx..(row + 1) * nx]);
                    }
                    oriented = flipped;
                }
                let corners_x = [po.0, qo.0, ro.0, qo.0 + ro.0 - po.0];
                let corners_y = [po.1, qo.1, ro.1, qo.1 + ro.1 - po.1];
                let xmin = corners_x.iter().copied().fold(f64::INFINITY, f64::min);
                let xmax = corners_x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let ymin = corners_y.iter().copied().fold(f64::INFINITY, f64::min);
                let ymax = corners_y.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let width = xmax - xmin;
                let height = ymax - ymin;
                if width <= 0.0 || height <= 0.0 || !width.is_finite() || !height.is_finite() {
                    self.loss.push(
                        "cgm-cell-array",
                        "CELL ARRAY has a zero or non-finite extent; the raster is dropped",
                    );
                    return;
                }
                let payload = crate::png::encode_rgb(nx as u32, ny as u32, &oriented);
                self.items.push(draw_item(
                    PathPaint::default(),
                    Arrangement::RegionFillFirst,
                    DrawBody::Image(ImageDraw {
                        raster: Raster {
                            format: RasterFormat::Png,
                            payload,
                        },
                        arrangement: ImageArrangement::Placed {
                            x: xmin,
                            y: ymin,
                            width,
                            height,
                        },
                    }),
                ));
            }
            RawOp::Text {
                position,
                content,
                face,
                style,
            } => {
                if style.text_path != 0 {
                    self.loss.push(
                        "cgm-text-path",
                        format!(
                            "TEXT PATH {} cannot be carried; the text is drawn along the right path",
                            style.text_path
                        ),
                    );
                }
                let (x, y) = map_point(position, self.xmin, self.ymax);
                let color = self.colour(style.text_colour, "TEXT COLOUR");
                let font_height = match style.character_height {
                    Some(height) => {
                        if height < 0.0 {
                            self.loss.push(
                                "cgm-text-height",
                                "CHARACTER HEIGHT is negative; its magnitude is used",
                            );
                        }
                        height.abs()
                    }
                    None => 0.01 * self.width.max(self.height),
                };
                let rotation = self.text_rotation(&style);
                let (anchor, baseline) = self.text_anchor(&style);
                let text = TextDraw {
                    x,
                    y,
                    font_height,
                    face,
                    color,
                    rotation,
                    italic: false,
                    underline: false,
                    strikeout: false,
                    weight: 0,
                    anchor,
                    baseline,
                    content,
                    native: None,
                    font_continuation: false,
                    device_run: None,
                };
                self.items.push(draw_item(
                    PathPaint::default(),
                    Arrangement::RegionFillFirst,
                    DrawBody::Text(text),
                ));
            }
        }
    }

    fn arc_paint(&mut self, style: &Style, closed: bool) -> PathPaint {
        if closed {
            self.area_paint(style)
        } else {
            self.open_paint(style)
        }
    }
}

fn normalize_angle(mut degrees: f64) -> f64 {
    degrees %= 360.0;
    if degrees > 180.0 {
        degrees -= 360.0;
    } else if degrees <= -180.0 {
        degrees += 360.0;
    }
    degrees
}

fn polygon_geometry(points: &[Point], xmin: f64, ymax: f64) -> PathGeometry {
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    for (index, point) in points.iter().enumerate() {
        let (x, y) = map_point(*point, xmin, ymax);
        if index == 0 {
            geometry.push(Segment::MoveTo { x, y });
        } else {
            geometry.push(Segment::LineTo { x, y });
        }
    }
    geometry.push(Segment::Close);
    geometry
}

fn circle_through(a: Pt, b: Pt, c: Pt) -> Option<(Pt, f64)> {
    let denominator = 2.0 * (a.0 * (b.1 - c.1) + b.0 * (c.1 - a.1) + c.0 * (a.1 - b.1));
    if denominator.abs() < 1e-12 || !denominator.is_finite() {
        return None;
    }
    let a_sq = a.0 * a.0 + a.1 * a.1;
    let b_sq = b.0 * b.0 + b.1 * b.1;
    let c_sq = c.0 * c.0 + c.1 * c.1;
    let ux = (a_sq * (b.1 - c.1) + b_sq * (c.1 - a.1) + c_sq * (a.1 - b.1)) / denominator;
    let uy = (a_sq * (c.0 - b.0) + b_sq * (a.0 - c.0) + c_sq * (b.0 - a.0)) / denominator;
    let radius = (a.0 - ux).hypot(a.1 - uy);
    if !radius.is_finite() || radius == 0.0 {
        return None;
    }
    Some(((ux, uy), radius))
}

/// The SVG-style large-arc and sweep flags for the arc from `start` to `end`
/// passing through `mid`.
fn arc_flags(centre: Pt, start: Pt, mid: Pt, end: Pt) -> Option<(bool, bool)> {
    let angle = |p: Pt| (p.1 - centre.1).atan2(p.0 - centre.0);
    let a_start = angle(start);
    let a_mid = angle(mid);
    let a_end = angle(end);
    let tau = 2.0 * PI;
    let delta_end = (a_end - a_start).rem_euclid(tau);
    if delta_end < 1e-12 {
        return None;
    }
    let delta_mid = (a_mid - a_start).rem_euclid(tau);
    if delta_mid <= delta_end + 1e-12 {
        Some((delta_end > PI, true))
    } else {
        let delta_back = (a_start - a_end).rem_euclid(tau);
        Some((delta_back > PI, false))
    }
}

/// Parameter `t` of the ellipse `C + u cos t + v sin t` whose point lies on
/// the ray from the centre in direction `dir`. Returns `None` for a zero
/// direction or a singular basis.
fn ellipse_parameter(u: Pt, v: Pt, det: f64, dir: Pt) -> Option<f64> {
    if dir.0 == 0.0 && dir.1 == 0.0 {
        return None;
    }
    let a = (v.1 * dir.0 - v.0 * dir.1) / det;
    let b = (-u.1 * dir.0 + u.0 * dir.1) / det;
    let norm = a.hypot(b);
    if norm == 0.0 || !norm.is_finite() {
        return None;
    }
    Some((b / norm).atan2(a / norm))
}

#[allow(clippy::too_many_arguments)]
fn arc_geometry(
    start: Pt,
    end: Pt,
    centre: Pt,
    rx: f64,
    ry: f64,
    rotation: f64,
    large: bool,
    sweep: bool,
    close: Option<CloseType>,
) -> PathGeometry {
    let mut geometry = PathGeometry::new(CoordJoin::Tuple);
    geometry.push(Segment::MoveTo {
        x: start.0,
        y: start.1,
    });
    geometry.push(Segment::ArcTo {
        rx,
        ry,
        rotation,
        large,
        sweep,
        x: end.0,
        y: end.1,
    });
    if let Some(close) = close {
        if close == CloseType::Pie {
            geometry.push(Segment::LineTo {
                x: centre.0,
                y: centre.1,
            });
        }
        geometry.push(Segment::Close);
    }
    geometry
}

fn normalize_extent(extent: Extent) -> (f64, f64, f64, f64) {
    let xmin = extent.p1.x.min(extent.p2.x);
    let xmax = extent.p1.x.max(extent.p2.x);
    let ymin = extent.p1.y.min(extent.p2.y);
    let ymax = extent.p1.y.max(extent.p2.y);
    (xmin, ymin, xmax, ymax)
}

fn hatch_style(index: i64) -> Option<HatchStyle> {
    match index {
        1 => Some(HatchStyle::Horizontal),
        2 => Some(HatchStyle::Vertical),
        3 => Some(HatchStyle::ForwardDiagonal),
        4 => Some(HatchStyle::BackDiagonal),
        5 => Some(HatchStyle::Cross),
        6 => Some(HatchStyle::DiagonalCross),
        _ => None,
    }
}

fn push_line_segment(geometry: &mut PathGeometry, from: Pt, to: Pt) {
    geometry.push(Segment::MoveTo {
        x: from.0,
        y: from.1,
    });
    geometry.push(Segment::LineTo { x: to.0, y: to.1 });
}

/// Builds the drawing from decoded operations.
pub(crate) fn build(decoded: Decoded) -> Built {
    let Decoded {
        ops,
        extent,
        mut loss,
        patterns,
    } = decoded;
    let (xmin, ymin, xmax, ymax) = normalize_extent(extent);
    let mut width = xmax - xmin;
    let mut height = ymax - ymin;
    let mut xmin_used = xmin;
    let mut ymax_used = ymax;
    if !xmin.is_finite()
        || !ymin.is_finite()
        || !xmax.is_finite()
        || !ymax.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width < 0.0
        || height < 0.0
    {
        loss.push(
            "cgm-extent",
            "the VDC extent is not a finite rectangle; the canvas is zero-sized",
        );
        width = 0.0;
        height = 0.0;
        xmin_used = 0.0;
        ymax_used = 0.0;
    }
    let canvas = Canvas {
        width,
        height,
        preamble: Preamble { tx: 0.0, ty: 0.0 },
        degenerate_y_repair: false,
        alias_namespace: false,
        scale: 1,
    };
    let mut builder = Builder {
        xmin: xmin_used,
        ymax: ymax_used,
        width,
        height,
        items: Vec::new(),
        loss,
        patterns,
        emitted_hatches: HashSet::new(),
        emitted_patterns: HashSet::new(),
    };
    for op in ops {
        builder.build_op(op);
    }
    Built {
        drawing: Drawing {
            canvas,
            items: builder.items,
        },
        loss: builder.loss,
    }
}

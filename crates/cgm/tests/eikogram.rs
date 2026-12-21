//! The eikogram projection contract: `eikogram-cgm` implements
//! `eikogram::ToDrawing` / `FromDrawing` in its `eikogram` module, with a
//! `LossReport` for everything the drawing model cannot carry. These tests
//! drive the traits over synthetic CGM streams and the cgm-testsuite corpus.

use std::fs;
use std::path::{Path, PathBuf};

use eikogram::{
    Arrangement, BaselineMode, Canvas, Color, CoordJoin, DeviceRect, Draw, DrawBody, Drawing, Fill,
    FromDrawing, Item, PathPaint, Preamble, ShapeDraw, ShapeKind, Stroke, TextAnchor, TextDraw,
    ToDrawing, Width,
};
use eikogram_cgm::eikogram::{document_to_drawing, project};
use eikogram_cgm::Document;

// ---------------------------------------------------------------------------
// A small byte-exact CGM builder for the synthetic projection tests.
// ---------------------------------------------------------------------------

fn short(class: u8, id: u8, params: &[u8]) -> Vec<u8> {
    assert!(params.len() <= 30);
    let header = ((u16::from(class)) << 12) | ((u16::from(id) & 0x7F) << 5) | params.len() as u16;
    let mut out = header.to_be_bytes().to_vec();
    out.extend_from_slice(params);
    if params.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

fn i16s(values: &[i64]) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values {
        out.extend_from_slice(&(*value as i16).to_be_bytes());
    }
    out
}

fn point(x: i64, y: i64) -> Vec<u8> {
    i16s(&[x, y])
}

fn extent(x1: i64, y1: i64, x2: i64, y2: i64) -> Vec<u8> {
    i16s(&[x1, y1, x2, y2])
}

fn rgb(r: u8, g: u8, b: u8) -> Vec<u8> {
    vec![r, g, b]
}

fn string(value: &str) -> Vec<u8> {
    assert!(value.len() < 255);
    let mut out = vec![value.len() as u8];
    out.extend_from_slice(value.as_bytes());
    out
}

fn fixed16_16(value: f64) -> Vec<u8> {
    let scaled = (value * 65536.0).round() as i32;
    scaled.to_be_bytes().to_vec()
}

/// The full synthetic stream: every primitive and attribute the projection
/// understands, arranged in one picture with a direct-colour state.
fn full_fixture_bytes() -> Vec<u8> {
    cat(&[
        short(0, 1, &string("fixture")),      // BEGIN METAFILE
        short(1, 1, &i16s(&[1])),             // METAFILE VERSION 1
        short(1, 10, &string("Helvetica")),   // FONT LIST
        short(0, 3, &string("Picture")),      // BEGIN PICTURE
        short(2, 2, &i16s(&[1])),             // COLOUR SELECTION MODE direct
        short(2, 6, &extent(0, 0, 200, 100)), // VDC EXTENT
        short(2, 3, &i16s(&[0])),             // LINE WIDTH SPEC MODE absolute
        short(2, 5, &i16s(&[0])),             // EDGE WIDTH SPEC MODE absolute
        short(0, 4, &[]),                     // BEGIN PICTURE BODY
        // POLYLINE: red, width 3
        short(5, 4, &rgb(255, 0, 0)), // LINE COLOUR
        short(5, 3, &i16s(&[3])),     // LINE WIDTH (absolute VDC 3)
        short(5, 2, &i16s(&[1])),     // LINE TYPE 1
        short(4, 1, &cat(&[point(10, 10), point(50, 10), point(50, 40)])), // POLYLINE
        // POLYGON: green fill, blue edge, width 2
        short(5, 22, &i16s(&[1])),     // INTERIOR STYLE solid
        short(5, 23, &rgb(0, 255, 0)), // FILL COLOUR
        short(5, 30, &i16s(&[1])),     // EDGE VISIBILITY on
        short(5, 29, &rgb(0, 0, 255)), // EDGE COLOUR
        short(5, 28, &i16s(&[2])),     // EDGE WIDTH
        short(5, 27, &i16s(&[1])),     // EDGE TYPE 1
        short(
            4,
            7,
            &cat(&[point(20, 10), point(60, 10), point(60, 50), point(20, 50)]),
        ), // POLYGON
        // RECTANGLE: same area state
        short(4, 11, &extent(100, 20, 160, 70)), // RECTANGLE
        // CIRCLE: same area state
        short(4, 12, &cat(&[point(100, 50), i16s(&[10])])), // CIRCLE
        // ELLIPSE: centre (150,50), conjugate endpoints (170,50),(150,60)
        short(
            4,
            17,
            &cat(&[point(150, 50), point(170, 50), point(150, 60)]),
        ),
        // TEXT
        short(5, 14, &rgb(0, 0, 0)),        // TEXT COLOUR
        short(5, 15, &i16s(&[12])),         // CHARACTER HEIGHT
        short(5, 16, &i16s(&[0, 1, 1, 0])), // CHARACTER ORIENTATION up, base
        short(
            5,
            18,
            &cat(&[i16s(&[1, 4]), fixed16_16(0.0), fixed16_16(0.0)]),
        ), // TEXT ALIGNMENT left/base
        short(5, 17, &i16s(&[0])),          // TEXT PATH right
        short(4, 4, &cat(&[point(10, 90), i16s(&[1]), string("hi")])), // TEXT
        // CLIP RECTANGLE
        short(3, 5, &extent(5, 5, 50, 50)),
        // SAVE/RESTORE primitive context with a colour change in between
        short(3, 11, &[]),
        short(5, 4, &rgb(1, 2, 3)),
        short(3, 12, &[]),
        // POLYLINE after restore: the restored line colour is red
        short(4, 1, &cat(&[point(10, 20), point(30, 40)])),
        short(0, 5, &[]), // END PICTURE
        short(0, 2, &[]), // END METAFILE
    ])
}

fn minimal_bytes_with(elements: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = cat(&[short(0, 1, &string("t")), short(1, 1, &i16s(&[1]))]);
    for element in elements {
        bytes.extend_from_slice(element);
    }
    bytes.extend_from_slice(&short(0, 2, &[]));
    bytes
}

fn test_canvas(width: f64, height: f64) -> Canvas {
    Canvas {
        width,
        height,
        preamble: Preamble { tx: 0.0, ty: 0.0 },
        degenerate_y_repair: false,
        alias_namespace: false,
        scale: 1,
    }
}

fn draw_item(body: DrawBody) -> Item {
    Item::Draw(Draw {
        paint: PathPaint::default(),
        arrangement: Arrangement::RegionFillFirst,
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

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn the_full_fixture_projects_to_the_expected_drawing() {
    let bytes = full_fixture_bytes();
    let document = Document::parse(&bytes).expect("fixture frames");
    let projection = project(&document);
    assert!(
        projection.is_faithful(),
        "unexpected losses: {}",
        projection.losses
    );
    let drawing = projection.drawing;
    assert_eq!(drawing.canvas.width, 200.0);
    assert_eq!(drawing.canvas.height, 100.0);
    assert_eq!(drawing.canvas.preamble, Preamble { tx: 0.0, ty: 0.0 });
    assert_eq!(drawing.canvas.scale, 1);
    assert_eq!(drawing.items.len(), 10);

    // 1. POLYLINE: y-up VDC maps to y-down output.
    let Item::Draw(first) = &drawing.items[0] else {
        panic!("first item is a draw");
    };
    assert_eq!(
        first.arrangement,
        Arrangement::ContourOpen {
            leading_fill_space: false
        }
    );
    assert!(first.paint.fill.is_none());
    assert_eq!(
        first.paint.stroke,
        Some(Stroke::Solid {
            color: Color::new(255, 0, 0),
            width: Width::Scaled(3.0),
            dash: None,
            cap: None,
            join: None,
        })
    );
    let DrawBody::Path(path) = &first.body else {
        panic!("polyline is a path");
    };
    assert_eq!(path.geometry.join, CoordJoin::Tuple);
    assert_eq!(path.geometry.segments.len(), 3);
    assert!(matches!(
        path.geometry.segments[0],
        eikogram::Segment::MoveTo { x: 10.0, y: 90.0 }
    ));
    assert!(matches!(
        path.geometry.segments[2],
        eikogram::Segment::LineTo { x: 50.0, y: 60.0 }
    ));
    assert_eq!(path.program, Some(eikogram::PathProgram::Polyline));

    // 2. POLYGON: fill and edge paint both carried.
    let Item::Draw(second) = &drawing.items[1] else {
        panic!("second item is a draw");
    };
    assert_eq!(second.paint.fill, Some(Fill::solid(Color::new(0, 255, 0))));
    assert_eq!(
        second.paint.stroke,
        Some(Stroke::Solid {
            color: Color::new(0, 0, 255),
            width: Width::Scaled(2.0),
            dash: None,
            cap: None,
            join: None,
        })
    );
    let DrawBody::Path(polygon) = &second.body else {
        panic!("polygon is a path");
    };
    assert_eq!(polygon.program, Some(eikogram::PathProgram::Polygon));
    assert!(matches!(
        polygon.geometry.segments.last(),
        Some(eikogram::Segment::Close)
    ));

    // 3. RECTANGLE: VDC (100,20)-(160,70) -> output x=100 y=30 60x50.
    let Item::Draw(rect) = &drawing.items[2] else {
        panic!("rectangle is a draw");
    };
    assert_eq!(
        rect.body,
        DrawBody::Shape(ShapeDraw {
            kind: ShapeKind::Rect {
                x: 100.0,
                y: 30.0,
                width: 60.0,
                height: 50.0
            }
        })
    );

    // 4. CIRCLE -> ellipse with equal radii; 5. ELLIPSE -> 20x10.
    let Item::Draw(circle_draw) = &drawing.items[3] else {
        panic!("circle is a draw");
    };
    let DrawBody::Shape(circle) = &circle_draw.body else {
        panic!("circle is a shape");
    };
    assert_eq!(
        circle.kind,
        ShapeKind::Ellipse {
            cx: 100.0,
            cy: 50.0,
            rx: 10.0,
            ry: 10.0
        }
    );
    let Item::Draw(ellipse_draw) = &drawing.items[4] else {
        panic!("ellipse is a draw");
    };
    let DrawBody::Shape(ellipse) = &ellipse_draw.body else {
        panic!("ellipse is a shape");
    };
    assert_eq!(
        ellipse.kind,
        ShapeKind::Ellipse {
            cx: 150.0,
            cy: 50.0,
            rx: 20.0,
            ry: 10.0
        }
    );

    // 6. TEXT: position, height, face, anchor, baseline, content.
    let Item::Draw(text_draw) = &drawing.items[5] else {
        panic!("text is a draw");
    };
    let DrawBody::Text(text) = &text_draw.body else {
        panic!("text is a text draw");
    };
    assert_eq!(
        *text,
        TextDraw {
            x: 10.0,
            y: 10.0,
            font_height: 12.0,
            face: Some("Helvetica".to_string()),
            color: Color::new(0, 0, 0),
            rotation: None,
            italic: false,
            underline: false,
            strikeout: false,
            weight: 0,
            anchor: TextAnchor::Start,
            baseline: BaselineMode::AtY,
            content: "hi".to_string(),
            native: None,
            font_continuation: false,
            device_run: None,
        }
    );

    // 7. CLIP RECTANGLE: VDC (5,5)-(50,50) -> output rect top 50 bottom 95.
    assert_eq!(
        drawing.items[6],
        Item::ClipRectangle(DeviceRect {
            left: 5,
            top: 50,
            right: 50,
            bottom: 95
        })
    );
    // 8-10. State push/pop bracket a restored state.
    assert_eq!(drawing.items[7], Item::StatePush);
    assert_eq!(drawing.items[8], Item::StatePop);
    let Item::Draw(after_restore) = &drawing.items[9] else {
        panic!("last item is a draw");
    };
    assert_eq!(
        after_restore.paint.stroke,
        Some(Stroke::Solid {
            color: Color::new(255, 0, 0),
            width: Width::Scaled(3.0),
            dash: None,
            cap: None,
            join: None,
        })
    );

    let via_trait = document.to_drawing().expect("faithful trait projection");
    assert_eq!(via_trait, drawing);
    assert_eq!(
        document_to_drawing(&document).expect("faithful direct projection"),
        drawing
    );
}

#[test]
fn the_full_fixture_round_trips_through_from_drawing() {
    let bytes = full_fixture_bytes();
    let document = Document::parse(&bytes).expect("fixture frames");
    let drawing = document.to_drawing().expect("project drawing");
    let lowered = Document::from_drawing(&drawing).expect("lower drawing");
    let emitted = lowered.to_bytes().to_vec();
    let reparsed = Document::parse(&emitted).expect("lowered stream frames");
    assert_eq!(reparsed.to_bytes(), emitted.as_slice());
    let redrawn = reparsed.to_drawing().expect("reproject lowered stream");
    assert_eq!(redrawn, drawing);
}

#[test]
fn an_empty_drawing_lowers_to_a_faithful_cgm_picture() {
    let drawing = Drawing::new(test_canvas(32.0, 24.0));
    let document = Document::from_drawing(&drawing).expect("empty drawing lowers");
    let reparsed = Document::parse(document.to_bytes()).expect("emitted stream frames");
    let redrawn = reparsed.to_drawing().expect("reproject");
    assert_eq!(redrawn, drawing);
}

#[test]
fn real_vdc_fractional_geometry_round_trips() {
    // VDC TYPE real; the extent and the body values use fixed 16.16
    // (the default VDC real precision after the VDC TYPE descriptor).
    let bytes = cat(&[
        short(0, 1, &string("real")),
        short(1, 1, &i16s(&[1])),
        short(1, 3, &i16s(&[1])), // VDC TYPE real
        short(0, 3, &string("P")),
        short(2, 2, &i16s(&[1])), // COLOUR SELECTION MODE direct
        short(
            2,
            6,
            &cat(&[
                fixed16_16(0.0),
                fixed16_16(0.0),
                fixed16_16(10.5),
                fixed16_16(4.25),
            ]),
        ),
        short(2, 3, &i16s(&[0])),
        short(2, 5, &i16s(&[0])),
        short(0, 4, &[]),
        short(5, 4, &rgb(10, 20, 30)),
        short(5, 3, &fixed16_16(1.5)), // absolute width as real VDC
        short(
            4,
            1,
            &cat(&[
                fixed16_16(1.5),
                fixed16_16(1.5),
                fixed16_16(8.25),
                fixed16_16(2.5),
            ]),
        ),
        short(0, 5, &[]),
        short(0, 2, &[]),
    ]);
    let document = Document::parse(&bytes).expect("real fixture frames");
    let drawing = document.to_drawing().expect("real project");
    assert_eq!(drawing.canvas.width, 10.5);
    assert_eq!(drawing.canvas.height, 4.25);
    let Item::Draw(draw) = &drawing.items[0] else {
        panic!("polyline draw");
    };
    assert_eq!(
        draw.paint.stroke,
        Some(Stroke::Solid {
            color: Color::new(10, 20, 30),
            width: Width::Scaled(1.5),
            dash: None,
            cap: None,
            join: None,
        })
    );
    let DrawBody::Path(path) = &draw.body else {
        panic!("path");
    };
    assert!(matches!(
        path.geometry.segments[0],
        eikogram::Segment::MoveTo { x: 1.5, y: 2.75 }
    ));
    assert!(matches!(
        path.geometry.segments[1],
        eikogram::Segment::LineTo { x: 8.25, y: 1.75 }
    ));

    let lowered = Document::from_drawing(&drawing).expect("lower real drawing");
    let reparsed = Document::parse(lowered.to_bytes()).expect("reparse");
    let redrawn = reparsed.to_drawing().expect("redraw");
    assert_eq!(redrawn, drawing);
}

#[test]
fn lossy_cgm_content_is_reported_loudly() {
    let gdp = minimal_bytes_with(&[short(4, 10, &cat(&[point(1, 2)]))]);
    let document = Document::parse(&gdp).expect("frames");
    let loss = document
        .to_drawing()
        .expect_err("GENERALIZED DRAWING PRIMITIVE is unsupported");
    assert!(
        loss.entries()
            .iter()
            .any(|entry| entry.code == "cgm-unsupported-element"
                && entry.detail.contains("GENERALIZED DRAWING PRIMITIVE")),
        "{loss}"
    );
    let partial = project(&document);
    assert!(!partial.is_faithful());
    assert!(partial.drawing.items.is_empty());
}

#[test]
fn indexed_colours_used_by_a_primitive_are_a_loss() {
    // Default colour selection mode is indexed; LINE COLOUR carries one
    // octet colour index.
    let indexed_polyline = minimal_bytes_with(&[
        short(0, 3, &string("P")),
        short(0, 4, &[]),
        short(5, 4, &[5]),
        short(4, 1, &cat(&[point(1, 2), point(3, 4)])),
        short(0, 5, &[]),
    ]);
    let document = Document::parse(&indexed_polyline).expect("frames");
    let loss = document.to_drawing().expect_err("indexed colour is a loss");
    assert!(
        loss.entries()
            .iter()
            .any(|entry| entry.code == "cgm-indexed-colour"
                && entry.detail.contains("LINE COLOUR")),
        "{loss}"
    );
}

#[test]
fn unknown_and_malformed_elements_are_reported() {
    let unknown = minimal_bytes_with(&[short(7, 99, &[1, 2])]);
    let document = Document::parse(&unknown).expect("frames");
    let loss = document.to_drawing().expect_err("unknown element");
    assert_eq!(loss.entries()[0].code, "cgm-unknown-element");

    // A POLYLINE whose parameter list is one octet cannot hold a point.
    let malformed = minimal_bytes_with(&[short(4, 1, &[0x00])]);
    let document = Document::parse(&malformed).expect("frames");
    let loss = document.to_drawing().expect_err("malformed parameters");
    assert_eq!(loss.entries()[0].code, "cgm-decode");
    assert!(loss.entries()[0].detail.contains("POLYLINE"));

    let gdp = minimal_bytes_with(&[short(4, 10, &[0x00, 0x00])]);
    let document = Document::parse(&gdp).expect("frames");
    let loss = document
        .to_drawing()
        .expect_err("generalized drawing primitive is unsupported");
    assert!(
        loss.entries()
            .iter()
            .any(|entry| entry.code == "cgm-unsupported-element"
                && entry.detail.contains("GENERALIZED DRAWING PRIMITIVE")),
        "{loss}"
    );
}

#[test]
fn from_drawing_refuses_what_cgm_cannot_express() {
    let rounded = Drawing {
        canvas: test_canvas(10.0, 10.0),
        items: vec![draw_item(DrawBody::Shape(ShapeDraw {
            kind: ShapeKind::RoundedRect {
                x: 1.0,
                y: 1.0,
                width: 4.0,
                height: 4.0,
                rx: 1.0,
                ry: 1.0,
            },
        }))],
    };
    let loss = Document::from_drawing(&rounded).expect_err("rounded rect refused");
    assert!(
        loss.entries()
            .iter()
            .any(|entry| entry.code == "cgm-lower-shape"),
        "{loss}"
    );

    let defined_clip = Drawing {
        canvas: test_canvas(10.0, 10.0),
        items: vec![Item::DefineClip(eikogram::ClipDef {
            id: 1,
            shape: eikogram::ClipShape::Bounds(eikogram::PathGeometry {
                segments: Vec::new(),
                join: CoordJoin::Tuple,
            }),
        })],
    };
    let loss = Document::from_drawing(&defined_clip).expect_err("clip def refused");
    assert!(
        loss.entries()
            .iter()
            .any(|entry| entry.code == "cgm-lower-clip"),
        "{loss}"
    );

    let mut transform = eikogram::Matrix::identity();
    transform.dx = 5.0;
    let grouped = Drawing {
        canvas: test_canvas(10.0, 10.0),
        items: vec![Item::GroupOpen { transform }],
    };
    let loss = Document::from_drawing(&grouped).expect_err("transform refused");
    assert!(
        loss.entries()
            .iter()
            .any(|entry| entry.code == "cgm-lower-transform"),
        "{loss}"
    );
}

#[test]
fn long_text_round_trips_through_long_form_elements() {
    let content = "A".repeat(300);
    let text = TextDraw {
        x: 5.0,
        y: 6.0,
        font_height: 10.0,
        face: None,
        color: Color::new(1, 2, 3),
        rotation: None,
        italic: false,
        underline: false,
        strikeout: false,
        weight: 0,
        anchor: TextAnchor::Start,
        baseline: BaselineMode::AtY,
        content: content.clone(),
        native: None,
        font_continuation: false,
        device_run: None,
    };
    let drawing = Drawing {
        canvas: test_canvas(100.0, 100.0),
        items: vec![draw_item(DrawBody::Text(text))],
    };
    let document = Document::from_drawing(&drawing).expect("long text lowers");
    let bytes = document.to_bytes().to_vec();
    let parsed = Document::parse(&bytes).expect("long-form stream frames");
    assert!(
        parsed.elements().iter().any(|element| element.long_form),
        "a 300-byte text element must use the long form"
    );
    let redrawn = parsed.to_drawing().expect("long text reprojects");
    assert_eq!(redrawn, drawing);
    let Item::Draw(text_draw) = &redrawn.items[0] else {
        panic!("text item");
    };
    let DrawBody::Text(round_text) = &text_draw.body else {
        panic!("text body");
    };
    assert_eq!(round_text.content, content);
}

#[test]
fn from_drawing_refuses_text_cgm_cannot_carry() {
    let text = TextDraw {
        x: 1.0,
        y: 2.0,
        font_height: 10.0,
        face: None,
        color: Color::black(),
        rotation: None,
        italic: true,
        underline: false,
        strikeout: false,
        weight: 0,
        anchor: TextAnchor::Start,
        baseline: BaselineMode::AtY,
        content: "x".to_string(),
        native: None,
        font_continuation: false,
        device_run: None,
    };
    let drawing = Drawing {
        canvas: test_canvas(20.0, 20.0),
        items: vec![draw_item(DrawBody::Text(text))],
    };
    let loss = Document::from_drawing(&drawing).expect_err("italic refused");
    assert!(
        loss.entries()
            .iter()
            .any(|entry| entry.code == "cgm-lower-text"),
        "{loss}"
    );
}

#[test]
#[allow(clippy::vec_init_then_push)]
fn path_families_round_trip_through_the_projection() {
    // Disjoint polyline, polygon set, circular arcs (3-point and centre),
    // elliptical arc, and rotated text: all one picture.
    let mut elements: Vec<Vec<u8>> = Vec::new();
    elements.push(short(2, 3, &i16s(&[0]))); // line width mode absolute
    elements.push(short(2, 5, &i16s(&[0]))); // edge width mode absolute
    elements.push(short(0, 4, &[])); // BEGIN PICTURE BODY
    elements.push(short(5, 4, &rgb(20, 30, 40)));
    elements.push(short(5, 3, &i16s(&[2])));
    // Disjoint polyline: two separate segments.
    elements.push(short(
        4,
        2,
        &cat(&[point(10, 10), point(30, 10), point(10, 20), point(30, 20)]),
    ));
    // Polygon set: one visible triangle closed with a visible edge.
    elements.push(short(5, 22, &i16s(&[1])));
    elements.push(short(5, 23, &rgb(0, 128, 0)));
    elements.push(short(5, 30, &i16s(&[1])));
    elements.push(short(5, 29, &rgb(0, 0, 128)));
    elements.push(short(5, 28, &i16s(&[1])));
    elements.push(short(
        4,
        8,
        &cat(&[
            point(10, 10),
            i16s(&[1]),
            point(30, 10),
            i16s(&[1]),
            point(20, 30),
            i16s(&[3]),
        ]),
    ));
    // Circular arc 3 point (open): start (60,50), mid (50,60), end (40,50).
    elements.push(short(5, 4, &rgb(90, 10, 10)));
    elements.push(short(
        4,
        13,
        &cat(&[point(60, 50), point(50, 60), point(40, 50)]),
    ));
    // Circular arc centre close pie.
    elements.push(short(5, 22, &i16s(&[1])));
    elements.push(short(5, 23, &rgb(200, 200, 0)));
    elements.push(short(5, 30, &i16s(&[1])));
    elements.push(short(
        4,
        16,
        &cat(&[point(50, 50), i16s(&[1, 0, 0, 1]), i16s(&[10]), i16s(&[0])]),
    ));
    // Elliptical arc open: centre (50,50), conjugate endpoints (70,50),(50,60),
    // start ray (1,0), end ray (0,1).
    elements.push(short(5, 4, &rgb(10, 90, 10)));
    elements.push(short(
        4,
        18,
        &cat(&[
            point(50, 50),
            point(70, 50),
            point(50, 60),
            i16s(&[1, 0, 0, 1]),
        ]),
    ));
    // Rotated text (base vector (0,1) = 90 degrees counterclockwise in y-up).
    elements.push(short(5, 14, &rgb(0, 0, 0)));
    elements.push(short(5, 15, &i16s(&[8])));
    elements.push(short(5, 16, &i16s(&[1, 0, 0, 1])));
    elements.push(short(
        5,
        18,
        &cat(&[i16s(&[2, 3]), fixed16_16(0.0), fixed16_16(0.0)]),
    ));
    elements.push(short(5, 17, &i16s(&[0])));
    elements.push(short(
        4,
        4,
        &cat(&[point(50, 80), i16s(&[1]), string("turn")]),
    ));
    elements.push(short(0, 5, &[]));

    let mut bytes = cat(&[
        short(0, 1, &string("t")),
        short(1, 1, &i16s(&[1])),
        short(0, 3, &string("P")),
        short(2, 2, &i16s(&[1])),
        short(2, 6, &extent(0, 0, 100, 100)),
    ]);
    for element in &elements {
        bytes.extend_from_slice(element);
    }
    bytes.extend_from_slice(&short(0, 2, &[]));

    let document = Document::parse(&bytes).expect("path fixture frames");
    let projection = project(&document);
    assert!(
        projection.is_faithful(),
        "unexpected losses: {}",
        projection.losses
    );
    let drawing = projection.drawing;
    assert_eq!(drawing.canvas.width, 100.0);
    assert_eq!(drawing.canvas.height, 100.0);

    // Disjoint polyline path.
    let Item::Draw(disjoint) = &drawing.items[0] else {
        panic!("disjoint polyline");
    };
    assert_eq!(
        disjoint.arrangement,
        Arrangement::ContourOpen {
            leading_fill_space: false
        }
    );
    let DrawBody::Path(disjoint_path) = &disjoint.body else {
        panic!("disjoint path");
    };
    assert_eq!(
        disjoint_path.program,
        Some(eikogram::PathProgram::MultiContour { closed: false })
    );
    assert!(matches!(
        disjoint_path.geometry.segments[0],
        eikogram::Segment::MoveTo { x: 10.0, y: 90.0 }
    ));
    assert!(matches!(
        disjoint_path.geometry.segments[1],
        eikogram::Segment::LineTo { x: 30.0, y: 90.0 }
    ));
    assert!(matches!(
        disjoint_path.geometry.segments[2],
        eikogram::Segment::MoveTo { x: 10.0, y: 80.0 }
    ));

    // Polygon set polygon.
    let Item::Draw(polygon_set) = &drawing.items[1] else {
        panic!("polygon set");
    };
    let DrawBody::Path(polygon_path) = &polygon_set.body else {
        panic!("polygon set path");
    };
    assert_eq!(polygon_path.program, Some(eikogram::PathProgram::Polygon));

    // Circular 3-point arc: sweep is false in the y-down output space.
    let Item::Draw(arc3_draw) = &drawing.items[2] else {
        panic!("arc 3");
    };
    let DrawBody::Path(arc3) = &arc3_draw.body else {
        panic!("arc 3 path");
    };
    assert!(matches!(
        arc3.geometry.segments[0],
        eikogram::Segment::MoveTo { x: 60.0, y: 50.0 }
    ));
    match arc3.geometry.segments[1] {
        eikogram::Segment::ArcTo {
            rx,
            ry,
            rotation,
            large,
            sweep,
            x,
            y,
        } => {
            assert!((rx - 10.0).abs() < 1e-9, "rx {rx}");
            assert!((ry - 10.0).abs() < 1e-9, "ry {ry}");
            assert_eq!(rotation, 0.0);
            assert!(!large);
            assert!(!sweep);
            assert!((x - 40.0).abs() < 1e-9);
            assert!((y - 50.0).abs() < 1e-9);
        }
        ref other => panic!("expected arc, got {other:?}"),
    }

    // Closed pie arc carries the centre line and Close.
    let Item::Draw(pie_draw) = &drawing.items[3] else {
        panic!("arc centre close");
    };
    let DrawBody::Path(pie) = &pie_draw.body else {
        panic!("pie path");
    };
    assert!(matches!(
        pie.geometry.segments.last(),
        Some(eikogram::Segment::Close)
    ));
    assert!(matches!(
        pie.geometry.segments[pie.geometry.segments.len() - 2],
        eikogram::Segment::LineTo { .. }
    ));

    // Elliptical arc carries rx 20, ry 10.
    let Item::Draw(ellipse_arc_draw) = &drawing.items[4] else {
        panic!("elliptical arc");
    };
    let DrawBody::Path(ellipse_arc) = &ellipse_arc_draw.body else {
        panic!("elliptical arc path");
    };
    match ellipse_arc.geometry.segments[1] {
        eikogram::Segment::ArcTo {
            rx,
            ry,
            rotation,
            sweep,
            ..
        } => {
            assert!((rx - 20.0).abs() < 1e-9, "rx {rx}");
            assert!((ry - 10.0).abs() < 1e-9, "ry {ry}");
            assert!((rotation - 0.0).abs() < 1e-9);
            assert!(!sweep);
        }
        ref other => panic!("expected elliptical arc, got {other:?}"),
    }

    // Rotated text: base vector (0,1) maps to -90 degrees in output space.
    let Item::Draw(text_draw) = &drawing.items[5] else {
        panic!("text");
    };
    let DrawBody::Text(text) = &text_draw.body else {
        panic!("text body");
    };
    assert_eq!(text.rotation, Some(-90));
    assert_eq!(text.anchor, TextAnchor::Middle);
    assert_eq!(text.baseline, BaselineMode::Raised);

    // The lowered stream projects back to the same drawing. Arcs compare
    // approximately at the f64 level, so retry the whole drawing path with
    // the structural comparison on the remaining items.
    let lowered = Document::from_drawing(&drawing).expect("lower path family drawing");
    let reparsed = Document::parse(lowered.to_bytes()).expect("reparse path stream");
    let redrawn = reparsed.to_drawing().expect("reproject path stream");
    assert_eq!(redrawn.canvas, drawing.canvas);
    assert_eq!(redrawn.items.len(), drawing.items.len());
    for (original, round) in drawing.items.iter().zip(&redrawn.items) {
        match original {
            Item::Draw(original_draw) if matches!(original_draw.body, DrawBody::Path(_)) => {
                let Item::Draw(round_draw) = round else {
                    panic!("draw item expected");
                };
                match (&original_draw.body, &round_draw.body) {
                    (DrawBody::Path(a), DrawBody::Path(b)) => {
                        assert_eq!(a.program, b.program);
                        assert_eq!(a.geometry.segments.len(), b.geometry.segments.len());
                        assert_eq!(a.geometry.join, b.geometry.join);
                        for (sa, sb) in a.geometry.segments.iter().zip(&b.geometry.segments) {
                            assert_segment_approx(sa, sb);
                        }
                        assert_eq!(original_draw.paint, round_draw.paint);
                        assert_eq!(original_draw.arrangement, round_draw.arrangement);
                    }
                    (a, b) => panic!("body mismatch {a:?} vs {b:?}"),
                }
            }
            other => assert_eq!(other, round),
        }
    }
}

fn assert_segment_approx(a: &eikogram::Segment, b: &eikogram::Segment) {
    match (a, b) {
        (
            eikogram::Segment::MoveTo { x: ax, y: ay },
            eikogram::Segment::MoveTo { x: bx, y: by },
        )
        | (
            eikogram::Segment::LineTo { x: ax, y: ay },
            eikogram::Segment::LineTo { x: bx, y: by },
        ) => {
            assert!((ax - bx).abs() < 1e-6, "{ax} vs {bx}");
            assert!((ay - by).abs() < 1e-6, "{ay} vs {by}");
        }
        (
            eikogram::Segment::ArcTo {
                rx: arx,
                ry: ary,
                rotation: arot,
                large: al,
                sweep: asw,
                x: ax,
                y: ay,
            },
            eikogram::Segment::ArcTo {
                rx: brx,
                ry: bry,
                rotation: brot,
                large: bl,
                sweep: bsw,
                x: bx,
                y: by,
            },
        ) => {
            assert!((arx - brx).abs() < 1e-6, "{arx} vs {brx}");
            assert!((ary - bry).abs() < 1e-6, "{ary} vs {bry}");
            assert!((arot - brot).abs() < 1e-6, "{arot} vs {brot}");
            assert_eq!((al, asw), (bl, bsw));
            assert!((ax - bx).abs() < 1e-6, "{ax} vs {bx}");
            assert!((ay - by).abs() < 1e-6, "{ay} vs {by}");
        }
        (eikogram::Segment::Close, eikogram::Segment::Close) => {}
        (a, b) => panic!("segment mismatch {a:?} vs {b:?}"),
    }
}

// ---------------------------------------------------------------------------
// cgm-testsuite round-trip parity.
// ---------------------------------------------------------------------------

fn suite_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CGM_TESTSUITE") {
        return Some(PathBuf::from(path));
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find_map(|dir| {
            let candidate = dir.join("cgm-testsuite");
            (candidate
                .join("expectations")
                .join("manifest.json")
                .exists())
            .then_some(candidate)
        })
}

#[test]
fn the_shared_corpus_round_trips_through_the_projection() {
    let Some(suite) = suite_dir() else {
        eprintln!("skipping: no cgm-testsuite checkout next to this repo");
        return;
    };
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(suite.join("expectations").join("manifest.json"))
            .expect("manifest is readable"),
    )
    .expect("manifest is valid JSON");
    let corpus = suite.join("corpus");

    let mut checked = 0;
    for fixture in fs::read_dir(corpus.join("synthetic")).expect("synthetic directory is readable")
    {
        let path = fixture.expect("fixture is readable").path();
        let relative = format!(
            "synthetic/{}",
            path.file_name().expect("fixture name").to_string_lossy()
        );
        let bytes = fs::read(&path).expect("fixture is readable");
        let entry = &manifest["fixtures"][&relative];
        let status = entry["status"].as_str().expect("manifest status");
        let parsed = Document::parse(&bytes);
        if status == "error" {
            assert!(parsed.is_err(), "{relative}: expected a typed rejection");
            continue;
        }
        let document = parsed.unwrap_or_else(|error| panic!("{relative}: {error}"));
        let projection = project(&document);
        assert!(
            projection.is_faithful(),
            "{relative}: unexpected losses: {}",
            projection.losses
        );
        let drawing = document
            .to_drawing()
            .unwrap_or_else(|loss| panic!("{relative}: {loss}"));
        let lowered = Document::from_drawing(&drawing)
            .unwrap_or_else(|loss| panic!("{relative}: lower {loss}"));
        let emitted = lowered.to_bytes().to_vec();
        let reparsed =
            Document::parse(&emitted).unwrap_or_else(|error| panic!("{relative}: reparse {error}"));
        let redrawn = reparsed
            .to_drawing()
            .unwrap_or_else(|loss| panic!("{relative}: reproject {loss}"));
        assert_eq!(redrawn, drawing, "{relative}: drawing parity");
        checked += 1;

        if relative == "synthetic/minimal-picture.cgm" {
            assert_eq!(drawing.canvas.width, 100.0);
            assert_eq!(drawing.canvas.height, 300.0);
            assert_eq!(
                drawing.items,
                vec![Item::ClipRectangle(DeviceRect {
                    left: 0,
                    top: 0,
                    right: 100,
                    bottom: 300
                })]
            );
        }
    }
    assert!(
        checked >= 4,
        "the corpus unexpectedly shrank: only {checked} valid fixtures"
    );
}

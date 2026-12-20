//! WebCGM 2.1 profile validation tests over synthetic binary metafiles.

use claricle_cgm::webcgm::{validate, DiagnosticCode};
use claricle_cgm::Document;

fn short(class: u8, id: u8, params: &[u8]) -> Vec<u8> {
    if params.len() > 30 {
        let header = ((u16::from(class)) << 12) | ((u16::from(id) & 0x7F) << 5) | 31u16;
        let mut out = header.to_be_bytes().to_vec();
        let chunks: Vec<&[u8]> = params.chunks(0x7FFF).collect();
        for (index, chunk) in chunks.iter().enumerate() {
            let mut word = chunk.len() as u16 & 0x7FFF;
            if index + 1 < chunks.len() {
                word |= 0x8000;
            }
            out.extend_from_slice(&word.to_be_bytes());
            out.extend_from_slice(chunk);
            if chunk.len() % 2 == 1 {
                out.push(0);
            }
        }
        return out;
    }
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

fn prefix() -> Vec<u8> {
    cat(&[
        short(0, 1, &string("webcgm")),
        short(1, 1, &i16s(&[1])),
        short(
            1,
            2,
            &string("ProfileId:WebCGM ProfileEd:2.1 ColourClass:colour"),
        ),
        short(1, 15, &string("DRAWINGPLUS")),
        short(1, 12, &i16s(&[1])),
        short(0, 3, &string("P")),
        short(2, 1, &cat(&[i16s(&[1]), fixed16_16(1.0)])),
        short(2, 6, &i16s(&[0, 0, 100, 100])),
        short(0, 4, &[]),
    ])
}

fn suffix() -> Vec<u8> {
    cat(&[short(0, 5, &[]), short(0, 2, &[])])
}

fn valid_bytes() -> Vec<u8> {
    cat(&[
        prefix(),
        short(2, 2, &i16s(&[1])),
        short(5, 4, &rgb(255, 0, 0)),
        short(4, 1, &i16s(&[1, 1, 10, 10])),
        suffix(),
    ])
}

fn check(bytes: &[u8], code: DiagnosticCode) {
    let document = Document::parse(bytes).expect("fixture frames");
    let report = validate(&document);
    assert!(report.has_code(code), "expected {code:?}, got: {report}");
}

#[test]
fn a_conforming_webcgm_metafile_has_no_diagnostics() {
    let document = Document::parse(&valid_bytes()).expect("frames");
    let report = validate(&document);
    assert!(report.is_valid(), "{report}");
    assert!(report.is_empty(), "{report}");
}

#[test]
fn clear_text_is_not_a_conforming_webcgm_encoding() {
    let document = Document::parse(&valid_bytes()).expect("frames");
    let text = document.to_cleartext().expect("to clear text");
    let clear = Document::parse_cleartext(&text).expect("clear text parses");
    let report = validate(&clear);
    assert!(
        report.has_code(DiagnosticCode::NonBinaryEncoding),
        "{report}"
    );
    assert!(
        report
            .diagnostics()
            .iter()
            .all(|d| d.code == DiagnosticCode::NonBinaryEncoding),
        "unexpected extra diagnostics: {report}"
    );
}

#[test]
fn required_elements_are_enforced() {
    let minimal = cat(&[short(0, 1, &string("m")), short(0, 2, &[])]);
    let document = Document::parse(&minimal).unwrap();
    let report = validate(&document);
    for code in [
        DiagnosticCode::MissingMetafileVersion,
        DiagnosticCode::MissingMetafileDescription,
        DiagnosticCode::MissingMetafileElementList,
        DiagnosticCode::MissingCharacterCodingAnnouncer,
        DiagnosticCode::MissingScalingMode,
        DiagnosticCode::MissingBeginPicture,
        DiagnosticCode::MissingBeginPictureBody,
        DiagnosticCode::MissingEndPicture,
    ] {
        assert!(report.has_code(code), "missing {code:?}: {report}");
    }

    let no_begin = cat(&[
        short(1, 1, &i16s(&[1])),
        short(
            1,
            2,
            &string("ProfileId:WebCGM ProfileEd:2.1 ColourClass:colour"),
        ),
        short(1, 15, &string("DRAWINGPLUS")),
        short(1, 12, &i16s(&[1])),
        short(0, 3, &string("P")),
        short(2, 1, &cat(&[i16s(&[1]), fixed16_16(1.0)])),
        short(0, 4, &[]),
        short(0, 5, &[]),
        short(0, 2, &[]),
    ]);
    check(&no_begin, DiagnosticCode::MissingBeginMetafile);
}

#[test]
fn metafile_description_keywords_are_checked() {
    let bytes = cat(&[
        short(0, 1, &string("webcgm")),
        short(1, 1, &i16s(&[1])),
        short(
            1,
            2,
            &string("ProfileId:Other ProfileEd:2.0 ColourClass:greyscale"),
        ),
        short(1, 15, &string("DRAWINGPLUS")),
        short(1, 12, &i16s(&[1])),
        short(0, 3, &string("P")),
        short(2, 1, &cat(&[i16s(&[1]), fixed16_16(1.0)])),
        short(0, 4, &[]),
        short(0, 5, &[]),
        short(0, 2, &[]),
    ]);
    let document = Document::parse(&bytes).unwrap();
    let report = validate(&document);
    assert!(
        report.has_code(DiagnosticCode::MissingProfileId),
        "{report}"
    );
    assert!(
        report.has_code(DiagnosticCode::MissingProfileEdition),
        "{report}"
    );
    assert!(
        report.has_code(DiagnosticCode::MissingColourClass),
        "{report}"
    );
}

#[test]
fn version_restrictions_are_enforced() {
    let bytes = cat(&[
        short(0, 1, &string("webcgm")),
        short(1, 1, &i16s(&[5])),
        short(
            1,
            2,
            &string("ProfileId:WebCGM ProfileEd:2.1 ColourClass:colour"),
        ),
        short(1, 15, &string("DRAWINGPLUS")),
        short(1, 12, &i16s(&[1])),
        short(0, 3, &string("P")),
        short(2, 1, &cat(&[i16s(&[1]), fixed16_16(1.0)])),
        short(0, 4, &[]),
        short(0, 8, &[]),
        short(0, 9, &[]),
        short(0, 5, &[]),
        short(0, 2, &[]),
    ]);
    check(&bytes, DiagnosticCode::UnsupportedMetafileVersion);

    let bytes = cat(&[
        short(0, 1, &string("webcgm")),
        short(1, 1, &i16s(&[1])),
        short(
            1,
            2,
            &string("ProfileId:WebCGM ProfileEd:2.1 ColourClass:colour"),
        ),
        short(1, 15, &string("DRAWINGPLUS")),
        short(1, 12, &i16s(&[1])),
        short(0, 3, &string("P")),
        short(2, 1, &cat(&[i16s(&[1]), fixed16_16(1.0)])),
        short(0, 4, &[]),
        short(0, 8, &[]),
        short(0, 9, &[]),
        short(0, 5, &[]),
        short(0, 2, &[]),
    ]);
    check(&bytes, DiagnosticCode::ElementRequiresVersion);
}

#[test]
fn prohibited_elements_are_reported() {
    let mut bytes = prefix();
    bytes.extend(short(4, 4, &cat(&[i16s(&[0, 0, 1]), string("hi")]))); // TEXT
    bytes.extend(short(4, 10, &i16s(&[1, 0, 0]))); // GDP
    bytes.extend(short(2, 8, &i16s(&[0, 0, 1, 1]))); // DEVICE VIEWPORT
    bytes.extend(short(5, 1, &i16s(&[1]))); // LINE BUNDLE INDEX
    bytes.extend(short(7, 1, &i16s(&[1]))); // MESSAGE
    bytes.extend(suffix());
    let document = Document::parse(&bytes).unwrap();
    let report = validate(&document);
    let count = report
        .diagnostics()
        .iter()
        .filter(|d| d.code == DiagnosticCode::ProhibitedElement)
        .count();
    assert_eq!(count, 5, "{report}");
    assert!(report.has_code(DiagnosticCode::MissingFontList), "{report}");
    assert!(
        report.has_code(DiagnosticCode::MissingCharacterSetList),
        "{report}"
    );
}

#[test]
fn picture_structure_and_single_picture_are_enforced() {
    let mut bytes = valid_bytes();
    // Insert a second picture before END METAFILE.
    let extra = cat(&[
        short(0, 3, &string("P2")),
        short(0, 4, &[]),
        short(0, 5, &[]),
    ]);
    bytes.pop();
    bytes.pop(); // drop END METAFILE
    bytes.extend(extra);
    bytes.extend(short(0, 2, &[]));
    check(&bytes, DiagnosticCode::MultiplePictures);

    let mut bytes = prefix();
    bytes.extend(short(4, 1, &i16s(&[1, 1, 10, 10])));
    bytes.extend(short(0, 5, &[]));
    bytes.extend(short(4, 1, &i16s(&[1, 1, 10, 10])));
    bytes.extend(short(0, 2, &[]));
    check(&bytes, DiagnosticCode::PictureStructure);
}

#[test]
fn scaling_mode_and_character_coding_are_checked() {
    let bytes = cat(&[
        short(0, 1, &string("webcgm")),
        short(1, 1, &i16s(&[1])),
        short(
            1,
            2,
            &string("ProfileId:WebCGM ProfileEd:2.1 ColourClass:colour"),
        ),
        short(1, 15, &string("DRAWINGPLUS")),
        short(1, 12, &i16s(&[0])),
        short(0, 3, &string("P")),
        short(2, 1, &cat(&[i16s(&[0]), fixed16_16(1.0)])),
        short(0, 4, &[]),
        short(0, 5, &[]),
        short(0, 2, &[]),
    ]);
    check(&bytes, DiagnosticCode::InvalidCharacterCodingAnnouncer);
    let document = Document::parse(&bytes).unwrap();
    let report = validate(&document);
    assert!(
        report.has_code(DiagnosticCode::InvalidScalingMode),
        "{report}"
    );
}

#[test]
fn zero_area_extents_and_clip_rectangles_are_rejected() {
    let bytes = cat(&[
        prefix(),
        short(2, 6, &i16s(&[0, 0, 0, 100])), // zero-width extent
        suffix(),
    ]);
    check(&bytes, DiagnosticCode::InvalidVdcExtent);

    let bytes = cat(&[prefix(), short(3, 5, &i16s(&[0, 0, 100, 0])), suffix()]);
    check(&bytes, DiagnosticCode::InvalidClipRectangle);
}

#[test]
fn precision_values_are_restricted() {
    let bytes = cat(&[
        short(0, 1, &string("webcgm")),
        short(1, 1, &i16s(&[1])),
        short(1, 4, &i16s(&[8])), // INTEGER PRECISION 8 is not permitted
        short(
            1,
            2,
            &string("ProfileId:WebCGM ProfileEd:2.1 ColourClass:colour"),
        ),
        short(1, 15, &string("DRAWINGPLUS")),
        short(1, 12, &i16s(&[1])),
        short(0, 3, &string("P")),
        short(2, 1, &cat(&[i16s(&[1]), fixed16_16(1.0)])),
        short(0, 4, &[]),
        short(0, 5, &[]),
        short(0, 2, &[]),
    ]);
    check(&bytes, DiagnosticCode::InvalidPrecision);
}

#[test]
fn geometric_pattern_interior_style_is_prohibited() {
    let mut bytes = prefix();
    bytes.extend(short(5, 22, &i16s(&[5])));
    bytes.extend(suffix());
    check(&bytes, DiagnosticCode::ProhibitedInteriorStyle);
}

#[test]
fn graphical_text_requires_font_and_character_set_lists() {
    let mut bytes = prefix();
    // APPEND TEXT (4,6): position (0,0), final flag 1, string "hi".
    bytes.extend(short(4, 6, &cat(&[i16s(&[0, 0, 1]), string("hi")])));
    bytes.extend(suffix());
    let document = Document::parse(&bytes).unwrap();
    let report = validate(&document);
    assert!(report.has_code(DiagnosticCode::MissingFontList), "{report}");
    assert!(
        report.has_code(DiagnosticCode::MissingCharacterSetList),
        "{report}"
    );

    let mut bytes = prefix();
    bytes.extend(short(1, 10, &string("Helvetica")));
    bytes.extend(short(1, 11, &cat(&[i16s(&[1]), string("")])));
    bytes.extend(short(4, 6, &cat(&[i16s(&[0, 0, 1]), string("hi")])));
    bytes.extend(suffix());
    let document = Document::parse(&bytes).unwrap();
    let report = validate(&document);
    assert!(report.is_valid(), "{report}");
}

#[test]
fn required_delimiter_order_like_checks_hold_on_a_valid_document() {
    // A faithful projection of a valid document keeps its element stream.
    let document = Document::parse(&valid_bytes()).unwrap();
    let report = validate(&document);
    assert!(report.is_empty(), "{report}");
    assert_eq!(report.diagnostics().len(), 0);
}

#[test]
fn truncating_a_required_tail_reports_missing_end_metafile() {
    let mut bytes = valid_bytes();
    bytes.truncate(bytes.len() - 2);
    let document = Document::parse(&bytes).unwrap();
    let report = validate(&document);
    assert!(
        report.has_code(DiagnosticCode::MissingEndMetafile),
        "{report}"
    );
}

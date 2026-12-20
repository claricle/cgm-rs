//! Clear-text encoding (ISO/IEC 8632-4) parse, serialize and round-trip
//! tests, including precision switches and malformed input diagnostics.

use claricle_cgm::cleartext::ClearTextError;
use claricle_cgm::eikogram::project;
use claricle_cgm::{Document, Encoding};

const SAMPLE: &str = r#"
% a hand-written clear-text metafile %
begmf 'sample';
mfversion 1;
mfdesc 'Murphy''s Law: "If it can go wrong, it will."';
colourprecision 8;
vdctype INTEGER;
integerprecision 16;
indexprecision 16;
realprec FIXED 16 16;
begpic "P";
colrmode DIRECT;
vdcext (0,0) (200,100);
linewidthmode ABSOLUTE;
edgewidthmode ABSOLUTE;
begpicbody;
linecolour 255,0,0;
linewidth 3;
linetype 1;
% point lists: parenthesized and unparenthesized forms are equivalent %
line (10,10) (50,10) (50,40);
polygon (20,10),(60,10),(60,50),(20,50);
interiorstyle SOLID;
fillcolour 0 255 0;
edgevis ON;
edgecolour 0,0,255;
edgewidth 2;
edgetype 1;
rect 100 20 160 70;
circle (100,50) 10;
ellipse (150,50) (170,50) (150,60);
textcolour 0,0,0;
charheight 12;
charori (0,1) (1,0);
textalign LEFT, BASE, 0.0, 0.0;
textpath RIGHT;
text (10,90) FINAL 'hi';
endpic;
endmf;
"#;

#[test]
fn a_clear_text_document_parses_into_the_element_model() {
    let document = Document::parse_cleartext(SAMPLE.as_bytes()).expect("sample parses");
    assert_eq!(document.encoding(), Encoding::ClearText);
    assert_eq!(document.to_bytes(), SAMPLE.as_bytes());
    // Compare the element classes and identifiers against the binary fixture.
    let expected: Vec<(u8, u8)> = vec![
        (0, 1),
        (1, 1),
        (1, 2),
        (1, 7),
        (1, 3),
        (1, 4),
        (1, 6),
        (1, 5),
        (0, 3),
        (2, 2),
        (2, 6),
        (2, 3),
        (2, 5),
        (0, 4),
        (5, 4),
        (5, 3),
        (5, 2),
        (4, 1),
        (4, 7),
        (5, 22),
        (5, 23),
        (5, 30),
        (5, 29),
        (5, 28),
        (5, 27),
        (4, 11),
        (4, 12),
        (4, 17),
        (5, 14),
        (5, 15),
        (5, 16),
        (5, 18),
        (5, 17),
        (4, 4),
        (0, 5),
        (0, 2),
    ];
    let actual: Vec<(u8, u8)> = document
        .elements()
        .iter()
        .map(|e| (e.class, e.id))
        .collect();
    assert_eq!(actual, expected);

    // The text string decoded with the doubled-quote escape.
    let mfdesc = document
        .elements()
        .iter()
        .find(|e| e.class == 1 && e.id == 2)
        .unwrap();
    let params = mfdesc.params(document.to_bytes());
    let len = params[0] as usize;
    assert_eq!(
        std::str::from_utf8(&params[1..1 + len]).unwrap(),
        "Murphy's Law: \"If it can go wrong, it will.\""
    );
}

#[test]
fn clear_text_projects_to_the_same_drawing_structure() {
    let document = claricle_cgm::cleartext::parse(SAMPLE.as_bytes()).expect("parses");
    let projection = project(&document);
    assert!(
        projection.is_faithful(),
        "unexpected losses: {}",
        projection.losses
    );
    assert_eq!(projection.drawing.canvas.width, 200.0);
    assert_eq!(projection.drawing.canvas.height, 100.0);
    // polyline, polygon, rectangle, circle, ellipse, text
    assert_eq!(projection.drawing.items.len(), 6);
}

#[test]
fn clear_text_round_trips_through_the_canonical_serializer() {
    let document = claricle_cgm::cleartext::parse(SAMPLE.as_bytes()).expect("parses");
    let serialized = claricle_cgm::cleartext::serialize(&document).expect("serializes");
    let reparsed = Document::parse_cleartext(&serialized).expect("reparses");
    let serialized_twice = claricle_cgm::cleartext::serialize(&reparsed).expect("reserializes");
    assert_eq!(serialized, serialized_twice);
    assert_eq!(reparsed.elements().len(), document.elements().len());
    for (before, after) in document.elements().iter().zip(reparsed.elements()) {
        assert_eq!((before.class, before.id), (after.class, after.id));
        assert_eq!(
            before.params(document.to_bytes()),
            after.params(reparsed.to_bytes())
        );
    }
    let drawing_before = project(&document).drawing;
    let drawing_after = project(&reparsed).drawing;
    assert_eq!(drawing_before, drawing_after);
}

#[test]
fn precision_switches_change_the_canonical_parameter_widths() {
    // A polyline is 8 octets at a 16-bit VDC integer precision and becomes
    // 4 octets after a switch to 8 bits.
    let text = "BEGMF 'p';\nVDCINTEGERPREC 8;\nLINE 1,2,3,4;\nENDMF;\n";
    let document = Document::parse_cleartext(text.as_bytes()).expect("parses");
    let line = document
        .elements()
        .iter()
        .find(|e| e.class == 4 && e.id == 1)
        .unwrap();
    assert_eq!(line.params(document.to_bytes()), vec![1, 2, 3, 4]);

    let text = "BEGMF 'p';\nVDCINTEGERPREC 16;\nLINE 1,2,3,4;\nENDMF;\n";
    let document = Document::parse_cleartext(text.as_bytes()).expect("parses");
    let line = document
        .elements()
        .iter()
        .find(|e| e.class == 4 && e.id == 1)
        .unwrap();
    assert_eq!(
        line.params(document.to_bytes()),
        vec![0, 1, 0, 2, 0, 3, 0, 4]
    );
}

#[test]
fn real_vdc_fixed_point_round_trips_through_the_serializer() {
    let text = "BEGMF 'r';\nVDCTYPE REAL;\nBEGPIC 'P';\nCOLRMODE DIRECT;\n\
                VDCEXT (0,0) (10.5,4.25);\nBEGPICBODY;\nLINECOLOUR 10 20 30;\n\
                LINEWIDTH 1.5;\nLINE (1.5,1.5) (8.25,2.5);\nENDPIC;\nENDMF;\n";
    let document = Document::parse_cleartext(text.as_bytes()).expect("parses");
    let drawing = claricle_cgm::eikogram::document_to_drawing(&document).expect("projects");
    assert_eq!(drawing.canvas.width, 10.5);
    assert_eq!(drawing.canvas.height, 4.25);
    let serialized = claricle_cgm::cleartext::serialize(&document).expect("serializes");
    let reparsed = Document::parse_cleartext(&serialized).expect("reparses");
    let redrawn = claricle_cgm::eikogram::document_to_drawing(&reparsed).expect("reprojects");
    assert_eq!(redrawn, drawing);
}

#[test]
fn comments_continuations_and_based_integers_are_accepted() {
    let text = "BEG_MF 'x'; % comment % \n\
                MFVER$SION 16#1;\n\
                BEGPIC 'p'; % multi\nline comment\n %\n\
                COLRMODE DIRECT;\n\
                VDCEXT 0,0,~ \n 10,10;\n\
                BEGPICBODY;\n\
                LINE (0,0) (1,~ \n 1);\n\
                TEXT (2,2) FINAL 'a~~b~'c';\n\
                ENDPIC;\n\
                ENDMF;";
    // The string above has an escaped apostrophe via ~~~' which means: ~~
    // (literal tilde) followed by ~' (escaped apostrophe).
    let document = Document::parse_cleartext(text.as_bytes()).expect("parses");
    assert!(document.elements().len() >= 8);
    let text_element = document
        .elements()
        .iter()
        .find(|e| e.class == 4 && e.id == 4)
        .unwrap();
    let params = text_element.params(document.to_bytes());
    assert_eq!(&params[params.len() - 5..], b"a~b'c");
}

type ErrorCase = (&'static str, fn(&ClearTextError) -> bool);

#[test]
fn malformed_clear_text_is_reported_with_byte_offsets() {
    let cases: &[ErrorCase] = &[
        ("BEGMF 'unterminated;", |e| {
            matches!(e, ClearTextError::UnterminatedString { offset: 6 })
        }),
        ("% unterminated comment", |e| {
            matches!(e, ClearTextError::UnterminatedComment { offset: 0 })
        }),
        ("BEGMF 'x'", |e| {
            matches!(e, ClearTextError::MissingElementTerminator { .. })
        }),
        ("NOSUCH 1;", |e| {
            matches!(e, ClearTextError::UnknownElement { offset: 0, .. })
        }),
        ("BEGMF 'x'; LINE 1,2,3", |e| {
            matches!(e, ClearTextError::MissingElementTerminator { .. })
        }),
        ("BEGMF 'x'; LINE 1,,2;", |e| {
            matches!(e, ClearTextError::OmittedParameter { .. })
        }),
        ("BEGMF 'x'; LINE (1,2,3);", |e| {
            matches!(e, ClearTextError::WrongParameters { .. })
        }),
        ("BEGMF 'x'; LINE (1,2;", |e| {
            matches!(e, ClearTextError::WrongParameters { .. })
        }),
        ("BEGMF 'x'; RECT 1,2,3,4,5;", |e| {
            matches!(e, ClearTextError::TooManyParameters { .. })
        }),
        ("BEGMF 'x'; INTEGERPREC 7;", |e| {
            matches!(e, ClearTextError::UnsupportedPrecision { .. })
        }),
        ("BEGMF 'x'; LINE 1,;", |e| {
            matches!(e, ClearTextError::OmittedParameter { .. })
        }),
        ("BEGMF 'x'; @;", |e| {
            matches!(e, ClearTextError::UnexpectedCharacter { .. })
        }),
        ("BEGMF 'x'; TEXT 1,2,MAYBE '';", |e| {
            matches!(e, ClearTextError::UnknownEnumValue { .. })
        }),
    ];
    for (input, predicate) in cases {
        let error = claricle_cgm::cleartext::parse(input.as_bytes())
            .expect_err("malformed input must be rejected");
        assert!(
            predicate(&error),
            "unexpected error for {input:?}: {error:?}"
        );
    }
}

#[test]
fn clear_text_never_panics_on_arbitrary_bytes() {
    let seeds = [
        b"".as_slice(),
        b"BEGMF",
        b"BEGMF '",
        b"BEGMF 'x;",
        b"\xff\xfe",
        b"LINE (1,2);",
        b"BEGMF 'x'; TEXT 0 0 FINAL 'a' ~",
        b"% % %",
        b"BEGMF 'x'; LINE (",
        b"BEGMF 'x'; LINE )(",
        b"BEGMF 'x'; COLOURPREC -1;",
        b"BEGMF 'x'; REALPREC FIXED 999999999999999999999 1;",
    ];
    for seed in seeds {
        let _ = claricle_cgm::cleartext::parse(seed);
    }
    // Deterministic pseudo-random byte inputs must terminate cleanly.
    let mut state = 0x1234_5678_9abc_def0u64;
    for _ in 0..200 {
        let len = (state % 64) as usize;
        let mut bytes = Vec::with_capacity(len);
        for _ in 0..len {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            bytes.push((state >> 33) as u8);
        }
        let _ = claricle_cgm::cleartext::parse(&bytes);
    }
}

#[test]
fn the_shared_corpus_documents_serialize_to_clear_text_and_back() {
    use std::fs;
    use std::path::{Path, PathBuf};
    let Some(suite) = ({
        let hint = std::env::var_os("CGM_TESTSUITE").map(PathBuf::from);
        hint.or_else(|| {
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
        })
    }) else {
        eprintln!("skipping: no cgm-testsuite checkout next to this repo");
        return;
    };
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(suite.join("expectations").join("manifest.json")).unwrap(),
    )
    .unwrap();
    let corpus = suite.join("corpus");
    let mut checked = 0;
    for fixture in fs::read_dir(corpus.join("synthetic")).unwrap() {
        let path = fixture.unwrap().path();
        let relative = format!("synthetic/{}", path.file_name().unwrap().to_string_lossy());
        if manifest["fixtures"][&relative]["status"] != "ok" {
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        let binary = Document::parse(&bytes).unwrap();
        let text = claricle_cgm::cleartext::serialize(&binary)
            .unwrap_or_else(|e| panic!("{relative}: serialize failed: {e}"));
        let reparsed = Document::parse_cleartext(&text).unwrap_or_else(|e| {
            panic!(
                "{relative}: parse failed: {e}\n{}",
                String::from_utf8_lossy(&text)
            )
        });
        assert_eq!(
            reparsed.elements().len(),
            binary.elements().len(),
            "{relative}"
        );
        for (before, after) in binary.elements().iter().zip(reparsed.elements()) {
            assert_eq!(
                (before.class, before.id),
                (after.class, after.id),
                "{relative}"
            );
        }
        let serialized_again = claricle_cgm::cleartext::serialize(&reparsed)
            .unwrap_or_else(|e| panic!("{relative}: reserialize failed: {e}"));
        assert_eq!(text, serialized_again, "{relative}: canonical stability");
        let original_projection = claricle_cgm::eikogram::project(&binary);
        let reparsed_projection = claricle_cgm::eikogram::project(&reparsed);
        assert_eq!(
            original_projection.drawing, reparsed_projection.drawing,
            "{relative}"
        );
        assert_eq!(
            original_projection.losses.is_faithful(),
            reparsed_projection.losses.is_faithful(),
            "{relative}"
        );
        // Some corpus fixtures (for example a raw METAFILE ELEMENT LIST
        // with arbitrary octets) cannot produce a conforming drawing, but
        // serializing and reparsing must preserve the model.
        checked += 1;
    }
    assert!(checked >= 4, "corpus unexpectedly shrank: {checked}");
}

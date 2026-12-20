//! WebCGM 2.1 profile validation over the parsed CGM element model.
//!
//! WebCGM 2.1 is a profile of ISO/IEC 8632:1999. The validator walks a
//! [`Document`] and reports typed [`Diagnostic`]s for the profile's rules:
//! the binary encoding only, the permitted element set (no segments, no
//! bundle indices or representation tables, no unrestricted TEXT, no GDP,
//! no device viewport, no external/message elements), the required
//! delimiters and descriptors, a single picture, version restrictions
//! (v1 to v4), the metric scaling mode, the basic 8-bit character coding
//! announcer, the metafile description's `ProfileId`, `ProfileEd` and
//! `ColourClass` keywords, non-zero VDC extents and clip rectangles, the
//! permitted precision values, and the font/character-set list
//! requirements when graphical text is present.

use std::fmt;

use crate::catalogue::spec_for;
use crate::cleartext::numbers::{BinCursor, CodecState, RealForm, VdcType};
use crate::model::{Document, Encoding};
use crate::{name_for, Element};

/// The severity of a profile diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The metafile does not conform to the WebCGM 2.1 profile.
    Error,
    /// A note that does not by itself make the metafile non-conforming.
    Warning,
}

/// The typed code of a profile diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticCode {
    NonBinaryEncoding,
    MissingBeginMetafile,
    MissingEndMetafile,
    MissingMetafileVersion,
    UnsupportedMetafileVersion,
    MissingMetafileDescription,
    DuplicateElement,
    MissingProfileId,
    MissingProfileEdition,
    MissingColourClass,
    MissingMetafileElementList,
    MissingCharacterCodingAnnouncer,
    InvalidCharacterCodingAnnouncer,
    MissingScalingMode,
    InvalidScalingMode,
    MissingBeginPicture,
    MultiplePictures,
    MissingBeginPictureBody,
    MissingEndPicture,
    PictureStructure,
    ProhibitedElement,
    ElementRequiresVersion,
    UnknownElement,
    InvalidVdcExtent,
    InvalidClipRectangle,
    InvalidPrecision,
    ProhibitedInteriorStyle,
    MissingFontList,
    MissingCharacterSetList,
}

/// One typed WebCGM profile diagnostic with the byte offset of the
/// offending element (or 0 for document-level findings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: DiagnosticCode,
    pub severity: Severity,
    pub offset: usize,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at byte {}: {}",
            match self.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            },
            self.offset,
            self.message
        )
    }
}

/// The validation result: every diagnostic in stream order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidationReport {
    diagnostics: Vec<Diagnostic>,
}

impl ValidationReport {
    /// Whether the document conforms: no error-severity diagnostics.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn is_empty(&self) -> bool {
        self.diagnostics.is_empty()
    }

    fn error(&mut self, code: DiagnosticCode, offset: usize, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            code,
            severity: Severity::Error,
            offset,
            message: message.into(),
        });
    }

    pub fn has_code(&self, code: DiagnosticCode) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == code)
    }
}

impl fmt::Display for ValidationReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.diagnostics.is_empty() {
            return write!(f, "WebCGM 2.1 profile: no diagnostics");
        }
        for (index, diagnostic) in self.diagnostics.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{diagnostic}")?;
        }
        Ok(())
    }
}

/// Validate a document against the WebCGM 2.1 profile.
#[must_use]
pub fn validate(document: &Document) -> ValidationReport {
    let mut report = ValidationReport::default();
    if document.encoding() != Encoding::Binary {
        report.error(
            DiagnosticCode::NonBinaryEncoding,
            0,
            "WebCGM 2.1 limits conforming interchange to the binary encoding",
        );
    }
    let input = document.to_bytes();
    let elements = document.elements();
    if elements.is_empty() {
        report.error(
            DiagnosticCode::MissingBeginMetafile,
            0,
            "the metafile has no BEGIN METAFILE element",
        );
        report.error(
            DiagnosticCode::MissingEndMetafile,
            0,
            "the metafile has no END METAFILE element",
        );
        return report;
    }

    let mut codec = CodecState::default();
    let mut version: Option<i64> = None;
    let mut seen_version = 0usize;
    let mut seen_description = 0usize;
    let mut seen_scaling = 0usize;
    let mut seen_charcoding = 0usize;
    let mut seen_mflist = 0usize;
    let mut seen_font_list = false;
    let mut seen_charset_list = false;
    let mut has_text = false;

    let mut begin_metafile = false;
    let mut end_metafile = false;
    let mut picture_count = 0usize;
    let mut body_count = 0usize;
    let mut end_picture_count = 0usize;
    let mut in_picture = false;
    let mut in_body = false;

    for (index, element) in elements.iter().enumerate() {
        let offset = element.span.offset;
        let params = element.params(input);
        let name = element_name(element);
        let Some(_spec) = spec_for(element.class, element.id) else {
            report.error(
                DiagnosticCode::UnknownElement,
                offset,
                format!(
                    "element class {} identifier {} is not in the ISO/IEC 8632-1 inventory",
                    element.class, element.id
                ),
            );
            continue;
        };
        let name =
            name.unwrap_or_else(|| format!("CLASS {} ELEMENT {}", element.class, element.id));

        if prohibited(element.class, element.id) {
            report.error(
                DiagnosticCode::ProhibitedElement,
                offset,
                format!("{name} is prohibited by the WebCGM 2.1 profile"),
            );
        }
        if let Some(required) = required_version(element.class, element.id) {
            if let Some(current) = version {
                if i64::from(required) > current {
                    report.error(
                        DiagnosticCode::ElementRequiresVersion,
                        offset,
                        format!(
                            "{name} requires metafile version {required}, but the metafile declares version {current}"
                        ),
                    );
                }
            }
        }

        // Delimiter structure.
        match (element.class, element.id) {
            (0, 1) => {
                if index != 0 {
                    report.error(
                        DiagnosticCode::PictureStructure,
                        offset,
                        "BEGIN METAFILE is not the first element",
                    );
                }
                begin_metafile = true;
            }
            (0, 2) => {
                if index + 1 != elements.len() {
                    report.error(
                        DiagnosticCode::PictureStructure,
                        offset,
                        "END METAFILE is not the last element",
                    );
                }
                end_metafile = true;
            }
            (0, 3) => {
                picture_count += 1;
                if picture_count == 1 {
                    in_picture = true;
                } else {
                    report.error(
                        DiagnosticCode::MultiplePictures,
                        offset,
                        "WebCGM 2.1 permits exactly one picture per metafile",
                    );
                }
            }
            (0, 4) => {
                body_count += 1;
                if !in_picture {
                    report.error(
                        DiagnosticCode::PictureStructure,
                        offset,
                        "BEGIN PICTURE BODY appears outside a picture",
                    );
                }
                if body_count > 1 {
                    report.error(
                        DiagnosticCode::DuplicateElement,
                        offset,
                        "BEGIN PICTURE BODY appears more than once",
                    );
                }
                in_body = in_picture;
            }
            (0, 5) => {
                end_picture_count += 1;
                if !in_picture {
                    report.error(
                        DiagnosticCode::PictureStructure,
                        offset,
                        "END PICTURE appears without an open picture",
                    );
                }
                in_picture = false;
                in_body = false;
            }
            _ => {}
        }
        if element.class == 4 && !in_body {
            report.error(
                DiagnosticCode::PictureStructure,
                offset,
                format!("{name} appears outside BEGIN PICTURE BODY"),
            );
        }

        // Element-specific rules with the state in force at the element.
        let mut cursor = BinCursor::new(&params, offset);
        match (element.class, element.id) {
            (1, 1) => {
                seen_version += 1;
                if seen_version > 1 {
                    report.error(
                        DiagnosticCode::DuplicateElement,
                        offset,
                        "METAFILE VERSION appears more than once",
                    );
                }
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "version") {
                    version = Some(value);
                    if !(1..=4).contains(&value) {
                        report.error(
                            DiagnosticCode::UnsupportedMetafileVersion,
                            offset,
                            format!("WebCGM 2.1 permits metafile versions 1 to 4; found {value}"),
                        );
                    }
                }
            }
            (1, 2) => {
                seen_description += 1;
                if seen_description > 1 {
                    report.error(
                        DiagnosticCode::DuplicateElement,
                        offset,
                        "METAFILE DESCRIPTION appears more than once",
                    );
                }
                if let Ok(bytes) = cursor.read_string("description") {
                    let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
                    if !text.contains("profileid:webcgm") {
                        report.error(
                            DiagnosticCode::MissingProfileId,
                            offset,
                            "METAFILE DESCRIPTION lacks the ProfileId:WebCGM keyword",
                        );
                    }
                    if !text.contains("profileed:2.1") {
                        report.error(
                            DiagnosticCode::MissingProfileEdition,
                            offset,
                            "METAFILE DESCRIPTION lacks the ProfileEd:2.1 keyword",
                        );
                    }
                    if !text.contains("colourclass:colour")
                        && !text.contains("colourclass:monochrome")
                        && !text.contains("colorclass:colour")
                        && !text.contains("colorclass:monochrome")
                    {
                        report.error(
                            DiagnosticCode::MissingColourClass,
                            offset,
                            "METAFILE DESCRIPTION lacks a ColourClass keyword (colour or monochrome)",
                        );
                    }
                }
            }
            (1, 3) => {
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "VDC type") {
                    codec.vdc_type = match value {
                        0 => VdcType::Integer,
                        1 => VdcType::Real,
                        _ => codec.vdc_type,
                    };
                }
            }
            (1, 4) => {
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "integer precision") {
                    if value != 16 && value != 32 {
                        report.error(
                            DiagnosticCode::InvalidPrecision,
                            offset,
                            format!(
                                "INTEGER PRECISION {value} is not permitted in WebCGM binary metafiles (16 or 32)"
                            ),
                        );
                    }
                    if let Ok(bits) = precision_bits(value) {
                        codec.integer_bits = bits;
                    }
                }
            }
            (1, 5) => {
                read_real_precision(&mut cursor, &mut codec, false);
            }
            (1, 6) => {
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "index precision") {
                    if value != 16 {
                        report.error(
                            DiagnosticCode::InvalidPrecision,
                            offset,
                            format!(
                                "INDEX PRECISION {value} is not permitted in WebCGM binary metafiles (16)"
                            ),
                        );
                    }
                    if let Ok(bits) = precision_bits(value) {
                        codec.index_bits = bits;
                    }
                }
            }
            (1, 7) => {
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "colour precision") {
                    if value != 8 && value != 16 {
                        report.error(
                            DiagnosticCode::InvalidPrecision,
                            offset,
                            format!(
                                "COLOUR PRECISION {value} is not permitted in WebCGM binary metafiles (8 or 16)"
                            ),
                        );
                    }
                    if let Ok(bits) = precision_bits(value) {
                        codec.colour_bits = bits;
                    }
                }
            }
            (1, 10) => {
                seen_font_list = true;
            }
            (1, 11) => {
                seen_charset_list = true;
            }
            (1, 12) => {
                seen_charcoding += 1;
                if seen_charcoding > 1 {
                    report.error(
                        DiagnosticCode::DuplicateElement,
                        offset,
                        "CHARACTER CODING ANNOUNCER appears more than once",
                    );
                }
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "character coding") {
                    if value != 1 {
                        report.error(
                            DiagnosticCode::InvalidCharacterCodingAnnouncer,
                            offset,
                            format!(
                                "CHARACTER CODING ANNOUNCER shall be basic 8-bit (1); found {value}"
                            ),
                        );
                    }
                }
            }
            (1, 13) => {
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "name precision") {
                    if let Ok(bits) = precision_bits(value) {
                        codec.name_bits = bits;
                    }
                }
            }
            (1, 15) => {
                seen_mflist += 1;
                if seen_mflist > 1 {
                    report.error(
                        DiagnosticCode::DuplicateElement,
                        offset,
                        "METAFILE ELEMENT LIST appears more than once",
                    );
                }
            }
            (2, 1) => {
                seen_scaling += 1;
                if seen_scaling > 1 {
                    report.error(
                        DiagnosticCode::DuplicateElement,
                        offset,
                        "SCALING MODE appears more than once",
                    );
                }
                if let Ok(mode) = cursor.read_signed(codec.integer_bits, "scaling mode") {
                    if mode != 1 {
                        report.error(
                            DiagnosticCode::InvalidScalingMode,
                            offset,
                            format!("SCALING MODE shall be metric (1); found {mode}"),
                        );
                    }
                }
            }
            (2, 2) => {
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "colour selection mode") {
                    codec.colour_mode = match value {
                        0 => crate::cleartext::numbers::ColourMode::Indexed,
                        1 => crate::cleartext::numbers::ColourMode::Direct,
                        _ => codec.colour_mode,
                    };
                }
            }
            (2, 3) | (2, 4) | (2, 5) => {
                if let Ok(value) =
                    cursor.read_signed(codec.integer_bits, "width specification mode")
                {
                    if let Some(mode) = crate::cleartext::numbers::SizeMode::from_value(value) {
                        match element.id {
                            3 => codec.line_mode = mode,
                            4 => codec.marker_mode = mode,
                            _ => codec.edge_mode = mode,
                        }
                    }
                }
            }
            (2, 6) => {
                if let Some(extent) = read_extent(&params, &codec) {
                    if (extent[0][0] - extent[1][0]).abs() < f64::EPSILON
                        || (extent[0][1] - extent[1][1]).abs() < f64::EPSILON
                    {
                        report.error(
                            DiagnosticCode::InvalidVdcExtent,
                            offset,
                            "a zero-area VDC EXTENT is prohibited",
                        );
                    }
                }
            }
            (3, 1) => {
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "VDC integer precision") {
                    if value != 16 && value != 32 {
                        report.error(
                            DiagnosticCode::InvalidPrecision,
                            offset,
                            format!(
                                "VDC INTEGER PRECISION {value} is not permitted in WebCGM binary metafiles (16 or 32)"
                            ),
                        );
                    }
                    if let Ok(bits) = precision_bits(value) {
                        codec.vdc_integer_bits = bits;
                    }
                }
            }
            (3, 2) => {
                read_real_precision(&mut cursor, &mut codec, true);
            }
            (3, 5) => {
                if let Some(extent) = read_extent(&params, &codec) {
                    if (extent[0][0] - extent[1][0]).abs() < f64::EPSILON
                        || (extent[0][1] - extent[1][1]).abs() < f64::EPSILON
                    {
                        report.error(
                            DiagnosticCode::InvalidClipRectangle,
                            offset,
                            "a zero-area CLIP RECTANGLE is prohibited",
                        );
                    }
                }
            }
            (4, 4) | (4, 5) | (4, 6) => {
                has_text = true;
            }
            (5, 22) => {
                if let Ok(value) = cursor.read_signed(codec.integer_bits, "interior style") {
                    if value == 5 {
                        report.error(
                            DiagnosticCode::ProhibitedInteriorStyle,
                            offset,
                            "the geometric pattern interior style is prohibited by WebCGM 2.1",
                        );
                    }
                }
            }
            _ => {}
        }

        if (element.class, element.id) == (0, 3) {
            codec.reset_picture();
        }
    }

    // Required elements.
    if !begin_metafile {
        report.error(
            DiagnosticCode::MissingBeginMetafile,
            elements[0].span.offset,
            "the metafile has no BEGIN METAFILE element",
        );
    }
    if !end_metafile {
        report.error(
            DiagnosticCode::MissingEndMetafile,
            elements[elements.len() - 1].span.offset,
            "the metafile has no END METAFILE element",
        );
    }
    if seen_version == 0 {
        report.error(
            DiagnosticCode::MissingMetafileVersion,
            0,
            "METAFILE VERSION is required by WebCGM 2.1",
        );
    }
    if seen_description == 0 {
        report.error(
            DiagnosticCode::MissingMetafileDescription,
            0,
            "METAFILE DESCRIPTION is required by WebCGM 2.1",
        );
    }
    if seen_mflist == 0 {
        report.error(
            DiagnosticCode::MissingMetafileElementList,
            0,
            "METAFILE ELEMENT LIST is required by WebCGM 2.1",
        );
    }
    if seen_charcoding == 0 {
        report.error(
            DiagnosticCode::MissingCharacterCodingAnnouncer,
            0,
            "CHARACTER CODING ANNOUNCER is required by WebCGM 2.1",
        );
    }
    if seen_scaling == 0 {
        report.error(
            DiagnosticCode::MissingScalingMode,
            0,
            "SCALING MODE is required by WebCGM 2.1",
        );
    }
    if picture_count == 0 {
        report.error(
            DiagnosticCode::MissingBeginPicture,
            0,
            "WebCGM 2.1 requires exactly one picture",
        );
    }
    if body_count == 0 {
        report.error(
            DiagnosticCode::MissingBeginPictureBody,
            0,
            "WebCGM 2.1 requires a BEGIN PICTURE BODY element",
        );
    }
    if end_picture_count == 0 {
        report.error(
            DiagnosticCode::MissingEndPicture,
            0,
            "WebCGM 2.1 requires an END PICTURE element",
        );
    }
    if has_text && !seen_font_list {
        report.error(
            DiagnosticCode::MissingFontList,
            0,
            "FONT LIST is required when the metafile contains graphical text",
        );
    }
    if has_text && !seen_charset_list {
        report.error(
            DiagnosticCode::MissingCharacterSetList,
            0,
            "CHARACTER SET LIST is required when the metafile contains graphical text",
        );
    }
    report
}

fn element_name(element: &Element) -> Option<String> {
    name_for(element.class, element.id).map(ToOwned::to_owned)
}

fn precision_bits(value: i64) -> Result<u8, ()> {
    match value {
        8 | 16 | 24 | 32 => Ok(value as u8),
        _ => Err(()),
    }
}

fn read_real_precision(cursor: &mut BinCursor, codec: &mut CodecState, vdc: bool) {
    let form = cursor.read_signed(codec.integer_bits, "real precision form");
    let first = cursor.read_signed(codec.integer_bits, "real precision width");
    let second = cursor.read_signed(codec.integer_bits, "real precision width");
    if let (Ok(form), Ok(first), Ok(second)) = (form, first, second) {
        if let Some(real_form) = RealForm::from_parts(form, first, second) {
            if vdc {
                codec.vdc_real = real_form;
            } else {
                codec.real = real_form;
            }
        }
    }
}

fn read_vdc(cursor: &mut BinCursor, codec: &CodecState) -> Result<f64, ()> {
    match codec.vdc_type {
        VdcType::Integer => cursor
            .read_signed(codec.vdc_integer_bits, "VDC")
            .map(|value| value as f64)
            .map_err(|_| ()),
        VdcType::Real => cursor.read_real(codec.vdc_real, "VDC").map_err(|_| ()),
    }
}

fn read_extent(params: &[u8], codec: &CodecState) -> Option<[[f64; 2]; 2]> {
    let mut cursor = BinCursor::new(params, 0);
    let mut extent = [[0.0; 2]; 2];
    for point in &mut extent {
        point[0] = read_vdc(&mut cursor, codec).ok()?;
        point[1] = read_vdc(&mut cursor, codec).ok()?;
    }
    Some(extent)
}

/// Elements WebCGM 2.1 prohibits, by class and identifier.
fn prohibited(class: u8, id: u8) -> bool {
    matches!(
        (class, id),
        // Segments.
        (0, 6) | (0, 7)
            // Name precision.
            | (1, 13)
            // Device viewport elements and the bundle representation tables.
            | (2, 8) | (2, 9) | (2, 10) | (2, 11) | (2, 12) | (2, 13) | (2, 14) | (2, 15)
            // Symbol library list and picture directory.
            | (2, 19) | (2, 20)
            // Clipping modes and saved primitive context.
            | (3, 7) | (3, 8) | (3, 9) | (3, 11) | (3, 12)
            // Unrestricted TEXT and the generalized drawing primitive.
            | (4, 4) | (4, 10)
            // Bundle index attributes (v1 bundled attributes model).
            | (5, 1) | (5, 5) | (5, 9) | (5, 21) | (5, 26)
            // External elements.
            | (7, 1) | (7, 2)
    )
}

/// The minimum metafile version an element requires.
fn required_version(class: u8, id: u8) -> Option<u8> {
    match (class, id) {
        (0, 6) | (0, 7) | (0, 8) | (0, 9) => Some(2),
        (1, 13) | (1, 14) => Some(2),
        (2, 8..=15) => Some(2),
        (3, 7..=12) => Some(2),
        (0, 12) | (0, 13) | (0, 14) | (0, 15) => Some(3),
        (2, 16) | (2, 17) => Some(3),
        _ => None,
    }
}

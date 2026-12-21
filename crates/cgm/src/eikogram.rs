//! The eikogram projection: the CGM model <-> Eikogram Drawing Model
//! conversion (the `eikogram.rs` projection of `eikogram-cgm`).
//!
//! Two directions live here:
//!
//! * **to drawing** — [`ToDrawing`] for the CGM [`Document`] (and
//!   [`project`] / [`document_to_drawing`]): decodes the element stream into
//!   the CGM drawing vocabulary — the graphical primitives (polyline,
//!   disjoint polyline, polygon, polygon set, rectangle, circle, ellipse,
//!   circular and elliptical arcs, text), the graphics attributes (line,
//!   fill, edge, and text colours, widths, types, interior style, character
//!   height and orientation, text alignment and path), the clip rectangle
//!   and state push/pop, and lifts them onto the format-free
//!   [`eikogram::Drawing`]. The VDC extent becomes the drawing canvas, and
//!   the y-up VDC space maps to y-down output pixels.
//!
//! * **from drawing** — [`FromDrawing`] for the CGM [`Document`] (and
//!   [`drawing_to_document`] / [`drawing_to_cgm_bytes`]): lowers an
//!   [`eikogram::Drawing`] into a canonical CGM binary stream (real VDC,
//!   direct sRGB colours, absolute widths, one primitive per drawn item) and
//!   parses it through the model's checked framing pipeline.
//!
//! ## Losses
//!
//! Every projection carries an [`eikogram::LossReport`] (faithful or loud).
//! The CGM stream's drawing content that the drawing model cannot carry —
//! indexed colours, unsupported interior styles, non-solid line types,
//! unsupported primitives (`POLYMARKER`, `CELL ARRAY`, `GENERALIZED DRAWING
//! PRIMITIVE`, …), non-UTF-8 text, and so on — is recorded with a stable
//! code and a human-readable detail. [`project`] always produces the partial
//! drawing alongside its loss report; the [`ToDrawing`] trait implementation
//! returns `Err(report)` whenever the report is not faithful (the
//! faithful-or-loud contract). Stream-level envelope metadata (delimiters,
//! metafile description, metafile element list, font list, …) is not drawing
//! semantics and is consumed without loss.
//!
//! # Boundaries
//!
//! This is the only place the CGM model and the Drawing meet. The Eikogram
//! Drawing Model carries no CGM concepts; this crate never parses or emits
//! SVG.
//!
//! # Errors
//!
//! Both directions return a [`LossReport`] naming what could not be
//! projected. Projection never panics on decoded input: malformed parameter
//! lists are recorded as decode losses and the element is skipped.

mod build;
mod decode;
mod encode;

use ::eikogram::{Drawing, FromDrawing, LossReport, ToDrawing};

use crate::Document;

/// The result of a CGM-to-drawing projection: the partial drawing plus the
/// report of everything the drawing model could not carry.
#[derive(Clone, Debug)]
pub struct Projection {
    pub drawing: Drawing,
    pub losses: LossReport,
}

impl Projection {
    /// Whether the projection lost nothing.
    #[must_use]
    pub fn is_faithful(&self) -> bool {
        self.losses.is_faithful()
    }
}

/// Projects a parsed CGM document into an Eikogram Drawing, returning the
/// drawing even when the projection is lossy together with the loss report.
///
/// This is the partial projection API; the [`ToDrawing`] trait is the
/// faithful-or-loud contract.
#[must_use]
pub fn project(document: &Document) -> Projection {
    let decoded = decode::decode(document);
    let built = build::build(decoded);
    Projection {
        drawing: built.drawing,
        losses: built.loss,
    }
}

/// Projects a parsed CGM document into an Eikogram Drawing, refusing any
/// loss with the [`LossReport`] that names every loss.
///
/// # Errors
///
/// Returns the loss report when the CGM stream carries drawing content the
/// drawing model cannot carry (or a parameter list that does not decode).
pub fn document_to_drawing(document: &Document) -> Result<Drawing, LossReport> {
    let projection = project(document);
    if projection.is_faithful() {
        Ok(projection.drawing)
    } else {
        Err(projection.losses)
    }
}

/// Lowers an Eikogram Drawing to canonical CGM binary bytes.
///
/// # Errors
///
/// Returns a loss report when the drawing carries something CGM cannot
/// express (transforms, rounded rectangles, images, clip definitions,
/// pattern/hatch fills, dash/cap/join decoration, text decorations, …).
pub fn drawing_to_cgm_bytes(drawing: &Drawing) -> Result<Vec<u8>, LossReport> {
    encode::encode(drawing)
}

/// Lowers an Eikogram Drawing to a parsed CGM [`Document`].
///
/// # Errors
///
/// Returns a loss report when the drawing cannot be expressed faithfully in
/// CGM, or when the emitted stream does not frame.
pub fn drawing_to_document(drawing: &Drawing) -> Result<Document, LossReport> {
    let bytes = drawing_to_cgm_bytes(drawing)?;
    Document::parse(&bytes).map_err(|error| LossReport::loss("cgm-lower-parse", error.to_string()))
}

// ---------------------------------------------------------------------------
// The eikogram projection contract: the CGM format model projects to and
// from the Drawing through the super-model traits.
// ---------------------------------------------------------------------------

impl ToDrawing for Document {
    fn to_drawing(&self) -> Result<Drawing, LossReport> {
        document_to_drawing(self)
    }
}

impl FromDrawing for Document {
    fn from_drawing(drawing: &Drawing) -> Result<Self, LossReport> {
        drawing_to_document(drawing)
    }
}

//! Typed model of the CGM binary encoding (ISO/IEC 8632-2) and its
//! projection to the Eikogram Drawing Model.
//!
//! The model implements the element framing and the precision machinery:
//! the element header decode (class, identifier, parameter-list length in
//! short and long form), the big-endian parameter readers at switchable
//! precision, and byte-identical serialization of everything parsed.
//!
//! The [`eikogram`] module implements `eikogram::ToDrawing` and
//! `eikogram::FromDrawing` for [`Document`], decoding the CGM drawing
//! vocabulary into an `eikogram::Drawing` and lowering a drawing back to a
//! canonical CGM binary stream. Every projection carries an
//! `eikogram::LossReport` naming what the drawing model cannot carry.

pub mod catalogue;
pub mod cleartext;
pub mod eikogram;
pub mod error;
pub mod framing;
pub mod model;
mod png;
pub mod webcgm;

pub use catalogue::{name_for, spec_for, ElementSpec};
pub use cleartext::ClearTextError;
pub use error::ParseError;
pub use framing::{Precision, PrecisionState};
pub use model::{Document, Element, Encoding};

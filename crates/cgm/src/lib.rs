//! Typed model of the CGM binary encoding (ISO/IEC 8632-2).
//!
//! This slice implements the element framing and the precision machinery:
//! the element header decode (class, identifier, parameter-list length in
//! short and long form), the big-endian parameter readers at switchable
//! precision, and byte-identical serialization of everything parsed.
//! The named element inventory is the next slice, pending verification
//! against ISO/IEC 8632-3's tables; this crate deliberately does not
//! hard-code element identifiers it cannot verify.

pub mod catalogue;
pub mod error;
pub mod framing;
pub mod model;

pub use catalogue::{name_for, spec_for, ElementSpec};
pub use error::ParseError;
pub use framing::{Precision, PrecisionState};
pub use model::{Document, Element};

//! Clear-text element names and enumerated vocabularies for ISO/IEC
//! 8632-4. Names are compared case-insensitively with UNDERSCORE and
//! DOLLAR SIGN ignored (the standard's null characters).

use crate::catalogue::Vocabulary;

/// A resolved clear-text element name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementName {
    pub class: u8,
    pub id: u8,
    /// The point-list element was written in its incremental form
    /// (`INCRLINE`, `INCRMARKER`, …); the parser accumulates the deltas
    /// into absolute points.
    pub incremental: bool,
}

/// Resolve a normalized clear-text element name. The caller normalizes
/// the name by upper-casing and removing underscores and dollar signs.
pub fn lookup(name: &str) -> Option<ElementName> {
    let plain = ElementName {
        class: 0,
        id: 0,
        incremental: false,
    };
    let make = |class, id| Some(ElementName { class, id, ..plain });
    let incr = |class, id| {
        Some(ElementName {
            class,
            id,
            incremental: true,
        })
    };
    match name {
        "NOOP" => make(0, 0),
        "BEGMF" | "BEGMETAFILE" | "BEGINMETAFILE" => make(0, 1),
        "ENDMF" | "ENDMETAFILE" => make(0, 2),
        "BEGPIC" | "BEGPICTURE" | "BEGINPICTURE" => make(0, 3),
        "BEGPICBODY" | "BEGPICTUREBODY" | "BEGINPICTUREBODY" => make(0, 4),
        "ENDPIC" | "ENDPICTURE" => make(0, 5),
        "BEGSEG" | "BEGINSEGMENT" => make(0, 6),
        "ENDSEG" | "ENDSEGMENT" => make(0, 7),
        "BEGFIG" | "BEGINFIGURE" => make(0, 8),
        "ENDFIG" | "ENDFIGURE" => make(0, 9),
        "BEGCOMPOLINE" | "BEGINCOMPOUNDLINE" => make(0, 12),
        "ENDCOMPOLINE" | "ENDCOMPOUNDLINE" => make(0, 13),
        "BEGCOMPOTEXTPATH" | "BEGINCOMPOUNDTEXTPATH" | "BEGCOMPTEXTPATH" => make(0, 14),
        "ENDCOMPOTEXTPATH" | "ENDCOMPOUNDTEXTPATH" | "ENDCOMPTEXTPATH" => make(0, 15),
        "BEGSYMBOLINSTANCE" | "BEGSYMBOL" | "BEGAPS" => make(0, 16),
        "ENDSYMBOLINSTANCE" | "ENDSYMBOL" | "ENDAPS" => make(0, 17),

        "MFVERSION" | "MFVERS" | "METAFILEVERSION" => make(1, 1),
        "MFDESC" | "METAFILEDESCRIPTION" => make(1, 2),
        "VDCTYPE" => make(1, 3),
        "INTEGERPREC" | "INTEGERPRECISION" => make(1, 4),
        "REALPREC" | "REALPRECISION" => make(1, 5),
        "INDEXPREC" | "INDEXPRECISION" => make(1, 6),
        "COLRPREC" | "COLOURPRECISION" | "COLORPRECISION" | "COLRPRECISION" => make(1, 7),
        "MAXCOLRINDEX" | "MAXIMUMCOLOURINDEX" | "MAXCOLOURINDEX" | "MAXCOLORINDEX" => make(1, 8),
        "COLRVALUEEXT" | "COLOURVALUEEXTENT" | "COLORVALUEEXTENT" => make(1, 9),
        "FONTLIST" => make(1, 10),
        "CHARSETLIST" | "CHARACTERSETLIST" => make(1, 11),
        "CHARCODING" | "CHARACTERCODINGANNOUNCER" | "CHARACTERCODING" => make(1, 12),
        "NAMEPREC" | "NAMEPRECISION" => make(1, 13),
        "MAXVDCEXT" | "MAXIMUMVDCEXTENT" => make(1, 14),
        "MFELEMLIST" | "METAFILEELEMENTLIST" => make(1, 15),
        "BEGMFDEFAULTS" | "METAFILEDEFAULTSREPLACEMENT" => make(1, 16),
        "ENDMFDEFAULTS" => make(1, 16),

        "SCALEMODE" | "SCALINGMODE" => make(2, 1),
        "COLRMODE" | "COLOURSELECTIONMODE" | "COLORSELECTIONMODE" => make(2, 2),
        "LINEWIDTHMODE" | "LINEWIDTHSPECIFICATIONMODE" => make(2, 3),
        "MARKERSIZEMODE" | "MARKERSIZESPECIFICATIONMODE" => make(2, 4),
        "EDGEWIDTHMODE" | "EDGEWIDTHSPECIFICATIONMODE" => make(2, 5),
        "VDCEXT" | "VDCEXTENT" => make(2, 6),
        "BACKCOLR" | "BACKGROUNDCOLOUR" | "BACKGROUNDCOLOR" => make(2, 7),
        "DEVVP" | "DEVICEVIEWPORT" | "DEVVIEWPORT" => make(2, 8),
        "DEVVPMODE" | "DEVICEVIEWPORTSPECIFICATIONMODE" => make(2, 9),
        "DEVVPMAP" | "DEVICEVIEWPORTMAPPING" => make(2, 10),
        "LINEREP" | "LINEREPRESENTATION" => make(2, 11),
        "MARKERREP" | "MARKERREPRESENTATION" => make(2, 12),
        "TEXTREP" | "TEXTREPRESENTATION" => make(2, 13),
        "FILLREP" | "FILLREPRESENTATION" => make(2, 14),
        "EDGEREP" | "EDGEREPRESENTATION" => make(2, 15),
        "INTSTYLEHATCH" | "INTERIORSTYLEFORHATCHING" | "HATCHSTYLEDEF" => make(2, 16),
        "INTSTYLEGEOPAT" | "INTERIORSTYLEFORGEOMETRICPATTERN" | "GEOPATDEF" => make(2, 17),
        "PATTABLE" | "PATTERNTABLE" => make(2, 18),
        "SYMBOLLIBLIST" | "SYMBOLLIBRARYLIST" | "SYMBOLLIST" => make(2, 19),
        "PICTUREDIR" | "PICTUREDIRECTORY" => make(2, 20),

        "VDCINTEGERPREC" | "VDCINTEGERPRECISION" => make(3, 1),
        "VDCREALPREC" | "VDCREALPRECISION" => make(3, 2),
        "AUXCOLR" | "AUXILIARYCOLOUR" | "AUXILIARYCOLOR" => make(3, 3),
        "TRANSPARENCY" => make(3, 4),
        "CLIPRECT" | "CLIPRECTANGLE" => make(3, 5),
        "CLIP" | "CLIPINDICATOR" => make(3, 6),
        "LINECLIPMODE" | "LINECLIPPINGMODE" => make(3, 7),
        "MARKERCLIPMODE" | "MARKERCLIPPINGMODE" => make(3, 8),
        "EDGECLIPMODE" | "EDGECLIPPINGMODE" => make(3, 9),
        "NEWREGION" => make(3, 10),
        "SAVEPRIMCONT" | "SAVEPRIMITIVECONTEXT" => make(3, 11),
        "RESPRIMCONT" | "RESTOREPRIMITIVECONTEXT" => make(3, 12),

        "LINE" | "POLYLINE" => make(4, 1),
        "INCRLINE" | "INCRPOLYLINE" => incr(4, 1),
        "DISJTLINE" | "DISJOINTPOLYLINE" => make(4, 2),
        "INCRDISJTLINE" | "INCRDISJOINTPOLYLINE" => incr(4, 2),
        "MARKER" | "POLYMARKER" => make(4, 3),
        "INCRMARKER" | "INCRPOLYMARKER" => incr(4, 3),
        "TEXT" => make(4, 4),
        "RESTRTEXT" | "RESTRICTEDTEXT" => make(4, 5),
        "APNDTEXT" | "APPENDTEXT" => make(4, 6),
        "POLYGON" => make(4, 7),
        "INCRPOLYGON" => incr(4, 7),
        "POLYGONSET" => make(4, 8),
        "INCRPOLYGONSET" => incr(4, 8),
        "CELLARRAY" => make(4, 9),
        "GDP" | "GENERALIZEDDRAWINGPRIMITIVE" => make(4, 10),
        "RECT" | "RECTANGLE" => make(4, 11),
        "CIRCLE" => make(4, 12),
        "ARC3PT" | "CIRCULARARC3POINT" => make(4, 13),
        "ARC3PTCLOSE" | "CIRCULARARC3POINTCLOSE" => make(4, 14),
        "ARCCTR" | "CIRCULARARCCENTRE" | "CIRCULARARCCENTER" => make(4, 15),
        "ARCCTRCLOSE" | "CIRCULARARCCENTRECLOSE" | "CIRCULARARCCENTERCLOSE" => make(4, 16),
        "ELLIPSE" => make(4, 17),
        "ELLIPARC" | "ELLIPTICALARC" => make(4, 18),
        "ELLIPARCCLOSE" | "ELLIPTICALARCCLOSE" => make(4, 19),

        "LINEINDEX" | "LINEBUNDLEINDEX" => make(5, 1),
        "LINETYPE" => make(5, 2),
        "LINEWIDTH" => make(5, 3),
        "LINECOLR" | "LINECOLOUR" | "LINECOLOR" => make(5, 4),
        "MARKERINDEX" | "MARKERBUNDLEINDEX" => make(5, 5),
        "MARKERTYPE" => make(5, 6),
        "MARKERSIZE" => make(5, 7),
        "MARKERCOLR" | "MARKERCOLOUR" | "MARKERCOLOR" => make(5, 8),
        "TEXTINDEX" | "TEXTBUNDLEINDEX" => make(5, 9),
        "TEXTFONTINDEX" => make(5, 10),
        "TEXTPREC" | "TEXTPRECISION" => make(5, 11),
        "CHAREXPAN" | "CHARACTEREXPANSIONFACTOR" => make(5, 12),
        "CHARSPACE" | "CHARACTERSPACING" => make(5, 13),
        "TEXTCOLR" | "TEXTCOLOUR" | "TEXTCOLOR" => make(5, 14),
        "CHARHEIGHT" | "CHARACTERHEIGHT" => make(5, 15),
        "CHARORI" | "CHARACTERORIENTATION" => make(5, 16),
        "TEXTPATH" => make(5, 17),
        "TEXTALIGN" | "TEXTALIGNMENT" => make(5, 18),
        "CHARSETINDEX" | "CHARACTERSETINDEX" => make(5, 19),
        "ALTCHARSETINDEX" | "ALTERNATECHARACTERSETINDEX" => make(5, 20),
        "FILLINDEX" | "FILLBUNDLEINDEX" => make(5, 21),
        "INTSTYLE" | "INTERIORSTYLE" => make(5, 22),
        "FILLCOLR" | "FILLCOLOUR" | "FILLCOLOR" => make(5, 23),
        "HATCHINDEX" => make(5, 24),
        "PATINDEX" | "PATTERNINDEX" => make(5, 25),
        "EDGEINDEX" | "EDGEBUNDLEINDEX" => make(5, 26),
        "EDGETYPE" => make(5, 27),
        "EDGEWIDTH" => make(5, 28),
        "EDGECOLR" | "EDGECOLOUR" | "EDGECOLOR" => make(5, 29),
        "EDGEVIS" | "EDGEVISIBILITY" => make(5, 30),

        "ESCAPE" => make(6, 1),
        "MESSAGE" => make(7, 1),
        "APPLDATA" | "APPLICATIONDATA" => make(7, 2),
        _ => None,
    }
}

/// The canonical clear-text element name for an element, used by the
/// serializer. Unknown elements have no clear-text name.
pub fn canonical_name(class: u8, id: u8) -> Option<&'static str> {
    Some(match (class, id) {
        (0, 0) => "NOOP",
        (0, 1) => "BEGMF",
        (0, 2) => "ENDMF",
        (0, 3) => "BEGPIC",
        (0, 4) => "BEGPICBODY",
        (0, 5) => "ENDPIC",
        (0, 6) => "BEGSEG",
        (0, 7) => "ENDSEG",
        (0, 8) => "BEGFIG",
        (0, 9) => "ENDFIG",
        (0, 12) => "BEGCOMPOLINE",
        (0, 13) => "ENDCOMPOLINE",
        (0, 14) => "BEGCOMPOTEXTPATH",
        (0, 15) => "ENDCOMPOTEXTPATH",
        (0, 16) => "BEGSYMBOLINSTANCE",
        (0, 17) => "ENDSYMBOLINSTANCE",
        (1, 1) => "MFVERSION",
        (1, 2) => "MFDESC",
        (1, 3) => "VDCTYPE",
        (1, 4) => "INTEGERPREC",
        (1, 5) => "REALPREC",
        (1, 6) => "INDEXPREC",
        (1, 7) => "COLRPREC",
        (1, 8) => "MAXCOLRINDEX",
        (1, 9) => "COLRVALUEEXT",
        (1, 10) => "FONTLIST",
        (1, 11) => "CHARSETLIST",
        (1, 12) => "CHARCODING",
        (1, 13) => "NAMEPREC",
        (1, 14) => "MAXVDCEXT",
        (1, 15) => "MFELEMLIST",
        (1, 16) => "BEGMFDEFAULTS",
        (2, 1) => "SCALEMODE",
        (2, 2) => "COLRMODE",
        (2, 3) => "LINEWIDTHMODE",
        (2, 4) => "MARKERSIZEMODE",
        (2, 5) => "EDGEWIDTHMODE",
        (2, 6) => "VDCEXT",
        (2, 7) => "BACKCOLR",
        (2, 8) => "DEVVP",
        (2, 9) => "DEVVPMODE",
        (2, 10) => "DEVVPMAP",
        (2, 11) => "LINEREP",
        (2, 12) => "MARKERREP",
        (2, 13) => "TEXTREP",
        (2, 14) => "FILLREP",
        (2, 15) => "EDGEREP",
        (2, 16) => "INTSTYLEHATCH",
        (2, 17) => "INTSTYLEGEOPAT",
        (2, 18) => "PATTABLE",
        (2, 19) => "SYMBOLLIBLIST",
        (2, 20) => "PICTUREDIR",
        (3, 1) => "VDCINTEGERPREC",
        (3, 2) => "VDCREALPREC",
        (3, 3) => "AUXCOLR",
        (3, 4) => "TRANSPARENCY",
        (3, 5) => "CLIPRECT",
        (3, 6) => "CLIP",
        (3, 7) => "LINECLIPMODE",
        (3, 8) => "MARKERCLIPMODE",
        (3, 9) => "EDGECLIPMODE",
        (3, 10) => "NEWREGION",
        (3, 11) => "SAVEPRIMCONT",
        (3, 12) => "RESPRIMCONT",
        (4, 1) => "LINE",
        (4, 2) => "DISJTLINE",
        (4, 3) => "MARKER",
        (4, 4) => "TEXT",
        (4, 5) => "RESTRTEXT",
        (4, 6) => "APNDTEXT",
        (4, 7) => "POLYGON",
        (4, 8) => "POLYGONSET",
        (4, 9) => "CELLARRAY",
        (4, 10) => "GDP",
        (4, 11) => "RECT",
        (4, 12) => "CIRCLE",
        (4, 13) => "ARC3PT",
        (4, 14) => "ARC3PTCLOSE",
        (4, 15) => "ARCCTR",
        (4, 16) => "ARCCTRCLOSE",
        (4, 17) => "ELLIPSE",
        (4, 18) => "ELLIPARC",
        (4, 19) => "ELLIPARCCLOSE",
        (5, 1) => "LINEINDEX",
        (5, 2) => "LINETYPE",
        (5, 3) => "LINEWIDTH",
        (5, 4) => "LINECOLR",
        (5, 5) => "MARKERINDEX",
        (5, 6) => "MARKERTYPE",
        (5, 7) => "MARKERSIZE",
        (5, 8) => "MARKERCOLR",
        (5, 9) => "TEXTINDEX",
        (5, 10) => "TEXTFONTINDEX",
        (5, 11) => "TEXTPREC",
        (5, 12) => "CHAREXPAN",
        (5, 13) => "CHARSPACE",
        (5, 14) => "TEXTCOLR",
        (5, 15) => "CHARHEIGHT",
        (5, 16) => "CHARORI",
        (5, 17) => "TEXTPATH",
        (5, 18) => "TEXTALIGN",
        (5, 19) => "CHARSETINDEX",
        (5, 20) => "ALTCHARSETINDEX",
        (5, 21) => "FILLINDEX",
        (5, 22) => "INTSTYLE",
        (5, 23) => "FILLCOLR",
        (5, 24) => "HATCHINDEX",
        (5, 25) => "PATINDEX",
        (5, 26) => "EDGEINDEX",
        (5, 27) => "EDGETYPE",
        (5, 28) => "EDGEWIDTH",
        (5, 29) => "EDGECOLR",
        (5, 30) => "EDGEVIS",
        (6, 1) => "ESCAPE",
        (7, 1) => "MESSAGE",
        (7, 2) => "APPLDATA",
        _ => return None,
    })
}

fn normalized(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_' && *c != '$' && !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Map an enumerated value name to its numeric value for a vocabulary.
pub fn vocabulary_value(vocabulary: Vocabulary, name: &str) -> Option<i64> {
    let key = normalized(name);
    Some(match vocabulary {
        Vocabulary::CodingAnnouncers => match key.as_str() {
            "BASIC7BIT" => 0,
            "BASIC8BIT" => 1,
            "EXTD7BIT" | "EXTENDED7BIT" => 2,
            "EXTD8BIT" | "EXTENDED8BIT" => 3,
            _ => return None,
        },
        Vocabulary::ColourSelectionModes => match key.as_str() {
            "INDEXED" => 0,
            "DIRECT" => 1,
            _ => return None,
        },
        Vocabulary::InteriorStyles => match key.as_str() {
            "HOLLOW" => 0,
            "SOLID" => 1,
            "PAT" | "PATTERN" => 2,
            "HATCH" => 3,
            "EMPTY" => 4,
            "GEOMETRIC" | "GEOPAT" | "GEOMETRICPATTERN" => 5,
            "INTERPOLATED" | "INTERP" => 6,
            _ => return None,
        },
        Vocabulary::OnOff => match key.as_str() {
            "OFF" => 0,
            "ON" => 1,
            _ => return None,
        },
        Vocabulary::ScalingModes => match key.as_str() {
            "ABSTRACT" => 0,
            "METRIC" => 1,
            _ => return None,
        },
        Vocabulary::SpecificationModes => match key.as_str() {
            "ABSOLUTE" | "ABS" => 0,
            "SCALED" => 1,
            "FRACTIONAL" | "FRACTION" => 2,
            "MILLIMETRE" | "MILLIMETER" | "METRIC" => 3,
            _ => return None,
        },
        Vocabulary::TextPaths => match key.as_str() {
            "RIGHT" => 0,
            "LEFT" => 1,
            "UP" => 2,
            "DOWN" => 3,
            _ => return None,
        },
        Vocabulary::TextPrecisions => match key.as_str() {
            "STRING" => 0,
            "CHAR" | "CHARACTER" => 1,
            "STROKE" => 2,
            _ => return None,
        },
        Vocabulary::VdcTypes => match key.as_str() {
            "INTEGER" => 0,
            "REAL" => 1,
            _ => return None,
        },
    })
}

/// The canonical clear-text name for an enumerated value.
pub fn vocabulary_name(vocabulary: Vocabulary, value: i64) -> Option<&'static str> {
    Some(match vocabulary {
        Vocabulary::CodingAnnouncers => match value {
            0 => "BASIC7BIT",
            1 => "BASIC8BIT",
            2 => "EXTD7BIT",
            3 => "EXTD8BIT",
            _ => return None,
        },
        Vocabulary::ColourSelectionModes => match value {
            0 => "INDEXED",
            1 => "DIRECT",
            _ => return None,
        },
        Vocabulary::InteriorStyles => match value {
            0 => "HOLLOW",
            1 => "SOLID",
            2 => "PATTERN",
            3 => "HATCH",
            4 => "EMPTY",
            5 => "GEOMETRIC",
            6 => "INTERPOLATED",
            _ => return None,
        },
        Vocabulary::OnOff => match value {
            0 => "OFF",
            1 => "ON",
            _ => return None,
        },
        Vocabulary::ScalingModes => match value {
            0 => "ABSTRACT",
            1 => "METRIC",
            _ => return None,
        },
        Vocabulary::SpecificationModes => match value {
            0 => "ABSOLUTE",
            1 => "SCALED",
            2 => "FRACTIONAL",
            3 => "MILLIMETRE",
            _ => return None,
        },
        Vocabulary::TextPaths => match value {
            0 => "RIGHT",
            1 => "LEFT",
            2 => "UP",
            3 => "DOWN",
            _ => return None,
        },
        Vocabulary::TextPrecisions => match value {
            0 => "STRING",
            1 => "CHAR",
            2 => "STROKE",
            _ => return None,
        },
        Vocabulary::VdcTypes => match value {
            0 => "INTEGER",
            1 => "REAL",
            _ => return None,
        },
    })
}

/// Text alignment vocabularies are not in the catalogue vocabulary set;
/// they map names to the integer values the binary element carries.
pub fn horizontal_alignment(name: &str) -> Option<i64> {
    Some(match normalized(name).as_str() {
        "NORMHORIZ" | "NORMAL" => 0,
        "LEFT" => 1,
        "CTR" | "CENTRE" | "CENTER" => 2,
        "RIGHT" => 3,
        "CONTHORIZ" | "CONTINUOUS" => 4,
        _ => return None,
    })
}

pub fn horizontal_alignment_name(value: i64) -> Option<&'static str> {
    Some(match value {
        0 => "NORMHORIZ",
        1 => "LEFT",
        2 => "CTR",
        3 => "RIGHT",
        4 => "CONTHORIZ",
        _ => return None,
    })
}

pub fn vertical_alignment(name: &str) -> Option<i64> {
    Some(match normalized(name).as_str() {
        "NORMVERT" | "NORMAL" => 0,
        "TOP" => 1,
        "CAP" => 2,
        "HALF" => 3,
        "BASE" => 4,
        "BOTTOM" => 5,
        "CONTVERT" | "CONTINUOUS" => 6,
        _ => return None,
    })
}

pub fn vertical_alignment_name(value: i64) -> Option<&'static str> {
    Some(match value {
        0 => "NORMVERT",
        1 => "TOP",
        2 => "CAP",
        3 => "HALF",
        4 => "BASE",
        5 => "BOTTOM",
        6 => "CONTVERT",
        _ => return None,
    })
}

/// Edge flags of a POLYGON SET vertex.
pub fn edge_flag(name: &str) -> Option<i64> {
    Some(match normalized(name).as_str() {
        "INVIS" | "INVISIBLE" => 0,
        "VIS" | "VISIBLE" => 1,
        "CLOSEINVIS" | "CLOSEINVISIBLE" => 2,
        "CLOSEVIS" | "CLOSEVISIBLE" => 3,
        _ => return None,
    })
}

pub fn edge_flag_name(value: i64) -> Option<&'static str> {
    Some(match value {
        0 => "INVIS",
        1 => "VIS",
        2 => "CLOSEINVIS",
        3 => "CLOSEVIS",
        _ => return None,
    })
}

/// Close type of a closed arc: PIE (0) or CHORD (1).
pub fn close_type(name: &str) -> Option<i64> {
    Some(match normalized(name).as_str() {
        "PIE" => 0,
        "CHORD" => 1,
        _ => return None,
    })
}

pub fn close_type_name(value: i64) -> Option<&'static str> {
    Some(match value {
        0 => "PIE",
        1 => "CHORD",
        _ => return None,
    })
}

/// Character set designator names of the CHARACTER SET LIST element.
pub fn charset_designator(name: &str) -> Option<i64> {
    Some(match normalized(name).as_str() {
        "STD94" | "ISO646" => 1,
        "STD96" => 2,
        "STD94MULTIBYTE" => 3,
        "STD96MULTIBYTE" => 4,
        "COMPLETECODE" => 5,
        _ => return None,
    })
}

pub fn charset_designator_name(value: i64) -> Option<&'static str> {
    Some(match value {
        1 => "STD94",
        2 => "STD96",
        3 => "STD94MULTIBYTE",
        4 => "STD96MULTIBYTE",
        5 => "COMPLETECODE",
        _ => return None,
    })
}

/// Device viewport mapping enumerated values.
pub fn viewport_mapping(name: &str) -> Option<i64> {
    Some(match normalized(name).as_str() {
        "NOTFORCED" => 0,
        "FORCED" => 1,
        _ => return None,
    })
}

pub fn viewport_mapping_name(value: i64) -> Option<&'static str> {
    Some(match value {
        0 => "NOTFORCED",
        1 => "FORCED",
        _ => return None,
    })
}

pub fn viewport_alignment(name: &str) -> Option<i64> {
    Some(match normalized(name).as_str() {
        "LEFT" | "BOTTOM" | "MIN" => 0,
        "CENTRE" | "CENTER" | "CTR" => 1,
        "RIGHT" | "TOP" | "MAX" => 2,
        _ => return None,
    })
}

pub fn viewport_alignment_name(value: i64) -> Option<&'static str> {
    Some(match value {
        0 => "LEFT",
        1 => "CENTRE",
        2 => "RIGHT",
        _ => return None,
    })
}

pub fn viewport_vertical_name(value: i64) -> Option<&'static str> {
    Some(match value {
        0 => "BOTTOM",
        1 => "CENTRE",
        2 => "TOP",
        _ => return None,
    })
}

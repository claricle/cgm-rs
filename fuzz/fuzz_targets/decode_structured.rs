#![no_main]

//! Structure-aware fuzzing of the binary element framing.
//!
//! Byte-level mutation rarely survives CGM's framing: one flipped bit in a
//! header word or a partition word desynchronises every element after it.
//! This target keeps the input element-shaped. Its custom mutator splits the
//! input (a cgm-testsuite fixture or an earlier discovery) into framed
//! elements, mutates whole elements and their framing fields, and frames the
//! result again:
//!
//! - class and id pairs taken from the 116-element catalogue;
//! - short-form lengths and partition words that disagree with the octets
//!   that follow them;
//! - partitioned long-form chains with wrong continuation bits;
//! - spliced, duplicated, dropped and reordered elements, so precision
//!   switches and delimiters arrive in an order the state rules forbid;
//! - parameter octets mutated inside otherwise valid framing.
//!
//! The target parses inside `catch_unwind`. A typed `ParseError` is an
//! accepted outcome; a panic is a bug. A successful parse must also keep the
//! framing invariants: byte-identical round trip, contiguous element spans,
//! partitions inside their element, and parameter octets bounded by the
//! input size. The parameters are then walked with the precision readers,
//! with precision state carried across elements, so hostile widths set by
//! one element reach the readers of the next.

use claricle_cgm::catalogue::{DecodeKind, INVENTORY};
use claricle_cgm::framing::{
    read_partition, read_signed, ElementHeader, CONTINUATION, LONG_FORM, PARTITION_LENGTH,
};
use claricle_cgm::{name_for, spec_for, Document, Precision, PrecisionState};
use libfuzzer_sys::{fuzz_crossover, fuzz_mutator, fuzz_target};
use std::panic::catch_unwind;

/// The largest parameter list one mutation grows an element to.
const MAX_PARAMS: usize = 4096;

fuzz_target!(|data: &[u8]| {
    // Fail outside the catch so libFuzzer records the crashing input.
    catch_unwind(|| check(data)).expect("structured CGM decode panicked");
});

fn check(data: &[u8]) {
    let Ok(document) = Document::parse(data) else {
        // A typed parse error is the accepted outcome for malformed framing.
        return;
    };
    let input = document.to_bytes();
    assert_eq!(input, data, "the round trip is not byte-identical");

    let elements = document.elements();
    // Every element spends at least its two-octet header.
    assert!(
        elements.len() <= data.len() / 2,
        "{} elements framed from {} octets",
        elements.len(),
        data.len()
    );

    let mut state = PrecisionState::default();
    let mut cursor = 0usize;
    let mut params_total = 0usize;
    for element in elements {
        assert_eq!(element.span.offset, cursor, "element spans are not contiguous");
        let end = element.span.offset + element.span.len;
        assert!(end <= data.len(), "element span runs past the input");
        for partition in &element.partitions {
            assert!(
                partition.offset >= element.span.offset + 2
                    && partition.offset + partition.len <= end,
                "a partition lies outside its element"
            );
        }
        let params = element.params(input);
        params_total += params.len();
        assert!(
            params_total <= data.len(),
            "parameter octets exceed the input size"
        );
        let _ = name_for(element.class, element.id);
        if let Some(spec) = spec_for(element.class, element.id) {
            decode(&mut state, spec.kind, element.class, element.id, &params, cursor);
        }
        cursor = end;
    }
    assert_eq!(cursor, data.len(), "the elements do not cover the input");
}

/// Walk an element's parameters with the precision readers. Precision
/// elements change the state for every element after them; widths of zero
/// or above eight octets are kept on purpose, because the readers must
/// answer them with a typed error.
fn decode(
    state: &mut PrecisionState,
    kind: DecodeKind,
    class: u8,
    id: u8,
    params: &[u8],
    offset: usize,
) {
    match kind {
        DecodeKind::Precision => {
            if let Ok(bits) = state.read_int(params, offset) {
                let width = (bits / 8) as u8;
                match (class, id) {
                    (1, 4) | (3, 1) => state.integer_bytes = width,
                    (1, 6) => state.index_bytes = width,
                    (1, 7) => state.colour_bytes = width,
                    _ => {}
                }
            }
        }
        DecodeKind::RealPrecision => {
            let Ok(form) = read_signed(params, 2, offset) else {
                return;
            };
            let width = usize::from(state.integer_bytes);
            let exponent = params
                .get(2..)
                .and_then(|rest| state.read_int(rest, offset).ok());
            let fraction = params
                .get(2 + width..)
                .and_then(|rest| state.read_int(rest, offset).ok());
            state.real = match (form, exponent, fraction) {
                (0, Some(9), _) => Precision::Float32,
                (0, Some(12), _) => Precision::Float64,
                (1, Some(16), _) => Precision::Fixed16_16,
                (1, Some(32), _) => Precision::Fixed32_32,
                _ => state.real,
            };
        }
        _ => walk(state, kind, params, offset),
    }
}

fn walk(state: &PrecisionState, kind: DecodeKind, params: &[u8], offset: usize) {
    let real_width = match state.real {
        Precision::Fixed16_16 | Precision::Float32 => 4,
        Precision::Fixed32_32 | Precision::Float64 => 8,
    };
    let mut position = 0usize;
    while let Some(rest) = params.get(position..).filter(|rest| !rest.is_empty()) {
        let (read, width) = match kind {
            DecodeKind::Index => (
                state.read_index(rest, offset).is_ok(),
                state.index_bytes,
            ),
            DecodeKind::Colour => (
                state.read_colour(rest, offset).is_ok(),
                state.colour_bytes,
            ),
            DecodeKind::ColourIndex => (
                state.read_colour_index(rest, offset).is_ok(),
                state.colour_index_bytes,
            ),
            DecodeKind::Real
            | DecodeKind::LineSize
            | DecodeKind::EdgeSize
            | DecodeKind::MarkerSize => (state.read_real(rest, offset).is_ok(), real_width),
            _ => (state.read_int(rest, offset).is_ok(), state.integer_bytes),
        };
        if !read || width == 0 {
            break;
        }
        position += usize::from(width);
    }
}

/// One parameter partition. `declared` is the length the partition word
/// (or the short-form header) states, which mutations may set apart from
/// the octets that follow.
#[derive(Clone)]
struct Part {
    data: Vec<u8>,
    declared: u16,
    continues: bool,
}

#[derive(Clone)]
enum Item {
    Element {
        class: u8,
        id: u8,
        long: bool,
        parts: Vec<Part>,
    },
    /// Octets the framing could not split, kept as they are.
    Tail(Vec<u8>),
}

/// Split `bytes` into framed elements, keeping any unframeable rest as a tail.
fn decompose(bytes: &[u8]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        match element_at(bytes, cursor) {
            Some((item, next)) => {
                items.push(item);
                cursor = next;
            }
            None => {
                items.push(Item::Tail(bytes[cursor..].to_vec()));
                break;
            }
        }
    }
    items
}

fn element_at(bytes: &[u8], cursor: usize) -> Option<(Item, usize)> {
    let header = ElementHeader::decode(&bytes[cursor..], cursor).ok()?;
    let mut parts = Vec::new();
    let next = if header.long_form {
        let mut position = cursor + 2;
        loop {
            let (partition, next) = read_partition(bytes, cursor, position).ok()?;
            let span = partition.data;
            parts.push(Part {
                data: bytes[span.offset..span.offset + span.len].to_vec(),
                declared: span.len as u16,
                continues: partition.continues,
            });
            position = next;
            if !partition.continues {
                break position;
            }
        }
    } else {
        let length = usize::from(header.length);
        let end = cursor + 2 + length + length % 2;
        if end > bytes.len() {
            return None;
        }
        parts.push(Part {
            data: bytes[cursor + 2..cursor + 2 + length].to_vec(),
            declared: length as u16,
            continues: false,
        });
        end
    };
    Some((
        Item::Element {
            class: header.class,
            id: header.id,
            long: header.long_form,
            parts,
        },
        next,
    ))
}

/// Frame the items again, writing each declared length as it stands.
fn encode(items: &[Item]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::Tail(bytes) => out.extend_from_slice(bytes),
            Item::Element {
                class,
                id,
                long,
                parts,
            } => {
                let length = if *long {
                    LONG_FORM
                } else {
                    parts.first().map_or(0, |part| part.declared & 0x1F)
                };
                let header =
                    (u16::from(*class & 0x0F) << 12) | (u16::from(*id & 0x7F) << 5) | length;
                out.extend_from_slice(&header.to_be_bytes());
                for part in parts {
                    if *long {
                        let flag = if part.continues { CONTINUATION } else { 0 };
                        let word = (part.declared & PARTITION_LENGTH) | flag;
                        out.extend_from_slice(&word.to_be_bytes());
                    }
                    out.extend_from_slice(&part.data);
                    if part.data.len() % 2 == 1 {
                        out.push(0x00);
                    }
                }
            }
        }
    }
    out
}

/// A consistent framing of `data`: short form up to 30 octets, else one
/// long-form partition per 32,767 octets.
fn framed(class: u8, id: u8, data: Vec<u8>) -> Item {
    if data.len() <= 30 {
        return Item::Element {
            class,
            id,
            long: false,
            parts: vec![Part {
                declared: data.len() as u16,
                data,
                continues: false,
            }],
        };
    }
    let chunks: Vec<&[u8]> = data.chunks(usize::from(PARTITION_LENGTH)).collect();
    let last = chunks.len() - 1;
    let parts = chunks
        .iter()
        .enumerate()
        .map(|(index, chunk)| Part {
            data: chunk.to_vec(),
            declared: chunk.len() as u16,
            continues: index < last,
        })
        .collect();
    Item::Element {
        class,
        id,
        long: true,
        parts,
    }
}

fn params_of(parts: &[Part]) -> Vec<u8> {
    parts.iter().flat_map(|part| part.data.iter().copied()).collect()
}

/// splitmix64: the mutator stays deterministic for a given libFuzzer seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value in `0..n`, or 0 when `n` is 0.
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
}

fn element_indices(items: &[Item]) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(item, Item::Element { .. }))
        .map(|(index, _)| index)
        .collect()
}

fn pick_element(items: &[Item], rng: &mut Rng) -> Option<usize> {
    let indices = element_indices(items);
    if indices.is_empty() {
        None
    } else {
        Some(indices[rng.below(indices.len())])
    }
}

fn mutate(items: &mut Vec<Item>, rng: &mut Rng) {
    let len = items.len();
    match rng.below(12) {
        // Duplicate an element somewhere else in the stream.
        0 if len > 0 => {
            let copy = items[rng.below(len)].clone();
            items.insert(rng.below(len + 1), copy);
        }
        // Drop an element.
        1 if len > 0 => {
            items.remove(rng.below(len));
        }
        // Swap two elements.
        2 if len > 1 => {
            let (a, b) = (rng.below(len), rng.below(len));
            items.swap(a, b);
        }
        // Move one element to another position.
        3 if len > 1 => {
            let item = items.remove(rng.below(len));
            let at = rng.below(items.len() + 1);
            items.insert(at, item);
        }
        // Give an element another catalogue class and id.
        4 => {
            if let Some(index) = pick_element(items, rng) {
                if let Item::Element { class, id, .. } = &mut items[index] {
                    let spec = &INVENTORY[rng.below(INVENTORY.len())];
                    *class = spec.class;
                    *id = spec.id;
                }
            }
        }
        // Insert a fresh, correctly framed catalogue element.
        5 => {
            let spec = &INVENTORY[rng.below(INVENTORY.len())];
            let size = rng.below(48);
            let item = framed(spec.class, spec.id, rng.bytes(size));
            items.insert(rng.below(len + 1), item);
        }
        // Declare a length that disagrees with the octets that follow.
        6 => {
            if let Some(index) = pick_element(items, rng) {
                if let Item::Element { parts, long, .. } = &mut items[index] {
                    let at = rng.below(parts.len());
                    if let Some(part) = parts.get_mut(at) {
                        let actual = part.data.len() as u16;
                        let limit = if *long { PARTITION_LENGTH } else { 31 };
                        part.declared = match rng.below(5) {
                            0 => 0,
                            1 => actual.saturating_add(1),
                            2 => actual.saturating_sub(1),
                            3 => limit,
                            _ => rng.next() as u16 % (limit + 1),
                        };
                    }
                }
            }
        }
        // Break the continuation chain of a long-form element.
        7 => {
            if let Some(index) = pick_element(items, rng) {
                if let Item::Element { parts, long, .. } = &mut items[index] {
                    *long = true;
                    let at = rng.below(parts.len());
                    if let Some(part) = parts.get_mut(at) {
                        part.continues = !part.continues;
                    }
                }
            }
        }
        // Reframe an element in the other form, or as several partitions.
        8 => {
            if let Some(index) = pick_element(items, rng) {
                if let Item::Element {
                    class, id, parts, ..
                } = &items[index]
                {
                    let (class, id, data) = (*class, *id, params_of(parts));
                    let count = 1 + rng.below(4);
                    let step = data.len().div_ceil(count).max(1);
                    let chunks: Vec<&[u8]> = data.chunks(step).collect();
                    let last = chunks.len().saturating_sub(1);
                    let mut split: Vec<Part> = chunks
                        .iter()
                        .enumerate()
                        .map(|(at, chunk)| Part {
                            data: chunk.to_vec(),
                            declared: chunk.len() as u16,
                            continues: at < last,
                        })
                        .collect();
                    if split.is_empty() {
                        split.push(Part {
                            data: Vec::new(),
                            declared: 0,
                            continues: false,
                        });
                    }
                    items[index] = if rng.below(2) == 0 && data.len() <= 30 {
                        framed(class, id, data)
                    } else {
                        Item::Element {
                            class,
                            id,
                            long: true,
                            parts: split,
                        }
                    };
                }
            }
        }
        // Mutate the parameter octets inside otherwise valid framing.
        9 => {
            if let Some(index) = pick_element(items, rng) {
                if let Item::Element {
                    class, id, parts, ..
                } = &items[index]
                {
                    let (class, id) = (*class, *id);
                    let mut buffer = params_of(parts);
                    let size = buffer.len();
                    let room = (size * 2 + 16).min(MAX_PARAMS).max(size);
                    buffer.resize(room, 0);
                    let size = libfuzzer_sys::fuzzer_mutate(&mut buffer, size, room);
                    buffer.truncate(size);
                    items[index] = framed(class, id, buffer);
                }
            }
        }
        // Cut an element short, leaving the rest of the stream after it.
        10 if len > 0 => {
            let at = rng.below(len);
            let bytes = encode(&items[at..=at]);
            let cut = rng.below(bytes.len());
            items[at] = Item::Tail(bytes[..cut].to_vec());
        }
        // Insert a precision switch with a hostile width.
        11 => {
            let (class, id) = [(1, 4), (1, 6), (1, 7), (1, 13), (3, 1)][rng.below(5)];
            let bits: i16 = [0, 8, 16, 24, 32, 64, 72, 128, -8, rng.next() as i16][rng.below(10)];
            let item = framed(class, id, bits.to_be_bytes().to_vec());
            items.insert(rng.below(len + 1), item);
        }
        _ => {}
    }
}

fuzz_mutator!(|data: &mut [u8], size: usize, max_size: usize, seed: u32| {
    let mut rng = Rng(u64::from(seed));
    // A share of plain byte mutations keeps libFuzzer's own search in play.
    if rng.below(8) == 0 {
        return libfuzzer_sys::fuzzer_mutate(data, size, max_size);
    }
    let mut items = decompose(&data[..size]);
    for _ in 0..=rng.below(4) {
        mutate(&mut items, &mut rng);
    }
    let bytes = encode(&items);
    let len = bytes.len().min(max_size);
    data[..len].copy_from_slice(&bytes[..len]);
    len
});

fuzz_crossover!(|data1: &[u8], data2: &[u8], out: &mut [u8], seed: u32| {
    // Splice a run of whole elements from the second input into the first.
    let mut rng = Rng(u64::from(seed));
    let first = decompose(data1);
    let second = decompose(data2);
    let at = rng.below(first.len() + 1);
    let start = rng.below(second.len() + 1);
    let end = start + rng.below(second.len() - start + 1);
    let mut items = first[..at].to_vec();
    items.extend_from_slice(&second[start..end]);
    items.extend_from_slice(&first[at..]);
    let bytes = encode(&items);
    let len = bytes.len().min(out.len());
    out[..len].copy_from_slice(&bytes[..len]);
    len
});

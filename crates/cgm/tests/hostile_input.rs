use eikogram_cgm::{Document, ParseError};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct CountAllocations;

thread_local! {
    // Count only the parsing thread, excluding fixture construction and assertions.
    static REQUESTED: Cell<Option<usize>> = const { Cell::new(None) };
}

#[global_allocator]
static ALLOCATOR: CountAllocations = CountAllocations;

// SAFETY: All allocations and frees use System with the original layout.
// The default realloc and alloc_zeroed also go through alloc.
unsafe impl GlobalAlloc for CountAllocations {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = REQUESTED.try_with(|count| {
            if let Some(bytes) = count.get() {
                count.set(Some(bytes.saturating_add(layout.size())));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn assert_rejected(input: &[u8], expected: ParseError, budget: usize) {
    REQUESTED.set(Some(0));
    let result = Document::parse(input);
    let requested = REQUESTED.take().unwrap();
    assert_eq!(result.unwrap_err(), expected);
    assert!(
        requested <= budget,
        "requested {requested} bytes, budget {budget}"
    );
}

#[test]
fn truncated_header_after_a_complete_element() {
    assert_rejected(
        &[0x00, 0x20, 0x10],
        ParseError::UnexpectedEof {
            offset: 2,
            needed: "an element header",
        },
        1024,
    );
}

#[test]
fn maximum_partition_length_does_not_reserve_the_declared_payload() {
    for word in [0x7f, 0xff] {
        assert_rejected(
            &[0x40, 0x3f, word, 0xff],
            ParseError::TruncatedParameters {
                offset: 0,
                declared: 32_767,
            },
            1024,
        );
    }
}

#[test]
fn long_continuation_chain_requires_a_final_partition_word() {
    // Binary framing is flat. Each empty partition promises another word.
    let mut input = vec![0x40, 0x3f];
    input.extend([0x80, 0x00].repeat(16_384));
    assert_rejected(
        &input,
        ParseError::TruncatedParameters {
            offset: 0,
            declared: 2,
        },
        1024 * 1024,
    );
}

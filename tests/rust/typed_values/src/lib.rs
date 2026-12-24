//! Boundary fixtures for the checked Rust binding layer: counted drops, embedded NUL, nested aggregates.
use std::sync::atomic::{AtomicUsize, Ordering};
static DROPS: AtomicUsize = AtomicUsize::new(0);

/// An owning handle whose destruction is observable from Carrot.
pub struct Ticket(u32);
impl Ticket {
    pub fn new(id: u32) -> Self {
        Self(id)
    }
    pub fn id(&self) -> u32 {
        self.0
    }
    pub fn bump(&mut self) {
        self.0 += 1;
    }
    pub fn consume(self) -> u32 {
        self.0
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        DROPS.fetch_add(1, Ordering::SeqCst);
    }
}
pub fn drops() -> usize {
    DROPS.load(Ordering::SeqCst)
}
pub fn nested(t: Vec<Option<Ticket>>) -> Result<Vec<Option<Ticket>>, String> {
    Ok(t)
}
pub fn words(input: Vec<String>) -> (Option<String>, Vec<String>) {
    (input.first().cloned(), input)
}
pub fn round_trip(input: Result<(i32, String), u8>) -> Result<(i32, String), u8> {
    input
}
pub fn flip(a: [u32; 3]) -> [u32; 3] {
    [a[2], a[1], a[0]]
}
pub fn text() -> &'static str {
    "A\0🥕β"
}
pub fn borrowed_slice() -> &'static [i16] {
    &[-7, 0, 3]
}
pub fn increment(values: &mut [i32]) -> usize {
    for v in values.iter_mut() {
        *v += 1;
    }
    values.len()
}
pub fn total(values: &[i32]) -> i32 {
    values.iter().sum()
}

/// Cloned into a contiguous Rust slice when Carrot lends a slice of opaque owners.
#[derive(Clone)]
pub struct Sample(u32);
impl Sample {
    pub fn new(v: u32) -> Self {
        Self(v)
    }
}
pub fn sample_sum(input: &[Sample]) -> u32 {
    input.iter().map(|x| x.0).sum()
}
pub fn text_sum(input: &[String]) -> usize {
    input.iter().map(|x| x.len()).sum()
}

pub fn sample_cow(v: &Sample) -> std::borrow::Cow<'_, Sample> {
    std::borrow::Cow::Borrowed(v)
}
pub fn borrowed_pairs() -> &'static [(&'static str, Sample)] {
    &[("beta", Sample(11))]
}

pub fn fallible_io(input: bool) -> Result<u8, std::io::Error> {
    if input { Ok(42) } else { Err(std::io::Error::other("retained I/O context")) }
}
pub fn debug_error() -> Result<(), std::ops::RangeFrom<usize>> {
    Err(12..)
}
/// A proc macro can hide a non-Debug, non-Display concrete error even from rustdoc.
pub fn opaque_error() -> Result<(), impl Sized> {
    struct Hidden;
    Err(Hidden)
}

/// Ordinary upstream API, intentionally named like the default private owner's destructor.
pub fn ticket_free() -> u32 {
    77
}

/// Ordinary upstream ABI name deliberately coincides with a checked-layer helper.
pub fn rv_bits() -> usize {
    19
}

/// Unicode scalars cross as validated integer code points, never a Rust char C ABI.
pub fn echo_char(c: char) -> char { c }

/// Exercise scalar encoding inside compound bridge values.
pub fn character_pair(chars: Vec<char>) -> Option<(char, char)> {
    Some((*chars.first()?, *chars.last()?))
}

/// Borrow a fixed-size POD array without cloning or erasing its length.
pub fn fixed_total(input: &[i32; 3]) -> i32 {
    input.iter().sum()
}
pub fn fixed_mutate(input: &mut [i32; 3]) {
    input[1] += 5;
}
pub fn fixed_empty(input: &[i32; 0]) -> usize {
    input.len()
}

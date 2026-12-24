//! A tiny trait-heavy crate with the public shapes of a puzzle registry.
#[derive(Clone)]
pub struct Cube(u32);
static THREE: Cube = Cube(3);

/// No representation guarantee: the bridge must not read its memory as an integer.
#[derive(Clone, Copy, PartialEq)]
pub enum PuzzleRegistry {
    Two = 13,
    /// Use the three-layer test puzzle.
    Three = 27,
}
impl PuzzleRegistry {
    pub fn scrambler(self) -> &'static Cube {
        &THREE
    }
    pub fn switch(&mut self) -> u32 {
        *self = Self::Two;
        self.number()
    }
    pub fn number(&self) -> u32 {
        match self {
            Self::Two => 2,
            Self::Three => 3,
        }
    }
}
pub enum Piece {
    Empty,
    Cube(Cube),
    Pair { a: i32, b: i32 },
}
impl Piece {
    pub fn value(self) -> i32 {
        match self {
            Self::Empty => 0,
            Self::Cube(c) => c.0 as i32,
            Self::Pair { a, b } => a + b,
        }
    }
}
pub trait Puzzle {
    type State;
    /// Read the number of faces.
    fn faces(&self) -> u32;
    fn increment(&mut self, n: u32);
    fn finish(self) -> u32;
    fn into_state(&self) -> Self::State;
    /// Available even when the impl did not override this method.
    fn doubled(&self) -> u32 {
        self.faces() * 2
    }
}
pub trait Other {
    fn faces(&self) -> u32;
}
impl Puzzle for Cube {
    type State = u32;
    fn faces(&self) -> u32 {
        self.0
    }
    fn increment(&mut self, n: u32) {
        self.0 += n;
    }
    fn finish(self) -> u32 {
        self.0
    }
    fn into_state(&self) -> u32 {
        self.0
    }
}
impl Other for Cube {
    fn faces(&self) -> u32 {
        100 + self.0
    }
}
impl Cube {
    pub fn new(v: u32) -> Self {
        Self(v)
    }
}

/// The bridge must not lengthen an ordinary input borrow to static.
pub fn retain_forever(input: &'static PuzzleRegistry) -> &'static PuzzleRegistry {
    input
}
pub fn retain_nested(input: Option<&'static str>) -> Option<&'static str> {
    input
}

/// Re-export a standard trait outside the bridge's built-in stable prelude list.
pub use std::ops::Neg as Opposite;
impl Opposite for Cube {
    type Output = Cube;
    fn neg(self) -> Cube {
        Cube(self.0.wrapping_neg())
    }
}

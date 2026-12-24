//! Field-directed fixtures. In particular neither Rust enum below implements Copy.
#[repr(i8)]
pub enum Mode { Idle = -1, Active = 7 }
#[repr(C)]
pub struct Point { pub x: i32, pub y: i32 }
/// One frame of puzzle data.
#[repr(C)]
pub struct Frame {
    pub at: Point,
    pub dates: [i16; 2],
    /// The current playback direction.
    pub mode: Mode,
    pub enabled: bool,
}
impl Frame {
    pub fn first() -> Frame {
        Frame { at:Point { x:3, y:-4 }, dates:[-1,8], mode:Mode::Idle, enabled:false }
    }
    pub fn shift(&mut self, dx: i32) -> i32 {
        self.at.x += dx;
        self.mode = Mode::Active;
        self.enabled = !self.enabled;
        self.dates[1] += 1;
        self.at.x
    }
    pub fn read(&self) -> i32 { self.at.y + i32::from(self.enabled) }
    pub fn finish(self) -> [i16; 2] { self.dates }
}
pub fn list(f: Frame) -> Vec<Frame> { vec![f] }
pub fn peek(f: &Frame) -> &Point { &f.at }
#[non_exhaustive]
#[repr(C)]
pub struct Incomplete { pub x: i32 }
#[repr(C)]
pub struct Pointer { pub ptr: *const u8 }
pub fn flip(frame: &mut Frame) { frame.enabled = !frame.enabled; }

// These are real Rust names, not aliases for the checked prelude or Frame's companion.
pub struct FrameValue(pub i32);
pub struct String;
pub fn public_frame_value(v: i32) -> FrameValue { FrameValue(v) }
pub fn root_number(v: FrameValue) -> i32 { v.0 }

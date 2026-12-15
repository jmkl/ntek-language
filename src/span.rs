//! Source locations. Spec §14: errors SHOULD carry line and column.

/// A byte range in the source plus the 1-based line/column of its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: u32,
    pub col: u32,
    /// Index of the source file (0 = the script being compiled, 1.. = imported modules).
    pub file: u16,
}

impl Span {
    pub fn new(start: usize, end: usize, line: u32, col: u32) -> Self {
        Self {
            start,
            end,
            line,
            col,
            file: 0,
        }
    }

    pub fn in_file(mut self, file: u16) -> Self {
        self.file = file;
        self
    }

    /// A span covering `self` through `other`, positioned at `self`'s start.
    pub fn to(self, other: Span) -> Span {
        Span {
            start: self.start,
            end: other.end,
            line: self.line,
            col: self.col,
            file: self.file,
        }
    }
}

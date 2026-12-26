use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub line: usize,
    pub column: usize,
    /// 1-based source file index in Checked IR, zero for a fileless span.
    pub source: usize,
}

impl Span {
    pub const fn new(line: usize, column: usize) -> Self {
        Self {
            line,
            column,
            source: 0,
        }
    }

    pub fn location(self, path: Option<&std::path::Path>) -> String {
        match path {
            Some(path) => format!("{}:{}:{}", path.display(), self.line, self.column),
            None => format!("{}:{}", self.line, self.column),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
    pub path: Option<std::path::PathBuf>,
}

impl Diagnostic {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            path: None,
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        if let Some(path) = &self.path {
            write!(formatter, "{}:", path.display())?;
        }
        write!(
            formatter,
            "{}:{}: {}",
            self.span.line, self.span.column, self.message
        )
    }
}

impl std::error::Error for Diagnostic {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Overflow,
    Allocation,
    DivisionByZero,
    ShiftCount,
    Bounds,
    ArrayLength,
    CyclicRowRebind,
    CyclicAggregateRebind,
    InvalidCText,
    InvalidAscii,
    ClockRead,
    ClockRange,
    InvalidUnicodeScalar,
    InvalidUtf8Slice,
    InvalidSearchOffset,
    UnwrapErr,
}

impl FailureKind {
    pub fn message(self) -> &'static str {
        match self {
            Self::UnwrapErr => "called Result.unwrap() on Err",
            Self::ClockRead => "cannot read clock",
            Self::ClockRange => "clock reading cannot fit in an i64",
            Self::InvalidAscii => "invalid ASCII byte",
            Self::InvalidUnicodeScalar => "invalid Unicode scalar value",
            Self::InvalidUtf8Slice => "invalid UTF-8 slice bounds",
            Self::InvalidSearchOffset => "invalid search offset",
            Self::InvalidCText => "invalid text returned by C",
            Self::Overflow => "integer overflow",
            Self::Allocation => "allocation failure",
            Self::DivisionByZero => "division by zero",
            Self::ShiftCount => "shift count out of range",
            Self::ArrayLength => "array length mismatch",
            Self::Bounds => "index out of bounds",
            Self::CyclicRowRebind => "shared array assignment would create an ownership cycle",
            Self::CyclicAggregateRebind => {
                "shared aggregate assignment would create an ownership cycle"
            }
        }
    }

    pub fn diagnostic(self, span: Span) -> String {
        self.diagnostic_at(span, None)
    }

    pub fn diagnostic_at(self, span: Span, path: Option<&std::path::Path>) -> String {
        format!("vita: {} at {}\n", self.message(), span.location(path))
    }
}

use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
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
            Self::ArrayLength => "array length mismatch",
            Self::Bounds => "index out of bounds",
            Self::CyclicRowRebind => "shared array assignment would create an ownership cycle",
            Self::CyclicAggregateRebind => {
                "shared aggregate assignment would create an ownership cycle"
            }
        }
    }

    pub fn diagnostic(self, span: Span) -> String {
        format!(
            "vita: {} at {}:{}\n",
            self.message(),
            span.line,
            span.column
        )
    }
}

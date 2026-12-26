use crate::diagnostic::{FailureKind, Span};
use std::fmt;

/// Runtime symbols reached only through compiler-bundled standard library modules.
pub const HOST_TEXT_PREFIX: &str = "__vita_std_";

pub fn is_c_buffer_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar {
    Bool,
    Char,
    Float(u32),
    BFloat16,
    Str,
    /// Immutable binary storage used by the standard bytes planet.
    Octets,
    Integer {
        bits: u32,
        signed: bool,
    },
    Usize,
    Isize,
}

impl Scalar {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "bool" => Some(Self::Bool),
            "usize" => Some(Self::Usize),
            "isize" => Some(Self::Isize),
            _ => {
                let signed = name.starts_with("i");
                if !signed && !name.starts_with("u") {
                    return None;
                }
                let bits = name.get(1..)?.parse().ok()?;
                matches!(bits, 8 | 16 | 32 | 64).then_some(Self::Integer { bits, signed })
            }
        }
    }

    pub fn bits(self) -> u32 {
        match self {
            Self::Bool => 1,
            Self::Char => 32,
            Self::Float(bits) => bits,
            Self::BFloat16 => 16,
            Self::Str | Self::Octets => 128,
            Self::Integer { bits, .. } => bits,
            Self::Usize | Self::Isize => 64,
        }
    }

    pub fn managed_bytes(self) -> bool {
        matches!(self, Self::Str | Self::Octets)
    }

    pub fn integer(self) -> bool {
        matches!(self, Self::Integer { .. } | Self::Isize | Self::Usize)
    }

    pub fn narrow_float(self) -> bool {
        matches!(self, Self::Float(16) | Self::BFloat16)
    }

    pub fn floating(self) -> bool {
        matches!(self, Self::Float(_) | Self::BFloat16)
    }

    pub fn signed(self) -> bool {
        matches!(self, Self::Integer { signed: true, .. } | Self::Isize)
    }

    pub fn bounds(self) -> (i128, i128) {
        assert!(
            !matches!(
                self,
                Self::Float(_) | Self::BFloat16 | Self::Str | Self::Octets
            ),
            "scalar has no integer bounds"
        );
        if self.bits() == 128 && self.signed() {
            (i128::MIN, i128::MAX)
        } else if self.signed() {
            let half = 1i128 << (self.bits() - 1);
            (-half, half - 1)
        } else {
            (0, (1i128 << self.bits()) - 1)
        }
    }

    pub fn fits(self, value: i128) -> bool {
        let (minimum, maximum) = self.bounds();
        value >= minimum && value <= maximum
    }
}

impl fmt::Display for Scalar {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Bool => write!(formatter, "bool"),
            Self::Char => write!(formatter, "char"),
            Self::Float(bits) => write!(formatter, "f{bits}"),
            Self::BFloat16 => formatter.write_str("bf16"),
            Self::Str => write!(formatter, "str"),
            Self::Octets => formatter.write_str("bytes::Buffer storage"),
            Self::Usize => write!(formatter, "usize"),
            Self::Isize => write!(formatter, "isize"),
            Self::Integer { bits, signed } => {
                write!(formatter, "{}{bits}", if *signed { "i" } else { "u" })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Scalar(Scalar),
    /// Owning reference to a redesign scalar cell, with per-binding write permission.
    Cell(Scalar),
    /// Owned reference to a fixed array or dynamic slice mapping.
    CellArray(Box<Type>, Option<usize>),
    CellRecord {
        name: String,
        fields: Vec<(String, Type)>,
    },
    /// Owned map containing a discriminant cell followed by its active payload, if any.
    CellEnum {
        name: String,
        variants: Vec<(String, Option<Type>)>,
    },
    /// Map reference to a named aggregate whose layout closes a recursive type.
    CellNominal(String),
    Array(Scalar, usize),
    Slice(Scalar, bool),
    /// Nominal struct with scalar fields; `fields` is filled in by the checker.
    Struct {
        name: String,
        fields: Vec<Scalar>,
    },
    /// Tagged union: `variants` lists each variant name and its scalar payload.
    Enum {
        name: String,
        variants: Vec<(String, Vec<Scalar>)>,
    },
    Unit,
    /// An opaque type parameter, only seen while checking a generic body.
    Param {
        name: String,
        copy: bool,
    },
}

impl Type {
    pub fn shared_cycle_failure(&self) -> FailureKind {
        match self {
            Self::CellArray(..) => FailureKind::CyclicRowRebind,
            Self::CellRecord { .. } | Self::CellEnum { .. } | Self::CellNominal(_) => {
                FailureKind::CyclicAggregateRebind
            }
            _ => unreachable!("only aggregate mappings can form ownership cycles"),
        }
    }

    /// Whether an owning map can reach a nominal back edge in its type graph.
    pub fn contains_recursive_map(&self) -> bool {
        match self {
            Self::CellNominal(_) => true,
            Self::CellArray(element, _) => element.contains_recursive_map(),
            Self::CellRecord { fields, .. } => {
                fields.iter().any(|(_, ty)| ty.contains_recursive_map())
            }
            Self::CellEnum { variants, .. } => variants
                .iter()
                .filter_map(|(_, payload)| payload.as_ref())
                .any(Self::contains_recursive_map),
            _ => false,
        }
    }

    pub fn array_dimensions(&self) -> impl Iterator<Item = Option<usize>> {
        let mut ty = self;
        std::iter::from_fn(move || {
            let Self::CellArray(element, length) = ty else {
                return None;
            };
            ty = element;
            Some(*length)
        })
    }

    /// Number of leading axes to visit when comparing shapes at run time.
    pub fn dynamic_shape_depth(&self) -> usize {
        self.array_dimensions()
            .enumerate()
            .filter_map(|(i, length)| length.is_none().then_some(i + 1))
            .last()
            .unwrap_or(0)
    }

    pub fn is_result(&self) -> bool {
        matches!(self, Self::Enum { name, .. } if name.starts_with("Result<"))
    }

    /// Flattened payload slots of an enum (excluding the tag), and each variant's first slot.
    pub fn enum_layout(&self) -> (Vec<Scalar>, Vec<usize>) {
        let Self::Enum { variants, .. } = self else {
            unreachable!("enum layout of a non-enum")
        };
        let mut slots = Vec::new();
        let mut offsets = Vec::new();
        for (_, fields) in variants {
            offsets.push(slots.len());
            slots.extend(fields);
        }
        (slots, offsets)
    }

    pub fn scalar(&self) -> Option<Scalar> {
        if let Self::Scalar(scalar) = self {
            Some(*scalar)
        } else {
            None
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::CellRecord { name, .. }
            | Self::CellEnum { name, .. }
            | Self::CellNominal(name) => formatter.write_str(name),
            Self::CellArray(..) => {
                let mut dimensions = Vec::new();
                let mut element = self;
                while let Self::CellArray(inner, length) = element {
                    dimensions.push(*length);
                    element = inner;
                }
                write!(formatter, "{element}")?;
                for length in dimensions {
                    match length {
                        Some(length) => write!(formatter, "[{length}]")?,
                        None => formatter.write_str("[]")?,
                    }
                }
                Ok(())
            }
            Self::Cell(scalar) => write!(formatter, "cell<{scalar}>"),
            Self::Scalar(scalar) => write!(formatter, "{scalar}"),
            Self::Array(scalar, length) => write!(formatter, "[{scalar}; {length}]"),
            Self::Slice(scalar, false) => write!(formatter, "&[{scalar}]"),
            Self::Slice(scalar, true) => write!(formatter, "&mut [{scalar}]"),
            Self::Struct { name, .. } => write!(formatter, "{name}"),
            Self::Enum { name, .. } => write!(formatter, "{name}"),
            Self::Param { name, .. } => write!(formatter, "{name}"),
            Self::Unit => write!(formatter, "()"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    BitOr,
    BitXor,
    BitAnd,
    ShiftLeft,
    ShiftRight,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    And,
    Or,
}

impl Binary {
    pub fn arithmetic(self) -> bool {
        matches!(
            self,
            Self::Add | Self::Subtract | Self::Multiply | Self::Divide | Self::Remainder
        )
    }

    pub fn bitwise(self) -> bool {
        matches!(
            self,
            Self::BitOr | Self::BitXor | Self::BitAnd | Self::ShiftLeft | Self::ShiftRight
        )
    }

    pub fn logical(self) -> bool {
        matches!(self, Self::And | Self::Or)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub source_files: Vec<std::path::PathBuf>,
    pub structs: Vec<StructDefinition>,
    pub functions: Vec<Function>,
    pub entry: usize,
}

impl Program {
    pub fn source_file(&self, span: Span) -> Option<&std::path::Path> {
        span.source
            .checked_sub(1)
            .and_then(|i| self.source_files.get(i))
            .map(|path| path.as_path())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructDefinition {
    pub name: String,
    pub fields: Vec<(String, Scalar)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub parameters: Vec<usize>,
    pub receiver: bool,
    pub result: Type,
    pub locals: Vec<Local>,
    pub body: Block,
}

impl Function {
    /// Packed Buffer methods contain no callbacks or destructors that can
    /// observe the lifetime of the compiler's private receiver lease.
    pub fn transfers_buffer_receiver(&self) -> bool {
        if !self.receiver {
            return false;
        }
        let Some((owner, method)) = self.name.rsplit_once(':') else {
            return false;
        };
        owner.starts_with("#method:#m")
            && owner.ends_with(".#packed.Buffer")
            && matches!(
                method,
                "reserve"
                    | "resize"
                    | "push"
                    | "append"
                    | "insert"
                    | "remove"
                    | "fill"
                    | "set"
                    | "take_storage"
            )
    }

    /// These by-value helpers implement the private packed buffer. Their buffer argument
    /// can be transferred: they only inspect it or forward it to the checked write kernel.
    /// Keep ordinary call leases for user functions, methods and every other parameter.
    pub fn consumes_octet_parameter(&self, ordinal: usize) -> bool {
        if self.receiver || ordinal != 0 {
            return false;
        }
        let Some(&local) = self.parameters.first() else {
            return false;
        };
        let Type::CellRecord { name, fields } = &self.locals[local].ty else {
            return false;
        };
        let Some(module) = name.strip_suffix(".Buffer") else {
            return false;
        };
        let Some((owner, function)) = self.name.rsplit_once('.') else {
            return false;
        };
        module.ends_with(".#packed")
            && module == owner
            && matches!(fields.as_slice(),
                [(field, Type::Cell(Scalar::Octets)), (_, Type::Cell(Scalar::Usize))] if field == "raw")
            && matches!(
                function,
                "write_buffer"
                    | "write_u8"
                    | "write_u16_le"
                    | "write_u16_be"
                    | "write_u32_le"
                    | "write_u32_be"
                    | "write_u64_le"
                    | "write_u64_be"
            )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
    /// Destructor function for a local that owns a move-only value; such a local
    /// has a drop flag that is set on initialization and cleared by a move or drop.
    pub drop: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub statements: Vec<Statement>,
    pub locals: Vec<usize>,
    pub returns: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Statement {
    Initialize {
        local: usize,
        value: Expression,
    },
    Assign {
        local: usize,
        value: Expression,
    },
    /// Commit a checked scalar update to the current cell or to a fresh cell.
    CellUpdate {
        local: usize,
        value: Expression,
        shared: bool,
    },
    CellArrayUpdate {
        local: usize,
        index: Expression,
        value: Expression,
        compound: Option<Binary>,
        shared: bool,
        span: Span,
    },
    CellPathRebind {
        local: usize,
        /// Empty for an explicit shared replacement of the local's whole map.
        path: Vec<CellProjection>,
        value: Expression,
        shared: bool,
        dynamic_shape_depth: usize,
        span: Span,
    },
    CellPathUpdate {
        local: usize,
        path: Vec<CellProjection>,
        value: Expression,
        compound: Option<Binary>,
        shared: bool,
        span: Span,
    },
    SetField {
        local: usize,
        field: usize,
        value: Expression,
        compound: Option<Binary>,
        span: Span,
    },
    Store {
        slice: Expression,
        index: Expression,
        value: Expression,
        compound: Option<Binary>,
        span: Span,
    },
    Return(Expression),
    Evaluate(Expression),
    Print {
        value: Expression,
        newline: bool,
    },
    Match {
        value: Expression,
        arms: Vec<Arm>,
    },
    If {
        condition: Expression,
        then_block: Block,
        else_block: Block,
    },
    For {
        index: usize,
        start: Expression,
        end: Expression,
        body: Block,
        span: Span,
    },
    While {
        condition: Expression,
        body: Block,
        span: Span,
    },
    Loop {
        body: Block,
        breaks: bool,
        span: Span,
    },
    Break,
    Continue,
    Block(Block),
    /// Compiler-generated cleanup: if the local's drop flag is set, clear it and run
    /// its destructor.
    Drop(usize),
    /// Release an owning redesign local if it still holds a reference.
    ReleaseCell(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReceiverCallee {
    Function(usize),
    /// Run argument mapping with the already evaluated receiver in a local.
    /// The local is written back to the original place if the body replaces it.
    Staged {
        binding: usize,
        body: Box<Expression>,
    },
    /// Hosted C adapter with a call-scoped, contiguous numeric buffer.
    CBuffer {
        symbol: String,
        element: Scalar,
        writable: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellReceiver {
    Place {
        local: usize,
        path: Vec<CellProjection>,
    },
    Value(Box<Expression>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellProjection {
    Field(usize),
    Index(Box<Expression>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arm {
    /// `None` is the wildcard arm.
    pub variant: Option<usize>,
    pub bindings: Vec<Option<usize>>,
    pub body: Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expression {
    pub ty: Type,
    pub kind: ExpressionKind,
    pub span: Span,
}

/// Standard hosted floating-point operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FloatMath {
    Exp,
    Ln,
    Log2,
    Log10,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sinh,
    Cosh,
    Tanh,
    Floor,
    Ceil,
    Round,
    Trunc,
    Pow,
    Atan2,
    Hypot,
}

/// Redesign operations on primitive values. Operands are evaluated in source order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimitiveOp {
    Parse(Scalar),
    IntegerConvert(Scalar),
    FloatConvert(Scalar),
    /// Reinterpret a binary32/binary64 representation without numeric conversion.
    FloatBitcast,
    CheckedArithmetic(Binary),
    Abs,
    Min,
    Max,
    Sqrt,
    FloatMath(FloatMath),
    IsNan,
    IsFinite,
    IsWhitespace,
    IsAsciiDigit,
    CharFromAscii,
    CharFromScalar,
    NormalizeHex,
    /// Evaluate the count once, then evaluate the element once per array slot.
    ArrayRepeat,
    /// Set one inner extent on a freshly constructed, possibly empty array.
    InitializeEmptyExtent(usize),
    /// Read the runtime extent of an array axis.
    ArrayExtent(usize),
    Octets(OctetOp),
    TextSlice,
    TextCharSlice {
        inclusive: bool,
    },
    TextCharAt,
    TextCharAtByte,
    CharUtf8Width,
    TextReplace,
    TextCheckOffset,
    Trim,
    Lower,
    Upper,
    Contains,
    ByteLen,
    ByteAt,
    CharCount,
    Format,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OctetOp {
    Zero,
    FromText,
    FromHex,
    ToHex,
    Len,
    Read,
    Write,
    Find,
    Slice,
    Concat,
    ToText,
    I8ToBits,
    I8FromBits,
    F32ToBits,
    F32FromBits,
    F64ToBits,
    F64FromBits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeOp {
    GetTime,
    NanoSleep,
    RequireReading,
    RequireRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageOp {
    Copy,
    Clone,
    Same,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExpressionKind {
    /// Run the named worker on independent scalar inputs and join all calls.
    Parallel {
        function: usize,
        args: Vec<Expression>,
    },
    Storage {
        op: StorageOp,
        args: Vec<Expression>,
    },
    Primitive {
        op: PrimitiveOp,
        args: Vec<Expression>,
    },
    /// An integer or character constant, or the bit pattern of an IEEE float.
    Integer(i128),
    Text(String),
    /// Invoke a C adapter, returning checked UTF-8 or a private hosted octet reply.
    CTextCall {
        symbol: String,
        value: Box<Expression>,
    },
    /// Read the hosted processor count as an unsigned ABI word.
    ThreadCount,
    /// A private hosted synchronization registry operation with four output fields.
    Sync {
        args: Vec<Expression>,
    },
    /// Private target ABI calls and clock diagnostics for the Vita time runtime.
    Time {
        op: TimeOp,
        args: Vec<Expression>,
    },
    /// Read a line or a single Unicode scalar from standard input.
    /// Returns a redesign `Result<str, str>` or `Result<char, str>`.
    ReadInput {
        line: bool,
    },
    Boolean(bool),
    Unit,
    Local(usize),
    /// Consuming read of a move-only local; clears its drop flag.
    Move(usize),
    CellNew(Box<Expression>),
    ReleaseCells {
        value: Box<Expression>,
        locals: Vec<usize>,
    },
    CellRead(Box<Expression>),
    CellArrayNew(Vec<Expression>),
    CellRecordNew(Vec<Expression>),
    CellRecordField {
        receiver: Box<Expression>,
        field: usize,
    },
    CellArrayLength(Box<Expression>),
    /// Return the existing Ok payload cell, failing at the call site on Err.
    UnwrapResult(Box<Expression>),
    CheckArrayLength {
        array: Box<Expression>,
        axis: usize,
        length: Box<Expression>,
    },
    CellArrayIndex {
        array: Box<Expression>,
        index: Box<Expression>,
    },
    CellArraySlice {
        inclusive: bool,
        array: Box<Expression>,
        start: Box<Expression>,
        end: Box<Expression>,
    },
    CellAccess {
        cell: Box<Expression>,
        shared: bool,
    },
    /// Read the current write permission carried by an owned cell reference.
    CellGrant(Box<Expression>),
    /// Evaluate a lexical block and transfer its result before clearing its locals.
    BlockValue {
        block: Block,
        value: Box<Expression>,
    },
    IfValue {
        condition: Box<Expression>,
        then_block: Block,
        then_value: Box<Expression>,
        else_block: Block,
        else_value: Box<Expression>,
    },
    Array(Vec<Expression>),
    Construct(Vec<Expression>),
    Variant {
        variant: usize,
        values: Vec<Expression>,
    },
    /// `value?`: returns `Err` from the current function, otherwise yields the `Ok` payload.
    /// On the error path the listed locals are dropped first, in order.
    Try(Box<Expression>, Vec<usize>),
    Field {
        base: Box<Expression>,
        field: usize,
    },
    SharedSlice(usize),
    MutableSlice(usize),
    Length(Box<Expression>),
    IndexChecked {
        slice: Box<Expression>,
        index: Box<Expression>,
    },
    /// A load whose bounds check was removed by a verified proof certificate.
    IndexProven {
        slice: Box<Expression>,
        index: Box<Expression>,
    },
    /// `index + 1` on an enclosing `for` index; overflow proven impossible (`loop-successor/v1`).
    IncrementProven(usize),
    CheckedNegate(Box<Expression>),
    Not(Box<Expression>),
    CheckedBinary {
        operation: Binary,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    /// Integer arithmetic whose overflow check was discharged by verified ranges.
    BinaryProven {
        operation: Binary,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    Compare {
        operation: Binary,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    Logical {
        operation: Binary,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    CellMethodCall {
        callee: ReceiverCallee,
        receiver: CellReceiver,
        arguments: Vec<Expression>,
        shared: bool,
    },
    Call {
        function: usize,
        arguments: Vec<Expression>,
    },
}

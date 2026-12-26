/// Half-open UTF-8 byte range in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub items: Vec<Item>,
    pub body: Block,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Function(Function),
    Struct {
        public: bool,
        name: String,
        generics: Vec<String>,
        fields: Vec<Param>,
    },
    Enum {
        public: bool,
        name: String,
        generics: Vec<String>,
        variants: Vec<Variant>,
    },
    Class {
        public: bool,
        name: String,
        span: Span,
        methods: Vec<Function>,
    },
    Impl {
        capability: Option<ClassRef>,
        target: Type,
        generics: Vec<String>,
        methods: Vec<Function>,
    },
    Import {
        public: bool,
        paths: Vec<ImportPath>,
    },
}
#[derive(Debug, Clone, PartialEq)]
pub struct ImportPath {
    pub segments: Vec<String>,
    pub name_span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    pub source: Option<FunctionSource>,
    pub public: bool,
    pub name: String,
    pub generics: Vec<String>,
    pub bounds: Vec<(String, ClassRef)>,
    pub params: Vec<Param>,
    pub return_type: Option<Type>,
    pub body: Block,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FunctionSource {
    pub name: Span,
    pub header: Span,
    pub has_body: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ClassRef {
    pub path: Vec<String>,
    pub span: Span,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub name_span: Option<Span>,
    pub ty: Option<Type>,
    pub variadic: Option<Variadic>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Variadic {
    pub mapping: Option<Vec<MappingArm>>,
    /// Names visible to a mapping inherited from a class contract.
    pub inherited_prefix: Vec<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MappingArm {
    pub patterns: Vec<Option<Type>>,
    pub binding: Option<(String, Span)>,
    pub body: Expr,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub name: String,
    pub payloads: Vec<Type>,
}
#[derive(Debug, Clone)]
pub enum ArrayLength {
    Fixed(usize),
    Binding(Box<Expr>),
}

// Source locations are diagnostic metadata, not part of a type signature.
impl PartialEq for ArrayLength {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Fixed(a), Self::Fixed(b)) => a == b,
            (Self::Binding(a), Self::Binding(b)) => a.kind == b.kind,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    Named {
        path: Vec<String>,
        args: Vec<Type>,
    },
    Array {
        element: Box<Type>,
        len: Option<ArrayLength>,
    },
    Unit,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub statements: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Bind {
        name: String,
        name_span: Span,
        ty: Option<Type>,
        value: Expr,
    },
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
    },
    Expr(Expr),
    If {
        branches: Vec<(Expr, Block)>,
        fallback: Option<Block>,
    },
    Loop {
        header: LoopHeader,
        body: Block,
    },
    Break,
    Continue,
    Return(Option<Expr>),
}
#[derive(Debug, Clone, PartialEq)]
pub enum LoopHeader {
    Always,
    While(Expr),
    Each {
        name: String,
        name_span: Span,
        iterable: Expr,
        range_end: Option<(Expr, bool)>,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}
#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Literal(Literal),
    Name(Vec<String>),
    Array(Vec<Expr>),
    ArrayRepeat {
        value: Box<Expr>,
        count: Box<Expr>,
    },
    Block(Block),
    Share(Box<Expr>),
    Unary {
        op: UnaryOp,
        value: Box<Expr>,
    },
    Binary {
        left: Box<Expr>,
        op: BinaryOp,
        right: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Field {
        receiver: Option<Box<Expr>>,
        name: String,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Slice {
        inclusive: bool,
        base: Box<Expr>,
        start: Box<Expr>,
        end: Box<Expr>,
    },
    If {
        condition: Box<Expr>,
        yes: Block,
        no: Block,
    },
    Match {
        subjects: Vec<Expr>,
        cases: Vec<Case>,
    },
    Record {
        ty: Option<Type>,
        fields: Vec<(String, Expr)>,
    },
    Lambda {
        params: Vec<Param>,
        body: Box<Expr>,
    },
}
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Integer(String),
    Float(String),
    Bool(bool),
    Char(char),
    String(String),
    Unit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    BitOr,
    BitXor,
    BitAnd,
    ShiftLeft,
    ShiftRight,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    pub patterns: Vec<Vec<Pattern>>,
    pub body: Expr,
}
pub fn is_result_variant(name: &str) -> bool {
    matches!(name, "Ok" | "Err")
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Wildcard,
    Literal(Literal),
    Variant {
        path: Vec<String>,
        bindings: Vec<(String, Span)>,
    },
}

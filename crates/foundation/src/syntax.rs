use crate::diagnostic::{Diagnostic, Span};
use crate::ir::{Binary, Scalar, Type};

#[derive(Clone, Debug)]
enum TokenKind {
    Name(String),
    Number(String),
    Symbol(&'static str),
    End,
}

#[derive(Clone, Debug)]
struct Token {
    kind: TokenKind,
    span: Span,
}

fn lex(source: &str) -> Result<Vec<Token>, Diagnostic> {
    let bytes = source.as_bytes();
    let mut position = 0;
    let mut line = 1;
    let mut column = 1;
    let mut tokens = Vec::new();
    while position < bytes.len() {
        let byte = bytes[position];
        if byte.is_ascii_whitespace() {
            position += 1;
            if byte == b'\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
            continue;
        }
        if bytes.get(position..position + 2) == Some(b"//") {
            while position < bytes.len() && bytes[position] != b'\n' {
                position += 1;
                column += 1;
            }
            continue;
        }
        let span = Span { line, column };
        let start = position;
        let kind = if byte.is_ascii_alphabetic() || byte == b'_' {
            position += 1;
            while position < bytes.len()
                && (bytes[position].is_ascii_alphanumeric() || bytes[position] == b'_')
            {
                position += 1;
            }
            TokenKind::Name(source[start..position].to_string())
        } else if byte.is_ascii_digit() {
            position += 1;
            while position < bytes.len()
                && (bytes[position].is_ascii_alphanumeric() || bytes[position] == b'_')
            {
                position += 1;
            }
            TokenKind::Number(source[start..position].to_string())
        } else {
            let pair = bytes.get(position..position + 2);
            let symbol = match pair {
                Some(b"->") => "->",
                Some(b"=>") => "=>",
                Some(b"::") => "::",
                Some(b"..") => "..",
                Some(b"==") => "==",
                Some(b"!=") => "!=",
                Some(b"<=") => "<=",
                Some(b">=") => ">=",
                Some(b"&&") => "&&",
                Some(b"||") => "||",
                Some(b"+=") => "+=",
                Some(b"-=") => "-=",
                Some(b"*=") => "*=",
                Some(b"/=") => "/=",
                Some(b"%=") => "%=",
                _ => match byte {
                    b'(' => "(",
                    b')' => ")",
                    b'{' => "{",
                    b'}' => "}",
                    b'[' => "[",
                    b']' => "]",
                    b':' => ":",
                    b';' => ";",
                    b',' => ",",
                    b'.' => ".",
                    b'+' => "+",
                    b'-' => "-",
                    b'*' => "*",
                    b'/' => "/",
                    b'%' => "%",
                    b'<' => "<",
                    b'>' => ">",
                    b'=' => "=",
                    b'!' => "!",
                    b'&' => "&",
                    b'#' => "#",
                    b'?' => "?",
                    _ => return Err(Diagnostic::new(span, "unsupported character or syntax")),
                },
            };
            position += symbol.len();
            TokenKind::Symbol(symbol)
        };
        column += position - start;
        tokens.push(Token { kind, span });
    }
    tokens.push(Token {
        kind: TokenKind::End,
        span: Span { line, column },
    });
    Ok(tokens)
}

#[derive(Debug)]
pub struct Struct {
    pub name: String,
    pub fields: Vec<(String, Type, Span)>,
    /// Declared with `#[derive(Copy)]`.
    pub copy: bool,
    pub span: Span,
}

#[derive(Debug, Default)]
pub struct Module {
    pub structs: Vec<Struct>,
    pub enums: Vec<Enum>,
    pub functions: Vec<Function>,
}

#[derive(Debug)]
pub struct Enum {
    pub name: String,
    pub variants: Vec<(String, Vec<Type>, Span)>,
    pub span: Span,
}

#[derive(Debug)]
pub enum Pattern {
    Wildcard,
    /// `Enum::Variant(a, b)` or the built-in `Ok(a)` / `Err(e)` (enum name `None`).
    Variant {
        enumeration: Option<String>,
        variant: String,
        bindings: Vec<String>,
    },
}

#[derive(Debug)]
pub struct Function {
    pub name: String,
    /// Type parameters and whether each is constrained by `Copy`.
    pub generics: Vec<(String, bool)>,
    pub parameters: Vec<(String, Type, Span)>,
    pub result: Type,
    pub body: Vec<Statement>,
    pub span: Span,
}

#[derive(Debug)]
pub struct Statement {
    pub kind: StatementKind,
    pub span: Span,
}

#[derive(Debug)]
pub enum StatementKind {
    Bind {
        name: String,
        mutable: bool,
        annotation: Option<Type>,
        value: Expression,
    },
    Assign {
        name: String,
        value: Expression,
    },
    SetField {
        name: String,
        field: String,
        value: Expression,
        compound: Option<Binary>,
    },
    Store {
        slice: Expression,
        index: Expression,
        value: Expression,
        compound: Option<Binary>,
    },
    Return(Expression),
    Evaluate(Expression),
    Tail(Expression),
    /// A `pattern => expression` arm body: the result in tail position, a statement otherwise.
    Arm(Expression),
    Match {
        value: Expression,
        arms: Vec<(Pattern, Vec<Statement>, Span)>,
    },
    If {
        condition: Expression,
        then_block: Vec<Statement>,
        else_block: Vec<Statement>,
    },
    For {
        name: String,
        start: Expression,
        end: Expression,
        body: Vec<Statement>,
    },
    While {
        condition: Expression,
        body: Vec<Statement>,
    },
    Loop(Vec<Statement>),
    Break,
    Continue,
    Block(Vec<Statement>),
}

#[derive(Debug)]
pub struct Expression {
    pub kind: ExpressionKind,
    pub span: Span,
}

impl Expression {
    fn validate_depth(&self) -> Result<(), Diagnostic> {
        let mut pending = vec![(self, 1usize)];
        while let Some((expression, depth)) = pending.pop() {
            if depth > 128 {
                return Err(Diagnostic::new(
                    expression.span,
                    "expression nesting exceeds the compiler limit",
                ));
            }
            match &expression.kind {
                ExpressionKind::Array(elements) | ExpressionKind::Call(_, elements) => {
                    pending.extend(elements.iter().map(|element| (element, depth + 1)));
                }
                ExpressionKind::Borrow(value, _)
                | ExpressionKind::Length(value)
                | ExpressionKind::Field(value, _)
                | ExpressionKind::Try(value)
                | ExpressionKind::Negate(value)
                | ExpressionKind::Not(value) => pending.push((value, depth + 1)),
                ExpressionKind::Path(_, _, values) => {
                    pending.extend(values.iter().map(|value| (value, depth + 1)));
                }
                ExpressionKind::Construct(_, fields) => {
                    pending.extend(fields.iter().map(|(_, value, _)| (value, depth + 1)));
                }
                ExpressionKind::Index(left, right) | ExpressionKind::Binary(_, left, right) => {
                    pending.push((left, depth + 1));
                    pending.push((right, depth + 1));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum ExpressionKind {
    Number(String),
    Boolean(bool),
    Unit,
    Name(String),
    Array(Vec<Expression>),
    Construct(String, Vec<(String, Expression, Span)>),
    Field(Box<Expression>, String),
    /// `Enum::Variant` or `Enum::Variant(values)`.
    Path(String, String, Vec<Expression>),
    Try(Box<Expression>),
    Borrow(Box<Expression>, bool),
    Length(Box<Expression>),
    Index(Box<Expression>, Box<Expression>),
    Negate(Box<Expression>),
    Not(Box<Expression>),
    Binary(Binary, Box<Expression>, Box<Expression>),
    Call(String, Vec<Expression>),
}

pub fn parse(source: &str) -> Result<Module, Diagnostic> {
    let mut parser = Parser {
        tokens: lex(source)?,
        position: 0,
        depth: 0,
        no_struct: false,
    };
    let mut module = Module::default();
    while !matches!(parser.current().kind, TokenKind::End) {
        if parser.at("#") || parser.at("struct") {
            module.structs.push(parser.structure()?);
        } else if parser.at("enum") {
            module.enums.push(parser.enumeration()?);
        } else if parser.at("impl") {
            module.functions.push(parser.destructor()?);
        } else {
            module.functions.push(parser.function()?);
        }
    }
    Ok(module)
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
    depth: usize,
    /// Set while parsing `if`/`while`/`for` heads, where `Name {` opens a block.
    no_struct: bool,
}

impl Parser {
    fn current(&self) -> &Token {
        &self.tokens[self.position]
    }

    fn at(&self, text: &str) -> bool {
        match &self.current().kind {
            TokenKind::Name(name) => name == text,
            TokenKind::Symbol(symbol) => *symbol == text,
            _ => false,
        }
    }

    fn eat(&mut self, text: &str) -> bool {
        if self.at(text) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn require(&mut self, text: &str) -> Result<(), Diagnostic> {
        if self.eat(text) {
            Ok(())
        } else {
            Err(Diagnostic::new(
                self.current().span,
                format!("expected `{text}`"),
            ))
        }
    }

    fn name(&mut self) -> Result<(String, Span), Diagnostic> {
        let token = self.current().clone();
        if let TokenKind::Name(name) = token.kind {
            if matches!(
                name.as_str(),
                "fn" | "let"
                    | "var"
                    | "return"
                    | "if"
                    | "else"
                    | "for"
                    | "in"
                    | "true"
                    | "false"
                    | "mut"
                    | "while"
                    | "loop"
                    | "break"
                    | "continue"
                    | "struct"
                    | "enum"
                    | "match"
                    | "unsafe"
            ) {
                return Err(Diagnostic::new(
                    token.span,
                    "expected an identifier, not a keyword",
                ));
            }
            self.position += 1;
            Ok((name, token.span))
        } else {
            Err(Diagnostic::new(token.span, "expected an identifier"))
        }
    }

    fn ty(&mut self) -> Result<Type, Diagnostic> {
        if self.eat("&") {
            let mutable = self.eat("mut");
            self.require("[")?;
            let element = self.scalar()?;
            self.require("]")?;
            return Ok(Type::Slice(element, mutable));
        }
        if self.eat("[") {
            let element = self.scalar()?;
            self.require(";")?;
            let token = self.current().clone();
            let TokenKind::Number(raw) = token.kind else {
                return Err(Diagnostic::new(
                    token.span,
                    "expected a constant array length",
                ));
            };
            let length = raw.parse::<usize>().map_err(|_| {
                Diagnostic::new(token.span, "array length must be a decimal constant")
            })?;
            if length > 4096 {
                return Err(Diagnostic::new(
                    token.span,
                    "initial compiler supports at most 4096 elements per array",
                ));
            }
            self.position += 1;
            self.require("]")?;
            return Ok(Type::Array(element, length));
        }
        if self.eat("(") {
            self.require(")")?;
            return Ok(Type::Unit);
        }
        let (name, span) = self.name()?;
        if name == "Result" {
            self.require("<")?;
            let ok = self.payload()?;
            self.require(",")?;
            let error = self.payload()?;
            self.require(">")?;
            let text = |fields: &Vec<Scalar>| {
                fields
                    .first()
                    .map_or("()".to_string(), |scalar| scalar.to_string())
            };
            return Ok(Type::Enum {
                name: format!("Result<{}, {}>", text(&ok), text(&error)),
                variants: vec![("Ok".to_string(), ok), ("Err".to_string(), error)],
            });
        }
        if let Some(scalar) = Scalar::parse(&name) {
            return Ok(Type::Scalar(scalar));
        }
        if name.starts_with(|character: char| character.is_ascii_uppercase()) {
            return Ok(Type::Struct {
                name,
                fields: Vec::new(),
            });
        }
        Err(Diagnostic::new(span, format!("unsupported type `{name}`")))
    }

    fn scalar(&mut self) -> Result<Scalar, Diagnostic> {
        let (name, span) = self.name()?;
        Scalar::parse(&name)
            .ok_or_else(|| Diagnostic::new(span, format!("unsupported type `{name}`")))
    }

    /// A `Result` payload: a scalar or `()`.
    fn payload(&mut self) -> Result<Vec<Scalar>, Diagnostic> {
        if self.eat("(") {
            self.require(")")?;
            return Ok(Vec::new());
        }
        let span = self.current().span;
        let scalar = self.scalar().map_err(|_| {
            Diagnostic::new(
                span,
                "`Result` payloads currently support only scalars and ()",
            )
        })?;
        Ok(vec![scalar])
    }

    fn enumeration(&mut self) -> Result<Enum, Diagnostic> {
        self.require("enum")?;
        let (name, span) = self.name()?;
        if !name.starts_with(|character: char| character.is_ascii_uppercase()) {
            return Err(Diagnostic::new(
                span,
                "enum names must start with an uppercase letter",
            ));
        }
        if self.at("<") {
            return Err(Diagnostic::new(
                self.current().span,
                "generic enums are not implemented yet",
            ));
        }
        self.require("{")?;
        let mut variants = Vec::new();
        while !self.eat("}") {
            let (variant, span) = self.name()?;
            let mut fields = Vec::new();
            if self.eat("(") {
                while !self.eat(")") {
                    fields.push(self.ty()?);
                    if !self.eat(",") {
                        self.require(")")?;
                        break;
                    }
                }
            }
            variants.push((variant, fields, span));
            if !self.eat(",") {
                self.require("}")?;
                break;
            }
        }
        Ok(Enum {
            name,
            variants,
            span,
        })
    }

    fn pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let (first, _) = self.name()?;
        if first == "_" {
            return Ok(Pattern::Wildcard);
        }
        let (enumeration, variant) = if self.eat("::") {
            (Some(first), self.name()?.0)
        } else if first == "Ok" || first == "Err" {
            (None, first)
        } else {
            return Err(Diagnostic::new(
                self.current().span,
                "patterns must be `Enum::Variant(..)`, `Ok(..)`, `Err(..)` or `_`",
            ));
        };
        let mut bindings = Vec::new();
        if self.eat("(") {
            while !self.eat(")") {
                bindings.push(self.name()?.0);
                if !self.eat(",") {
                    self.require(")")?;
                    break;
                }
            }
        }
        Ok(Pattern::Variant {
            enumeration,
            variant,
            bindings,
        })
    }

    #[inline(never)]
    fn matching(&mut self) -> Result<StatementKind, Diagnostic> {
        let value = self.head()?;
        self.require("{")?;
        let mut arms = Vec::new();
        while !self.eat("}") {
            let span = self.current().span;
            let pattern = self.pattern()?;
            self.require("=>")?;
            let body = if self.at("{") {
                let body = self.block()?;
                self.eat(",");
                body
            } else {
                let span = self.current().span;
                let value = self.nested()?;
                if !self.eat(",") && !self.at("}") {
                    return Err(Diagnostic::new(self.current().span, "expected `,`"));
                }
                vec![Statement {
                    kind: StatementKind::Arm(value),
                    span,
                }]
            };
            arms.push((pattern, body, span));
        }
        Ok(StatementKind::Match { value, arms })
    }

    fn structure(&mut self) -> Result<Struct, Diagnostic> {
        let mut copy = false;
        while self.eat("#") {
            let span = self.current().span;
            self.require("[")?;
            self.require("derive")?;
            self.require("(")?;
            loop {
                let (name, span) = self.name()?;
                match name.as_str() {
                    "Copy" => copy = true,
                    "Clone" => {}
                    _ => {
                        return Err(Diagnostic::new(
                            span,
                            "only `#[derive(Clone, Copy)]` is supported",
                        ));
                    }
                }
                if !self.eat(",") || self.at(")") {
                    break;
                }
            }
            self.require(")")?;
            self.require("]")?;
            if !self.at("struct") {
                return Err(Diagnostic::new(
                    span,
                    "attributes are only supported on structs",
                ));
            }
        }
        self.require("struct")?;
        let (name, span) = self.name()?;
        if !name.starts_with(|character: char| character.is_ascii_uppercase()) {
            return Err(Diagnostic::new(
                span,
                "struct names must start with an uppercase letter",
            ));
        }
        if self.at("<") {
            return Err(Diagnostic::new(
                self.current().span,
                "generics are not implemented yet",
            ));
        }
        self.require("{")?;
        let mut fields = Vec::new();
        while !self.eat("}") {
            let (field, span) = self.name()?;
            self.require(":")?;
            fields.push((field, self.ty()?, span));
            if !self.eat(",") {
                self.require("}")?;
                break;
            }
        }
        Ok(Struct {
            name,
            fields,
            copy,
            span,
        })
    }

    #[inline(never)]
    fn head(&mut self) -> Result<Expression, Diagnostic> {
        let saved = std::mem::replace(&mut self.no_struct, true);
        let value = self.expression(0);
        self.no_struct = saved;
        value
    }

    #[inline(never)]
    fn nested(&mut self) -> Result<Expression, Diagnostic> {
        let saved = std::mem::replace(&mut self.no_struct, false);
        let value = self.expression(0);
        self.no_struct = saved;
        value
    }

    fn function(&mut self) -> Result<Function, Diagnostic> {
        self.require("fn")?;
        let (name, span) = self.name()?;
        let mut generics: Vec<(String, bool)> = Vec::new();
        if self.eat("<") {
            while !self.eat(">") {
                let (parameter, span) = self.name()?;
                if !parameter.starts_with(|character: char| character.is_ascii_uppercase())
                    || Scalar::parse(&parameter).is_some()
                {
                    return Err(Diagnostic::new(
                        span,
                        "type parameters must start with an uppercase letter",
                    ));
                }
                if generics.iter().any(|(other, _)| *other == parameter) {
                    return Err(Diagnostic::new(
                        span,
                        format!("duplicate type parameter `{parameter}`"),
                    ));
                }
                let copy = if self.eat(":") {
                    let (bound, span) = self.name()?;
                    if bound != "Copy" {
                        return Err(Diagnostic::new(
                            span,
                            "the only supported constraint is `Copy`",
                        ));
                    }
                    true
                } else {
                    false
                };
                generics.push((parameter, copy));
                if !self.eat(",") {
                    self.require(">")?;
                    break;
                }
            }
        }
        self.require("(")?;
        let mut parameters = Vec::new();
        if !self.at(")") {
            loop {
                let (name, span) = self.name()?;
                self.require(":")?;
                parameters.push((name, self.ty()?, span));
                if !self.eat(",") || self.at(")") {
                    break;
                }
            }
        }
        self.require(")")?;
        let result = if self.eat("->") {
            self.ty()?
        } else {
            Type::Unit
        };
        let body = self.block()?;
        Ok(Function {
            name,
            generics,
            parameters,
            result,
            body,
            span,
        })
    }

    /// `impl Drop for Name { fn drop(self) { ... } }`, desugared to a function
    /// `Name::drop(self: Name)` that the checker attaches to the struct.
    fn destructor(&mut self) -> Result<Function, Diagnostic> {
        self.require("impl")?;
        let span = self.current().span;
        let (trait_name, trait_span) = self.name()?;
        if trait_name != "Drop" {
            return Err(Diagnostic::new(
                trait_span,
                "only `impl Drop for Type` is supported",
            ));
        }
        self.require("for")?;
        let (owner, _) = self.name()?;
        self.require("{")?;
        self.require("fn")?;
        let (method, method_span) = self.name()?;
        if method != "drop" {
            return Err(Diagnostic::new(method_span, "expected `fn drop(self)`"));
        }
        self.require("(")?;
        let (receiver, receiver_span) = self.name()?;
        if receiver != "self" {
            return Err(Diagnostic::new(receiver_span, "expected `fn drop(self)`"));
        }
        self.require(")")?;
        if self.at("->") {
            return Err(Diagnostic::new(
                self.current().span,
                "destructors return `()`",
            ));
        }
        let body = self.block()?;
        self.require("}")?;
        Ok(Function {
            name: format!("{owner}::drop"),
            generics: Vec::new(),
            parameters: vec![(
                "self".to_string(),
                Type::Struct {
                    name: owner,
                    fields: Vec::new(),
                },
                receiver_span,
            )],
            result: Type::Unit,
            body,
            span,
        })
    }

    fn enter(&mut self) -> Result<(), Diagnostic> {
        self.depth += 1;
        if self.depth > 128 {
            return Err(Diagnostic::new(
                self.current().span,
                "syntax nesting exceeds the compiler limit",
            ));
        }
        Ok(())
    }

    fn block(&mut self) -> Result<Vec<Statement>, Diagnostic> {
        self.enter()?;
        self.require("{")?;
        let mut statements = Vec::new();
        while !self.eat("}") {
            if matches!(self.current().kind, TokenKind::End) {
                return Err(Diagnostic::new(self.current().span, "unterminated block"));
            }
            statements.push(self.statement()?);
        }
        self.depth -= 1;
        Ok(statements)
    }

    fn statement(&mut self) -> Result<Statement, Diagnostic> {
        self.enter()?;
        let span = self.current().span;
        let kind = if self.at("var") {
            return Err(Diagnostic::new(span, "use `let mut` for a mutable binding"));
        } else if self.eat("let") {
            let mutable = self.eat("mut");
            let (name, _) = self.name()?;
            let annotation = if self.eat(":") {
                Some(self.ty()?)
            } else {
                None
            };
            self.require("=")?;
            let value = self.expression(0)?;
            self.require(";")?;
            StatementKind::Bind {
                name,
                mutable,
                annotation,
                value,
            }
        } else if self.eat("return") {
            let value = if self.at(";") {
                Expression {
                    kind: ExpressionKind::Unit,
                    span,
                }
            } else {
                self.expression(0)?
            };
            self.require(";")?;
            StatementKind::Return(value)
        } else if self.eat("if") {
            let condition = self.head()?;
            let then_block = self.block()?;
            let else_block = if self.eat("else") {
                if self.at("if") {
                    vec![self.statement()?]
                } else {
                    self.block()?
                }
            } else {
                Vec::new()
            };
            StatementKind::If {
                condition,
                then_block,
                else_block,
            }
        } else if self.eat("for") {
            let (name, _) = self.name()?;
            self.require("in")?;
            let start = self.head()?;
            self.require("..")?;
            let end = self.head()?;
            let body = self.block()?;
            StatementKind::For {
                name,
                start,
                end,
                body,
            }
        } else if self.eat("while") {
            let condition = self.head()?;
            let body = self.block()?;
            StatementKind::While { condition, body }
        } else if self.eat("loop") {
            StatementKind::Loop(self.block()?)
        } else if self.eat("break") {
            self.require(";")?;
            StatementKind::Break
        } else if self.eat("continue") {
            self.require(";")?;
            StatementKind::Continue
        } else if self.at("{") {
            StatementKind::Block(self.block()?)
        } else if self.eat("match") {
            self.matching()?
        } else if matches!(&self.current().kind, TokenKind::Name(name) if name == "unsafe") {
            return Err(Diagnostic::new(
                span,
                "this statement is not implemented yet",
            ));
        } else {
            self.simple(span)?
        };
        self.depth -= 1;
        Ok(Statement { kind, span })
    }

    /// Expression statements, tails, and the assignment forms `place (op)= value;`.
    #[inline(never)]
    fn simple(&mut self, span: Span) -> Result<StatementKind, Diagnostic> {
        let target = self.expression(0)?;
        let compound = [
            ("+=", Binary::Add),
            ("-=", Binary::Subtract),
            ("*=", Binary::Multiply),
            ("/=", Binary::Divide),
            ("%=", Binary::Remainder),
        ]
        .into_iter()
        .find(|(symbol, _)| self.at(symbol))
        .map(|(_, operation)| operation);
        if compound.is_none() && !self.at("=") {
            if self.at("}") {
                return Ok(StatementKind::Tail(target));
            }
            self.require(";")?;
            return Ok(StatementKind::Evaluate(target));
        }
        self.position += 1;
        let value = self.expression(0)?;
        self.require(";")?;
        Ok(match target.kind {
            ExpressionKind::Index(slice, index) => StatementKind::Store {
                slice: *slice,
                index: *index,
                value,
                compound,
            },
            ExpressionKind::Field(base, field) => {
                let ExpressionKind::Name(name) = base.kind else {
                    return Err(Diagnostic::new(
                        span,
                        "field assignment requires a named struct local",
                    ));
                };
                StatementKind::SetField {
                    name,
                    field,
                    value,
                    compound,
                }
            }
            ExpressionKind::Name(name) => {
                let value = match compound {
                    None => value,
                    Some(operation) => Expression {
                        kind: ExpressionKind::Binary(
                            operation,
                            Box::new(Expression {
                                kind: ExpressionKind::Name(name.clone()),
                                span: target.span,
                            }),
                            Box::new(value),
                        ),
                        span,
                    },
                };
                StatementKind::Assign { name, value }
            }
            _ => {
                return Err(Diagnostic::new(
                    span,
                    "only local, element and field assignment is implemented",
                ));
            }
        })
    }

    fn expression(&mut self, minimum: u8) -> Result<Expression, Diagnostic> {
        self.enter()?;
        let mut left = self.prefix()?;
        left.validate_depth()?;
        loop {
            if self.at("[") {
                let span = self.current().span;
                self.position += 1;
                let index = self.nested()?;
                self.require("]")?;
                left = Expression {
                    kind: ExpressionKind::Index(Box::new(left), Box::new(index)),
                    span,
                };
                left.validate_depth()?;
                continue;
            }
            if self.at("?") {
                let span = self.current().span;
                self.position += 1;
                left = Expression {
                    kind: ExpressionKind::Try(Box::new(left)),
                    span,
                };
                left.validate_depth()?;
                continue;
            }
            if self.eat(".") {
                let (field, span) = self.name()?;
                if !self.at("(") {
                    left = Expression {
                        kind: ExpressionKind::Field(Box::new(left), field),
                        span,
                    };
                    left.validate_depth()?;
                    continue;
                }
                if field != "len" || !self.eat("(") || !self.eat(")") {
                    return Err(Diagnostic::new(
                        span,
                        "only the array/slice `.len()` method is implemented",
                    ));
                }
                left = Expression {
                    kind: ExpressionKind::Length(Box::new(left)),
                    span,
                };
                left.validate_depth()?;
                continue;
            }
            let Some((operation, precedence)) = self.operator() else {
                break;
            };
            if precedence < minimum {
                break;
            }
            let span = self.current().span;
            self.position += 1;
            let right = self.expression(precedence + 1)?;
            left = Expression {
                kind: ExpressionKind::Binary(operation, Box::new(left), Box::new(right)),
                span,
            };
            left.validate_depth()?;
        }
        self.depth -= 1;
        Ok(left)
    }

    fn prefix(&mut self) -> Result<Expression, Diagnostic> {
        let token = self.current().clone();
        let span = token.span;
        for (symbol, constructor) in [
            (
                "-",
                ExpressionKind::Negate as fn(Box<Expression>) -> ExpressionKind,
            ),
            ("!", ExpressionKind::Not),
        ] {
            if self.eat(symbol) {
                return Ok(Expression {
                    kind: constructor(Box::new(self.expression(7)?)),
                    span,
                });
            }
        }
        if self.eat("&") {
            let mutable = self.eat("mut");
            return Ok(Expression {
                kind: ExpressionKind::Borrow(Box::new(self.expression(7)?), mutable),
                span,
            });
        }
        if self.eat("(") {
            if self.eat(")") {
                return Ok(Expression {
                    kind: ExpressionKind::Unit,
                    span,
                });
            }
            let value = self.nested()?;
            self.require(")")?;
            return Ok(value);
        }
        if self.eat("[") {
            let mut values = Vec::new();
            if !self.at("]") {
                loop {
                    values.push(self.nested()?);
                    if !self.eat(",") || self.at("]") {
                        break;
                    }
                }
            }
            self.require("]")?;
            return Ok(Expression {
                kind: ExpressionKind::Array(values),
                span,
            });
        }
        let kind = match token.kind {
            TokenKind::Number(raw) => {
                self.position += 1;
                ExpressionKind::Number(raw)
            }
            TokenKind::Name(ref name) if name == "true" || name == "false" => {
                self.position += 1;
                ExpressionKind::Boolean(name == "true")
            }
            TokenKind::Name(_) => {
                let (name, _) = self.name()?;
                if self.eat("(") {
                    let mut arguments = Vec::new();
                    if !self.at(")") {
                        loop {
                            arguments.push(self.nested()?);
                            if !self.eat(",") || self.at(")") {
                                break;
                            }
                        }
                    }
                    self.require(")")?;
                    ExpressionKind::Call(name, arguments)
                } else if self.eat("::") {
                    let (variant, _) = self.name()?;
                    let mut values = Vec::new();
                    if self.eat("(") {
                        while !self.eat(")") {
                            values.push(self.nested()?);
                            if !self.eat(",") {
                                self.require(")")?;
                                break;
                            }
                        }
                    }
                    ExpressionKind::Path(name, variant, values)
                } else if !self.no_struct
                    && self.at("{")
                    && name.starts_with(|character: char| character.is_ascii_uppercase())
                {
                    self.position += 1;
                    let mut fields = Vec::new();
                    while !self.eat("}") {
                        let (field, field_span) = self.name()?;
                        self.require(":")?;
                        fields.push((field, self.nested()?, field_span));
                        if !self.eat(",") {
                            self.require("}")?;
                            break;
                        }
                    }
                    ExpressionKind::Construct(name, fields)
                } else {
                    ExpressionKind::Name(name)
                }
            }
            _ => return Err(Diagnostic::new(span, "expected an expression")),
        };
        Ok(Expression { kind, span })
    }

    fn operator(&self) -> Option<(Binary, u8)> {
        let TokenKind::Symbol(symbol) = &self.current().kind else {
            return None;
        };
        Some(match *symbol {
            "||" => (Binary::Or, 1),
            "&&" => (Binary::And, 2),
            "==" => (Binary::Equal, 3),
            "!=" => (Binary::NotEqual, 3),
            "<" => (Binary::Less, 4),
            "<=" => (Binary::LessEqual, 4),
            ">" => (Binary::Greater, 4),
            ">=" => (Binary::GreaterEqual, 4),
            "+" => (Binary::Add, 5),
            "-" => (Binary::Subtract, 5),
            "*" => (Binary::Multiply, 6),
            "/" => (Binary::Divide, 6),
            "%" => (Binary::Remainder, 6),
            _ => return None,
        })
    }
}

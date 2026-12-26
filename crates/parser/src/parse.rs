use crate::depth::{self, MAX_NESTING};
use crate::{Token, ast::*, lexer::tokenize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub span: Span,
    pub message: String,
}

impl ParseError {
    pub(crate) fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "byte {}: {}", self.span.start, self.message)
    }
}

impl std::error::Error for ParseError {}

pub fn parse(source: &str) -> Result<Program, ParseError> {
    let program = Parser {
        tokens: tokenize(source)?,
        cursor: 0,
        source,
        nesting: 0,
        named_records: true,
    }
    .program()?;
    depth::validate(&program)?;
    Ok(program)
}

type Parsed<T> = Result<T, ParseError>;

struct Parser<'a> {
    nesting: usize,
    named_records: bool,
    tokens: Vec<(Token, Span)>,
    cursor: usize,
    source: &'a str,
}

enum Entry {
    Statement(Stmt),
    Tail(Expr),
}

impl Parser<'_> {
    fn program(&mut self) -> Parsed<Program> {
        let mut items = Vec::new();
        let mut statements = Vec::new();
        let mut tail = None;
        while self.peek().is_some() {
            if self.is("#")
                || self.is("@")
                || ["fn", "struct", "enum", "impl", "class"]
                    .iter()
                    .any(|word| self.is_word(word))
            {
                items.push(self.item()?);
            } else {
                match self.entry(None)? {
                    Entry::Statement(statement) => statements.push(statement),
                    Entry::Tail(expression) => {
                        tail = Some(Box::new(expression));
                        break;
                    }
                }
            }
        }
        Ok(Program {
            items,
            body: Block { statements, tail },
        })
    }

    fn item(&mut self) -> Parsed<Item> {
        let public = self.eat("@");
        if self.eat("#") {
            let mut name_span = self.span();
            let mut path = vec![self.name()?];
            while self.eat("::") {
                self.check_limit(path.len(), "import path")?;
                if self.eat("{") {
                    let names = self.list("}", |parser| {
                        let span = parser.span();
                        Ok((parser.name()?, span))
                    })?;
                    self.expect(";")?;
                    return Ok(Item::Import {
                        public,
                        paths: names
                            .into_iter()
                            .map(|(name, name_span)| {
                                let mut segments = path.clone();
                                segments.push(name);
                                ImportPath {
                                    segments,
                                    name_span,
                                }
                            })
                            .collect(),
                    });
                }
                name_span = self.span();
                path.push(self.name()?);
            }
            self.expect(";")?;
            return Ok(Item::Import {
                public,
                paths: vec![ImportPath {
                    segments: path,
                    name_span,
                }],
            });
        }
        if self.eat_word("class") {
            let span = self.span();
            let name = self.name()?;
            self.expect("{")?;
            let mut methods = Vec::new();
            while !self.eat("}") {
                methods.push(self.function(false, true)?);
            }
            return Ok(Item::Class {
                public,
                name,
                span,
                methods,
            });
        }
        if self.eat_word("struct") {
            let name = self.name()?;
            let generics = self.generics()?;
            self.expect("{")?;
            let fields = self.list("}", Self::param)?;
            return Ok(Item::Struct {
                public,
                name,
                generics,
                fields,
            });
        }
        if self.eat_word("enum") {
            let name = self.name()?;
            let generics = self.generics()?;
            self.expect("{")?;
            let variants = self.list("}", |parser| {
                let name = parser.name()?;
                let payloads = if parser.eat("(") {
                    parser.list(")", |parser| parser.ty())?
                } else {
                    Vec::new()
                };
                Ok(Variant { name, payloads })
            })?;
            return Ok(Item::Enum {
                public,
                name,
                generics,
                variants,
            });
        }
        if public {
            return Ok(Item::Function(self.function(true, false)?));
        }
        if self.eat_word("impl") {
            if self.is("<") {
                return Err(self
                    .error("declare impl parameters after the record name, as in `impl Box<T>`"));
            }
            let path = self.path()?;
            let generics = self.generics()?;
            let args = generics
                .iter()
                .map(|name| Type::Named {
                    path: vec![name.clone()],
                    args: Vec::new(),
                })
                .collect();
            let target = Type::Named { path, args };
            let capability = self.class_bound()?;
            self.expect("{")?;
            let mut methods = Vec::new();
            while !self.eat("}") {
                let public = self.eat("@");
                methods.push(self.function(public, false)?);
            }
            return Ok(Item::Impl {
                capability,
                target,
                generics,
                methods,
            });
        }
        Ok(Item::Function(self.function(false, false)?))
    }

    fn function(&mut self, public: bool, allow_signature: bool) -> Parsed<Function> {
        let start = if public {
            self.tokens[self.cursor - 1].1.start
        } else {
            self.span().start
        };
        self.expect_word("fn")?;
        let name_span = self.span();
        let name = self.name()?;
        let mut bounds = Vec::new();
        let generics = if self.eat("<") {
            self.list(">", |p| {
                let parameter = p.name()?;
                if let Some(class) = p.class_bound()? {
                    bounds.push((parameter.clone(), class));
                }
                Ok(parameter)
            })?
        } else {
            Vec::new()
        };
        self.expect("(")?;
        let params = self.list(")", Self::function_param)?;
        if params
            .iter()
            .filter(|param| param.variadic.is_some())
            .count()
            > 1
        {
            return Err(self.error("a function can have only one variadic parameter"));
        }
        let return_type = if self.eat("->") {
            Some(self.ty()?)
        } else {
            None
        };
        let header = Span {
            start,
            end: self.previous_end(),
        };
        let has_body = !(allow_signature && self.eat(";"));
        let body = if has_body {
            self.block()?
        } else {
            Block {
                statements: vec![],
                tail: None,
            }
        };
        Ok(Function {
            bounds,
            source: Some(FunctionSource {
                name: name_span,
                header,
                has_body,
            }),
            public,
            name,
            generics,
            params,
            return_type,
            body,
        })
    }

    fn class_bound(&mut self) -> Parsed<Option<ClassRef>> {
        if !self.eat(":") {
            return Ok(None);
        }
        let span = self.span();
        Ok(Some(ClassRef {
            path: self.path()?,
            span,
        }))
    }

    fn generics(&mut self) -> Parsed<Vec<String>> {
        if self.eat("<") {
            self.list(">", Self::name)
        } else {
            Ok(Vec::new())
        }
    }

    fn param(&mut self) -> Parsed<Param> {
        let (name, ty, name_span) = self.binding_name()?;
        Ok(Param {
            name,
            name_span: Some(name_span),
            ty,
            variadic: None,
        })
    }

    fn function_param(&mut self) -> Parsed<Param> {
        let mut parameter = self.param()?;
        if self.eat("...") {
            if parameter.ty.is_none() {
                return Err(self.error("a variadic parameter requires an element type"));
            }
            let mapping = if self.eat("=>") {
                self.expect("{")?;
                Some(self.list("}", Self::mapping_arm)?)
            } else {
                None
            };
            parameter.variadic = Some(Variadic {
                mapping,
                inherited_prefix: Vec::new(),
            });
        }
        Ok(parameter)
    }

    fn mapping_arm(&mut self) -> Parsed<MappingArm> {
        let mut patterns = Vec::new();
        let mut binding: Option<(String, Span)> = None;
        loop {
            let wildcard = self.eat_word("_");
            let pattern = if wildcard { None } else { Some(self.ty()?) };
            let name = if !wildcard || self.is("(") {
                self.expect("(")?;
                let span = self.span();
                let name = self.name()?;
                self.expect(")")?;
                Some((name, span))
            } else {
                None
            };
            if patterns.is_empty() {
                binding = name;
            } else if binding.as_ref().map(|(name, _)| name) != name.as_ref().map(|(name, _)| name)
            {
                return Err(self.error("alternatives in a mapping arm must bind the same name"));
            }
            patterns.push(pattern);
            if !self.eat("|") {
                break;
            }
        }
        self.expect("=>")?;
        Ok(MappingArm {
            patterns,
            binding,
            body: self.expression(0)?,
        })
    }

    fn binding_name(&mut self) -> Parsed<(String, Option<Type>, Span)> {
        let span = self.span();
        let name = self.name()?;
        let ty = if self.eat(":") {
            Some(self.ty()?)
        } else {
            None
        };
        Ok((name, ty, span))
    }

    fn ty(&mut self) -> Parsed<Type> {
        self.nested(|parser| parser.ty_inner())
    }

    fn ty_inner(&mut self) -> Parsed<Type> {
        let ty = if self.eat("[") {
            let element = Box::new(self.ty()?);
            self.expect(";")?;
            let len = Some(self.array_length()?);
            self.expect("]")?;
            Type::Array { element, len }
        } else if self.eat("(") {
            self.expect(")")?;
            Type::Unit
        } else {
            let path = self.path()?;
            let args = if self.eat("<") {
                self.list(">", Self::ty)?
            } else {
                Vec::new()
            };
            Type::Named { path, args }
        };
        let mut dimensions = Vec::new();
        while self.eat("[") {
            self.check_limit(dimensions.len() + 1, "array type")?;
            let len = if self.eat("]") {
                None
            } else {
                let len = self.array_length()?;
                self.expect("]")?;
                Some(len)
            };
            dimensions.push(len);
        }
        Ok(dimensions
            .into_iter()
            .rev()
            .fold(ty, |element, len| Type::Array {
                element: Box::new(element),
                len,
            }))
    }

    fn array_length(&mut self) -> Parsed<ArrayLength> {
        let span = self.span();
        if matches!(self.peek(), Some(Token::Identifier(_))) {
            let name = self.name()?;
            return Ok(ArrayLength::Binding(Box::new(Expr {
                kind: ExprKind::Name(vec![name]),
                span,
            })));
        }
        let Some(Token::Integer(spelling)) = self.bump() else {
            return Err(ParseError::new(span, "expected an array length"));
        };
        spelling
            .replace('_', "")
            .parse()
            .map(ArrayLength::Fixed)
            .map_err(|_| ParseError::new(span, "invalid array length"))
    }

    fn record_context<T>(
        &mut self,
        allowed: bool,
        parse: impl FnOnce(&mut Self) -> Parsed<T>,
    ) -> Parsed<T> {
        let previous = std::mem::replace(&mut self.named_records, allowed);
        let result = parse(self);
        self.named_records = previous;
        result
    }

    fn header_expr(&mut self) -> Parsed<Expr> {
        self.record_context(false, |p| p.expression(0))
    }

    fn enclosed_expr(&mut self) -> Parsed<Expr> {
        self.record_context(true, |p| p.expression(0))
    }

    fn block(&mut self) -> Parsed<Block> {
        self.record_context(true, |p| p.nested(|p| p.block_inner()))
    }

    fn block_inner(&mut self) -> Parsed<Block> {
        self.expect("{")?;
        let mut statements = Vec::new();
        let mut tail = None;
        while !self.eat("}") {
            if self.peek().is_none() {
                return Err(self.error("expected '}' to close block"));
            }
            match self.entry(Some("}"))? {
                Entry::Statement(statement) => statements.push(statement),
                Entry::Tail(expression) => {
                    tail = Some(Box::new(expression));
                    self.expect("}")?;
                    break;
                }
            }
        }
        Ok(Block { statements, tail })
    }

    fn entry(&mut self, terminator: Option<&str>) -> Parsed<Entry> {
        let statement = if self.eat("$") {
            let (name, ty, name_span) = self.binding_name()?;
            self.expect("=")?;
            let value = self.expression(0)?;
            self.expect(";")?;
            Stmt::Bind {
                name,
                name_span,
                ty,
                value,
            }
        } else if self.eat("?") {
            let mut branches = vec![(self.header_expr()?, self.block()?)];
            while self.eat("!?") {
                self.check_limit(branches.len(), "conditional chain")?;
                branches.push((self.header_expr()?, self.block()?));
            }
            let fallback = if self.eat("!") {
                Some(self.block()?)
            } else {
                None
            };
            Stmt::If { branches, fallback }
        } else if self.eat("*") {
            let header = if self.is("{") {
                LoopHeader::Always
            } else if self.is("$") {
                return Err(self.error("use `* name: iterable` for iteration"));
            } else if matches!(
                self.tokens.get(self.cursor..),
                Some([(Token::Identifier(_), _), (Token::Symbol(":"), _), ..])
            ) {
                let name_span = self.span();
                let name = self.name()?;
                self.expect(":")?;
                let iterable = self.header_expr()?;
                let inclusive = self.eat("..=");
                let range_end = if inclusive || self.eat("..") {
                    Some((self.header_expr()?, inclusive))
                } else {
                    None
                };
                LoopHeader::Each {
                    name,
                    name_span,
                    iterable,
                    range_end,
                }
            } else {
                LoopHeader::While(self.header_expr()?)
            };
            Stmt::Loop {
                header,
                body: self.block()?,
            }
        } else if self.eat_word("break") {
            self.expect(";")?;
            Stmt::Break
        } else if self.eat_word("continue") {
            self.expect(";")?;
            Stmt::Continue
        } else if self.eat_word("return") {
            let value = if self.is(";") {
                None
            } else {
                Some(self.expression(0)?)
            };
            self.expect(";")?;
            Stmt::Return(value)
        } else {
            let expression = self.expression(0)?;
            if let Some(op) = self.assign_op() {
                let value = self.expression(0)?;
                self.expect(";")?;
                Stmt::Assign {
                    target: expression,
                    op,
                    value,
                }
            } else if self.eat(";") {
                Stmt::Expr(expression)
            } else if terminator.map_or_else(|| self.peek().is_none(), |end| self.is(end)) {
                return Ok(Entry::Tail(expression));
            } else if matches!(expression.kind, ExprKind::Match { .. } | ExprKind::Block(_)) {
                Stmt::Expr(expression)
            } else {
                return Err(self.error("expected ';' after expression"));
            }
        };
        Ok(Entry::Statement(statement))
    }

    fn assign_op(&mut self) -> Option<AssignOp> {
        let op = match self.peek()? {
            Token::Symbol("=") => AssignOp::Set,
            Token::Symbol("+=") => AssignOp::Add,
            Token::Symbol("-=") => AssignOp::Sub,
            Token::Symbol("*=") => AssignOp::Mul,
            Token::Symbol("/=") => AssignOp::Div,
            Token::Symbol("%=") => AssignOp::Rem,
            _ => return None,
        };
        self.cursor += 1;
        Some(op)
    }

    fn expression(&mut self, min_precedence: u8) -> Parsed<Expr> {
        self.nested(|parser| parser.expression_inner(min_precedence))
    }

    fn expression_inner(&mut self, min_precedence: u8) -> Parsed<Expr> {
        let start = self.span().start;
        let mut expression = self.prefix()?;
        let mut chain = 0;
        while let Some((precedence, op)) = self.binary_op() {
            if precedence < min_precedence {
                break;
            }
            chain += 1;
            self.check_limit(chain, "expression chain")?;
            self.bump();
            if matches!(op, BinaryOp::ShiftLeft | BinaryOp::ShiftRight) {
                self.bump();
            }
            let right = self.expression(precedence + 1)?;
            expression = self.expr(
                start,
                ExprKind::Binary {
                    left: Box::new(expression),
                    op,
                    right: Box::new(right),
                },
            );
        }
        if self.is_word("as")
            && matches!(
                self.tokens.get(self.cursor + 1),
                Some((Token::Identifier(_), _))
            )
        {
            return Err(self.error("Vita does not support `as` casts. Use `T::from(value)` for checked integer conversion"));
        }
        if min_precedence == 0 {
            loop {
                let kind = if self.eat("?") {
                    let yes = self.block()?;
                    self.expect("!")?;
                    let no = self.block()?;
                    ExprKind::If {
                        condition: Box::new(expression),
                        yes,
                        no,
                    }
                } else if self.eat("=>") {
                    self.match_kind(vec![expression])?
                } else {
                    break;
                };
                chain += 1;
                self.check_limit(chain, "expression chain")?;
                expression = self.expr(start, kind);
            }
        }
        Ok(expression)
    }

    fn binary_op(&self) -> Option<(u8, BinaryOp)> {
        let Token::Symbol(symbol) = self.peek()? else {
            return None;
        };
        // Keep individual angle-bracket tokens for nested generic types.
        // In an expression, an adjacent equal pair is a shift operator.
        if matches!(*symbol, "<" | ">")
            && let Some((Token::Symbol(next), span)) = self.tokens.get(self.cursor + 1)
            && next == symbol
            && self.tokens[self.cursor].1.end == span.start
        {
            return Some((
                8,
                if *symbol == "<" {
                    BinaryOp::ShiftLeft
                } else {
                    BinaryOp::ShiftRight
                },
            ));
        }
        Some(match *symbol {
            "||" => (1, BinaryOp::Or),
            "&&" => (2, BinaryOp::And),
            "==" => (3, BinaryOp::Eq),
            "!=" => (3, BinaryOp::Ne),
            "<" => (4, BinaryOp::Lt),
            "<=" => (4, BinaryOp::Le),
            ">" => (4, BinaryOp::Gt),
            ">=" => (4, BinaryOp::Ge),
            "|" => (5, BinaryOp::BitOr),
            "^" => (6, BinaryOp::BitXor),
            "&" => (7, BinaryOp::BitAnd),
            "+" => (9, BinaryOp::Add),
            "-" => (9, BinaryOp::Sub),
            "*" => (10, BinaryOp::Mul),
            "/" => (10, BinaryOp::Div),
            "%" => (10, BinaryOp::Rem),
            _ => return None,
        })
    }

    fn prefix(&mut self) -> Parsed<Expr> {
        self.nested(|parser| parser.prefix_inner())
    }

    fn prefix_inner(&mut self) -> Parsed<Expr> {
        let start = self.span().start;
        if self.eat("&") {
            let operand = self.prefix()?;
            return Ok(self.expr(start, ExprKind::Share(Box::new(operand))));
        }
        let unary = if self.eat("-") {
            Some(UnaryOp::Neg)
        } else if self.eat("!") {
            Some(UnaryOp::Not)
        } else {
            None
        };
        if let Some(op) = unary {
            let value = self.prefix()?;
            return Ok(self.expr(
                start,
                ExprKind::Unary {
                    op,
                    value: Box::new(value),
                },
            ));
        }
        let mut expression = self.primary()?;
        let mut chain = 0;
        loop {
            let kind = if self.eat("(") {
                let mut args = self.list(")", Self::enclosed_expr)?;
                if matches!(&expression.kind, ExprKind::Name(path) if path == &["str", "format"]) {
                    args = self.format_arguments(args, expression.span)?;
                }
                ExprKind::Call {
                    callee: Box::new(expression),
                    args,
                }
            } else if self.eat(".") {
                ExprKind::Field {
                    receiver: Some(Box::new(expression)),
                    name: self.name()?,
                }
            } else if self.eat("[") {
                let first = Box::new(self.enclosed_expr()?);
                let inclusive = self.eat("..=");
                if inclusive || self.eat("..") {
                    let end = Box::new(self.enclosed_expr()?);
                    self.expect("]")?;
                    ExprKind::Slice {
                        inclusive,
                        base: Box::new(expression),
                        start: first,
                        end,
                    }
                } else {
                    self.expect("]")?;
                    ExprKind::Index {
                        base: Box::new(expression),
                        index: first,
                    }
                }
            } else {
                break;
            };
            chain += 1;
            self.check_limit(chain, "postfix chain")?;
            expression = self.expr(start, kind);
        }
        Ok(expression)
    }

    fn format_arguments(&self, args: Vec<Expr>, callee_span: Span) -> Parsed<Vec<Expr>> {
        let mut arguments = args.into_iter();
        let first_arg = arguments.next();
        let Some(Expr {
            kind: ExprKind::Literal(Literal::String(template)),
            span,
        }) = first_arg
        else {
            return Err(ParseError::new(
                first_arg.map_or(callee_span, |arg| arg.span),
                "`str::format` expects a string literal as its first argument",
            ));
        };
        let first = self
            .tokens
            .partition_point(|(_, token)| token.start < span.start);
        let quoted = self.tokens[first..]
            .iter()
            .take_while(|(_, token)| token.end <= span.end)
            .find_map(|(token, span)| matches!(token, Token::String(_)).then_some(span))
            .expect("the parsed string literal has a token");
        let raw = &self.source[quoted.start..quoted.end];
        let mut braces = raw.match_indices(['{', '}']);
        let mut chars = template.char_indices().peekable();
        let mut chunk = String::new();
        let mut values = Vec::new();
        let push_chunk = |values: &mut Vec<Expr>, chunk: &mut String| {
            if !chunk.is_empty() {
                values.push(Expr {
                    kind: ExprKind::Literal(Literal::String(std::mem::take(chunk))),
                    span,
                });
            }
        };
        while let Some((offset, ch)) = chars.next() {
            if !matches!(ch, '{' | '}') {
                chunk.push(ch);
                continue;
            }
            let (raw_offset, _) = braces.next().expect("braces are not escaped by the lexer");
            let start = quoted.start + raw_offset;
            if chars.next_if(|&(_, next)| ch == next).is_some() {
                braces.next();
                chunk.push(ch);
                continue;
            }
            let error = |message| {
                ParseError::new(
                    Span {
                        start,
                        end: start + 1,
                    },
                    message,
                )
            };
            if ch == '}' {
                return Err(error("unmatched '}' in format string"));
            }
            let end = loop {
                match chars.next() {
                    Some((end, '}')) => break end,
                    Some((_, '{')) | None => return Err(error("unclosed '{' in format string")),
                    _ => (),
                }
            };
            braces.next();
            let name = &template[offset + 1..end];
            push_chunk(&mut values, &mut chunk);
            if name.is_empty() {
                let arg = arguments.next().ok_or_else(|| {
                    ParseError::new(
                        Span {
                            start,
                            end: start + 2,
                        },
                        "missing argument for `{}`",
                    )
                })?;
                values.push(arg);
                continue;
            }
            let mut bytes = name.bytes();
            if !bytes
                .next()
                .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
                || !bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
            {
                return Err(error(
                    "expected `{}` or a binding name in format placeholder",
                ));
            }
            values.push(Expr {
                kind: ExprKind::Name(vec![name.into()]),
                span: Span {
                    start: start + 1,
                    end: start + 1 + name.len(),
                },
            });
        }
        if let Some(extra) = arguments.next() {
            return Err(ParseError::new(
                extra.span,
                "format argument has no matching `{}`",
            ));
        }
        push_chunk(&mut values, &mut chunk);
        Ok(values)
    }

    fn primary(&mut self) -> Parsed<Expr> {
        let start = self.span().start;
        let kind = if let Some(literal) = self.literal() {
            ExprKind::Literal(literal)
        } else if self.eat("(") {
            if self.eat(")") {
                ExprKind::Literal(Literal::Unit)
            } else {
                let mut expression = self.enclosed_expr()?;
                if self.eat(",") {
                    let mut subjects = vec![expression];
                    subjects.extend(self.list(")", Self::enclosed_expr)?);
                    if subjects.len() < 2 || !self.eat("=>") {
                        return Err(self.error("a parenthesized match subject list requires at least two values and '=>'"));
                    }
                    self.check_limit(subjects.len(), "match subject arity")?;
                    let kind = self.match_kind(subjects)?;
                    return Ok(self.expr(start, kind));
                }
                self.expect(")")?;
                expression.span = Span {
                    start,
                    end: self.previous_end(),
                };
                return Ok(expression);
            }
        } else if self.eat("[") {
            self.array()?
        } else if self.eat(".") {
            if self.eat("{") {
                self.record_literal(None)?
            } else if matches!(self.peek(), Some(Token::Identifier(_))) {
                ExprKind::Field {
                    receiver: None,
                    name: self.name()?,
                }
            } else {
                ExprKind::Name(vec!["#receiver".into()])
            }
        } else if self.eat("|") {
            let params = self.list("|", Self::param)?;
            ExprKind::Lambda {
                params,
                body: Box::new(self.expression(0)?),
            }
        } else if self.eat("||") {
            ExprKind::Lambda {
                params: Vec::new(),
                body: Box::new(self.expression(0)?),
            }
        } else if self.is("{") {
            ExprKind::Block(self.block()?)
        } else if matches!(self.peek(), Some(Token::Identifier(_))) {
            let path = self.path()?;
            if self.named_records && self.eat("{") {
                self.record_literal(Some(Type::Named {
                    path,
                    args: Vec::new(),
                }))?
            } else if self.named_records && self.is("<") {
                // A type argument list only commits when followed by a record body.
                let saved = self.cursor;
                self.bump();
                match self.list(">", Self::ty) {
                    Ok(args) if self.eat("{") => {
                        self.record_literal(Some(Type::Named { path, args }))?
                    }
                    _ => {
                        self.cursor = saved;
                        ExprKind::Name(path)
                    }
                }
            } else {
                ExprKind::Name(path)
            }
        } else {
            return Err(self.error("expected an expression"));
        };
        Ok(self.expr(start, kind))
    }

    fn record_literal(&mut self, ty: Option<Type>) -> Parsed<ExprKind> {
        let fields = self.list("}", |p| {
            let name = p.name()?;
            p.expect("=")?;
            Ok((name, p.enclosed_expr()?))
        })?;
        Ok(ExprKind::Record { ty, fields })
    }

    fn match_kind(&mut self, subjects: Vec<Expr>) -> Parsed<ExprKind> {
        self.expect("{")?;
        let cases = self.list("}", |parser| {
            let mut patterns = Vec::new();
            loop {
                let mut alternatives = vec![parser.pattern()?];
                while parser.eat("|") {
                    alternatives.push(parser.pattern()?);
                    parser.check_limit(alternatives.len(), "pattern alternatives")?;
                }
                patterns.push(alternatives);
                parser.check_limit(patterns.len(), "match pattern arity")?;
                if !parser.eat(",") {
                    break;
                }
            }
            parser.expect("=>")?;
            let body = parser.enclosed_expr()?;
            Ok(Case { patterns, body })
        })?;
        Ok(ExprKind::Match { subjects, cases })
    }

    fn pattern(&mut self) -> Parsed<Pattern> {
        if self.eat_word("_") {
            return Ok(Pattern::Wildcard);
        }
        if self.eat("-") {
            return match self.literal() {
                Some(Literal::Integer(value)) => {
                    Ok(Pattern::Literal(Literal::Integer(format!("-{value}"))))
                }
                Some(Literal::Float(value)) => {
                    Ok(Pattern::Literal(Literal::Float(format!("-{value}"))))
                }
                _ => Err(self.error("expected a numeric pattern after '-'")),
            };
        }
        if let Some(literal) = self.literal() {
            return Ok(Pattern::Literal(literal));
        }
        let mut path = self.path()?;
        if let [name] = path.as_slice() {
            if !is_result_variant(name) {
                return Err(self.error("expected a qualified enum variant pattern"));
            }
            path.insert(0, "Result".into());
        }
        let bindings = if self.eat("(") {
            self.list(")", |parser| {
                if parser.is("$") {
                    return Err(parser.error("write the payload name directly in a variant pattern, as in `Result::Ok(value)`"));
                }
                let span = parser.span();
                Ok((parser.name()?, span))
            })?
        } else {
            Vec::new()
        };
        Ok(Pattern::Variant { path, bindings })
    }

    fn literal(&mut self) -> Option<Literal> {
        let literal = match self.peek()? {
            Token::Integer(value) => Literal::Integer(value.clone()),
            Token::Float(value) => Literal::Float(value.clone()),
            Token::String(value) => Literal::String(value.clone()),
            Token::Char(value) => Literal::Char(*value),
            Token::Identifier(value) if value == "true" || value == "false" => {
                Literal::Bool(value == "true")
            }
            _ => return None,
        };
        self.cursor += 1;
        Some(literal)
    }

    fn path(&mut self) -> Parsed<Vec<String>> {
        let mut path = vec![self.name()?];
        while self.eat("::") {
            self.check_limit(path.len(), "qualified name")?;
            path.push(self.name()?);
        }
        Ok(path)
    }

    fn name(&mut self) -> Parsed<String> {
        let span = self.span();
        match self.bump() {
            Some(Token::Identifier(name))
                if !matches!(
                    name.as_str(),
                    "fn" | "impl"
                        | "struct"
                        | "enum"
                        | "break"
                        | "continue"
                        | "return"
                        | "true"
                        | "false"
                ) =>
            {
                Ok(name)
            }
            _ => Err(ParseError::new(span, "expected an identifier")),
        }
    }

    fn array(&mut self) -> Parsed<ExprKind> {
        if self.eat("]") {
            return Ok(ExprKind::Array(Vec::new()));
        }
        let first = self.enclosed_expr()?;
        if self.eat(";") {
            let count = self.enclosed_expr()?;
            self.expect("]")?;
            return Ok(ExprKind::ArrayRepeat {
                value: Box::new(first),
                count: Box::new(count),
            });
        }
        let mut elements = vec![first];
        if !self.eat("]") {
            self.expect(",")?;
            elements.extend(self.list("]", Self::enclosed_expr)?);
        }
        Ok(ExprKind::Array(elements))
    }

    fn list<T>(
        &mut self,
        end: &str,
        mut entry: impl FnMut(&mut Self) -> Parsed<T>,
    ) -> Parsed<Vec<T>> {
        let mut values = Vec::new();
        while !self.eat(end) {
            values.push(entry(self)?);
            if self.eat(end) {
                break;
            }
            self.expect(",")?;
        }
        Ok(values)
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.cursor).map(|(token, _)| token)
    }

    fn bump(&mut self) -> Option<Token> {
        let token = self.peek()?.clone();
        self.cursor += 1;
        Some(token)
    }

    fn is(&self, spelling: &str) -> bool {
        match self.peek() {
            Some(Token::Symbol(symbol)) => *symbol == spelling,
            Some(Token::Bind) => spelling == "$",
            _ => false,
        }
    }

    fn is_word(&self, spelling: &str) -> bool {
        matches!(self.peek(), Some(Token::Identifier(word)) if word == spelling)
    }

    fn eat(&mut self, spelling: &str) -> bool {
        let found = self.is(spelling);
        self.cursor += usize::from(found);
        found
    }

    fn eat_word(&mut self, spelling: &str) -> bool {
        let found = self.is_word(spelling);
        self.cursor += usize::from(found);
        found
    }

    fn expect(&mut self, spelling: &str) -> Parsed<()> {
        if self.eat(spelling) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{spelling}'")))
        }
    }

    fn expect_word(&mut self, spelling: &str) -> Parsed<()> {
        if self.eat_word(spelling) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{spelling}'")))
        }
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        self.check_limit(self.nesting, "syntax nesting")?;
        self.nesting += 1;
        let result = parse(self);
        self.nesting -= 1;
        result
    }

    fn check_limit(&self, depth: usize, kind: &str) -> Parsed<()> {
        if depth < MAX_NESTING {
            Ok(())
        } else {
            Err(self.error(format!("{kind} exceeds the compiler limit")))
        }
    }

    fn span(&self) -> Span {
        self.tokens.get(self.cursor).map_or(
            Span {
                start: self.source.len(),
                end: self.source.len(),
            },
            |(_, span)| *span,
        )
    }

    fn previous_end(&self) -> usize {
        self.tokens[self.cursor - 1].1.end
    }

    fn expr(&self, start: usize, kind: ExprKind) -> Expr {
        Expr {
            kind,
            span: Span {
                start,
                end: self.previous_end(),
            },
        }
    }

    fn error(&self, message: impl Into<String>) -> ParseError {
        ParseError::new(self.span(), message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_binding_span_points_inside_original_literal() {
        let source = r#"str::format((
            // {ignore this}
            "ก\n {{}} {name}"
        ))"#;
        let program = parse(source).unwrap();
        let ExprKind::Call { args, .. } = &program.body.tail.unwrap().kind else {
            panic!("expected a call");
        };
        let [chunk, binding] = args.as_slice() else {
            panic!("expected a literal chunk and a binding");
        };
        assert!(
            matches!(&chunk.kind, ExprKind::Literal(Literal::String(text)) if text == "ก\n {} ")
        );
        assert!(matches!(&binding.kind, ExprKind::Name(path) if path == &["name"]));
        assert_eq!(&source[binding.span.start..binding.span.end], "name");
    }

    #[test]
    fn format_arity_errors_point_to_the_unfilled_slot_or_unused_argument() {
        for (source, expected_site) in [
            (r#"str::format("🌸 {{}} {} {}", 1)"#, "{}"),
            (r#"str::format("{{}}", 122 + 1)"#, "122 + 1"),
        ] {
            let error = parse(source).unwrap_err();
            let start = source.rfind(expected_site).unwrap();
            assert_eq!(
                error.span,
                Span {
                    start,
                    end: start + expected_site.len()
                }
            );
        }
    }

    #[test]
    fn first_array_dimension_is_outermost() {
        let program = parse("fn shape(grid: i32[2][3]) {}").unwrap();
        let Item::Function(function) = &program.items[0] else {
            panic!("expected a function");
        };
        let Some(Type::Array {
            element,
            len: Some(ArrayLength::Fixed(2)),
        }) = &function.params[0].ty
        else {
            panic!("expected an outer dimension of length 2");
        };
        assert!(matches!(
            **element,
            Type::Array {
                len: Some(ArrayLength::Fixed(3)),
                ..
            }
        ));
    }
}

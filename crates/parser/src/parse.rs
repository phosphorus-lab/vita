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
        end: source.len(),
        nesting: 0,
    }
    .program()?;
    depth::validate(&program)?;
    Ok(program)
}

type Parsed<T> = Result<T, ParseError>;

struct Parser {
    nesting: usize,
    tokens: Vec<(Token, Span)>,
    cursor: usize,
    end: usize,
}

enum Entry {
    Statement(Stmt),
    Tail(Expr),
}

impl Parser {
    fn program(&mut self) -> Parsed<Program> {
        let mut items = Vec::new();
        let mut statements = Vec::new();
        let mut tail = None;
        while self.peek().is_some() {
            if self.is("#")
                || self.is("@")
                || ["fn", "struct", "enum", "impl"]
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
        if self.eat("#") {
            let mut path = vec![self.name()?];
            while self.eat("::") {
                self.check_limit(path.len(), "import path")?;
                if self.eat("{") {
                    let names = self.list("}", Self::name)?;
                    self.expect(";")?;
                    return Ok(Item::Import {
                        paths: names
                            .into_iter()
                            .map(|name| {
                                let mut path = path.clone();
                                path.push(name);
                                path
                            })
                            .collect(),
                    });
                }
                path.push(self.name()?);
            }
            self.expect(";")?;
            return Ok(Item::Import { paths: vec![path] });
        }
        if self.eat_word("struct") {
            let name = self.name()?;
            let generics = self.generics()?;
            self.expect("{")?;
            let fields = self.list("}", Self::param)?;
            return Ok(Item::Struct {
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
                let payload = if parser.eat("(") {
                    let payload = parser.ty()?;
                    parser.expect(")")?;
                    Some(payload)
                } else {
                    None
                };
                Ok(Variant { name, payload })
            })?;
            return Ok(Item::Enum {
                name,
                generics,
                variants,
            });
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
            self.expect("{")?;
            let mut methods = Vec::new();
            while !self.eat("}") {
                methods.push(self.function()?);
            }
            return Ok(Item::Impl {
                target,
                generics,
                methods,
            });
        }
        Ok(Item::Function(self.function()?))
    }

    fn function(&mut self) -> Parsed<Function> {
        let public = self.eat("@");
        self.expect_word("fn")?;
        let name = self.name()?;
        let generics = self.generics()?;
        self.expect("(")?;
        let params = self.list(")", Self::param)?;
        let return_type = if self.eat("->") {
            Some(self.ty()?)
        } else {
            None
        };
        let body = self.block()?;
        Ok(Function {
            public,
            name,
            generics,
            params,
            return_type,
            body,
        })
    }

    fn generics(&mut self) -> Parsed<Vec<String>> {
        if self.eat("<") {
            self.list(">", Self::name)
        } else {
            Ok(Vec::new())
        }
    }

    fn param(&mut self) -> Parsed<Param> {
        self.expect("$")?;
        let (name, ty, name_span) = self.binding_name()?;
        Ok(Param {
            name,
            name_span: Some(name_span),
            ty,
        })
    }

    fn binding_name(&mut self) -> Parsed<(String, Option<Type>, Span)> {
        if self.is("(") {
            let ty = self.ty()?;
            let span = self.span();
            return Ok((self.name()?, Some(ty), span));
        }
        let start = self.cursor;
        let span = self.span();
        let first = self.name()?;
        if self.is("::")
            || self.is("<")
            || self.is("[")
            || matches!(self.peek(), Some(Token::Identifier(_)))
        {
            self.cursor = start;
            let ty = self.ty()?;
            let span = self.span();
            Ok((self.name()?, Some(ty), span))
        } else {
            Ok((first, None, span))
        }
    }

    fn ty(&mut self) -> Parsed<Type> {
        self.nested(|parser| parser.ty_inner())
    }

    fn ty_inner(&mut self) -> Parsed<Type> {
        let ty = if self.eat("(") {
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
                let span = self.span();
                let Some(Token::Integer(spelling)) = self.bump() else {
                    return Err(ParseError::new(span, "expected an array length"));
                };
                let len = spelling
                    .replace('_', "")
                    .parse()
                    .map_err(|_| ParseError::new(span, "invalid array length"))?;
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

    fn block(&mut self) -> Parsed<Block> {
        self.nested(|parser| parser.block_inner())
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
            let mut branches = vec![(self.expression(0)?, self.block()?)];
            while self.eat("!?") {
                self.check_limit(branches.len(), "conditional chain")?;
                branches.push((self.expression(0)?, self.block()?));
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
            } else if self.eat("$") {
                let name_span = self.span();
                let name = self.name()?;
                self.expect(":")?;
                LoopHeader::Each {
                    name,
                    name_span,
                    iterable: self.expression(0)?,
                }
            } else {
                LoopHeader::While(self.expression(0)?)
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
                    self.expect("{")?;
                    let cases = self.list("}", |parser| {
                        let pattern = parser.pattern()?;
                        parser.expect("=>")?;
                        let body = parser.expression(0)?;
                        Ok(Case { pattern, body })
                    })?;
                    ExprKind::Match {
                        value: Box::new(expression),
                        cases,
                    }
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
        Some(match *symbol {
            "||" => (1, BinaryOp::Or),
            "&&" => (2, BinaryOp::And),
            "==" => (3, BinaryOp::Eq),
            "!=" => (3, BinaryOp::Ne),
            "<" => (4, BinaryOp::Lt),
            "<=" => (4, BinaryOp::Le),
            ">" => (4, BinaryOp::Gt),
            ">=" => (4, BinaryOp::Ge),
            "+" => (5, BinaryOp::Add),
            "-" => (5, BinaryOp::Sub),
            "*" => (6, BinaryOp::Mul),
            "/" => (6, BinaryOp::Div),
            "%" => (6, BinaryOp::Rem),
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
                let args = self.list(")", |parser| parser.expression(0))?;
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
                let first = Box::new(self.expression(0)?);
                if self.eat("..") {
                    let end = Box::new(self.expression(0)?);
                    self.expect("]")?;
                    ExprKind::Slice {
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

    fn primary(&mut self) -> Parsed<Expr> {
        let start = self.span().start;
        let kind = if let Some(literal) = self.literal() {
            ExprKind::Literal(literal)
        } else if self.eat("(") {
            if self.eat(")") {
                ExprKind::Literal(Literal::Unit)
            } else {
                let mut expression = self.expression(0)?;
                self.expect(")")?;
                expression.span = Span {
                    start,
                    end: self.previous_end(),
                };
                return Ok(expression);
            }
        } else if self.eat("[") {
            ExprKind::Array(self.list("]", |parser| parser.expression(0))?)
        } else if self.eat(".") {
            if self.eat("{") {
                let fields = self.list("}", |parser| {
                    let name = parser.name()?;
                    parser.expect("=")?;
                    Ok((name, parser.expression(0)?))
                })?;
                ExprKind::Record { fields }
            } else {
                ExprKind::Field {
                    receiver: None,
                    name: self.name()?,
                }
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
            ExprKind::Name(self.path()?)
        } else {
            return Err(self.error("expected an expression"));
        };
        Ok(self.expr(start, kind))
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
        let path = self.path()?;
        if path.len() < 2 {
            return Err(self.error("expected a qualified enum variant pattern"));
        }
        let (payload, payload_span) = if self.eat("(") {
            self.expect("$")?;
            let span = self.span();
            let name = self.name()?;
            self.expect(")")?;
            (Some(name), Some(span))
        } else {
            (None, None)
        };
        Ok(Pattern::Variant {
            path,
            payload,
            payload_span,
        })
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
                start: self.end,
                end: self.end,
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
    fn first_array_dimension_is_outermost() {
        let program = parse("fn shape($i32[2][3] grid) {}").unwrap();
        let Item::Function(function) = &program.items[0] else {
            panic!("expected a function");
        };
        let Some(Type::Array {
            element,
            len: Some(2),
        }) = &function.params[0].ty
        else {
            panic!("expected an outer dimension of length 2");
        };
        assert!(matches!(**element, Type::Array { len: Some(3), .. }));
    }
}

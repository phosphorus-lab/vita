use crate::ast::Span;
use crate::parse::ParseError;
use crate::token::Token;

pub fn lex(source: &str) -> Result<Vec<Token>, char> {
    tokenize(source)
        .map(|tokens| tokens.into_iter().map(|(token, _)| token).collect())
        .map_err(|error| source[error.span.start..].chars().next().unwrap_or('\0'))
}

const COMPOUND: &[&str] = &[
    "::", "!?", "=>", "->", "...", "..=", "..", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=",
    "*=", "/=", "%=",
];
const SINGLE: &[&str] = &[
    "@", "#", "(", ")", "{", "}", "[", "]", "?", "!", ":", ";", ",", ".", "=", "<", ">", "&", "|",
    "+", "-", "*", "/", "%", "^",
];

pub(crate) fn tokenize(source: &str) -> Result<Vec<(Token, Span)>, ParseError> {
    let mut tokens = Vec::new();
    let mut offset = 0;
    while let Some(ch) = source[offset..].chars().next() {
        let start = offset;
        offset += ch.len_utf8();
        let token = match ch {
            c if c.is_whitespace() => continue,
            '/' if source[offset..].starts_with('/') => {
                offset = source[offset..]
                    .find('\n')
                    .map_or(source.len(), |len| offset + len);
                continue;
            }
            '/' if source[offset..].starts_with('*') => {
                offset = block_comment_end(source, start)?;
                continue;
            }
            '$' => Token::Bind,
            c if c.is_ascii_alphabetic() || c == '_' => {
                offset += ascii_prefix(&source[offset..], |b| {
                    b.is_ascii_alphanumeric() || b == b'_'
                });
                Token::Identifier(source[start..offset].into())
            }
            c if c.is_ascii_digit() => {
                let (end, float) = number(source, offset);
                offset = end;
                let spelling = source[start..offset].into();
                if float {
                    Token::Float(spelling)
                } else {
                    Token::Integer(spelling)
                }
            }
            '"' | '\'' => {
                let (value, end) = quoted(source, start, ch)?;
                offset = end;
                if ch == '\'' {
                    let mut chars = value.chars();
                    match (chars.next(), chars.next()) {
                        (Some(ch), None) => Token::Char(ch),
                        _ => {
                            return Err(ParseError::new(
                                Span { start, end },
                                "expected exactly one character in character literal",
                            ));
                        }
                    }
                } else {
                    Token::String(value)
                }
            }
            _ => {
                let Some(symbol) = COMPOUND
                    .iter()
                    .chain(SINGLE)
                    .find(|symbol| source[start..].starts_with(**symbol))
                else {
                    return Err(ParseError::new(
                        Span { start, end: offset },
                        format!("unexpected character {ch:?}"),
                    ));
                };
                offset = start + symbol.len();
                Token::Symbol(symbol)
            }
        };
        tokens.push((token, Span { start, end: offset }));
    }
    Ok(tokens)
}

fn block_comment_end(source: &str, start: usize) -> Result<usize, ParseError> {
    let bytes = source.as_bytes();
    let mut offset = start + 2;
    let mut depth = 1;
    while offset + 1 < bytes.len() {
        match (bytes[offset], bytes[offset + 1]) {
            (b'/', b'*') => depth += 1,
            (b'*', b'/') => {
                depth -= 1;
                if depth == 0 {
                    return Ok(offset + 2);
                }
            }
            _ => {
                offset += 1;
                continue;
            }
        }
        offset += 2;
    }
    Err(ParseError::new(
        Span {
            start,
            end: start + 2,
        },
        "unterminated block comment",
    ))
}

fn ascii_prefix(text: &str, allowed: impl Fn(u8) -> bool) -> usize {
    text.bytes().take_while(|&b| allowed(b)).count()
}

fn number(source: &str, mut offset: usize) -> (usize, bool) {
    let digits = |b: u8| b.is_ascii_digit() || b == b'_';
    offset += ascii_prefix(&source[offset..], digits);
    let mut float = false;
    if source.as_bytes().get(offset) == Some(&b'.')
        && source
            .as_bytes()
            .get(offset + 1)
            .is_some_and(u8::is_ascii_digit)
    {
        float = true;
        offset += 1 + ascii_prefix(&source[offset + 1..], digits);
    }
    if matches!(source.as_bytes().get(offset), Some(b'e' | b'E')) {
        let exponent = offset + 1;
        let exponent =
            exponent + usize::from(matches!(source.as_bytes().get(exponent), Some(b'+' | b'-')));
        if source
            .as_bytes()
            .get(exponent)
            .is_some_and(u8::is_ascii_digit)
        {
            offset = exponent + ascii_prefix(&source[exponent..], digits);
            float = true;
        }
    }
    let suffix = ascii_prefix(&source[offset..], |b| b.is_ascii_alphanumeric());
    if suffix != 0 {
        float |= matches!(
            &source[offset..offset + suffix],
            "f16" | "bf16" | "f32" | "f64" | "f128"
        );
        offset += suffix;
    }
    (offset, float)
}

fn quoted(source: &str, start: usize, quote: char) -> Result<(String, usize), ParseError> {
    let mut value = String::new();
    let mut chars = source[start + 1..].char_indices();
    while let Some((relative, ch)) = chars.next() {
        let position = start + 1 + relative;
        match ch {
            ch if ch == quote => return Ok((value, position + 1)),
            '\n' | '\r' => break,
            '\\' => match chars.next() {
                Some((_, 'n')) => value.push('\n'),
                Some((_, 'r')) => value.push('\r'),
                Some((_, 't')) => value.push('\t'),
                Some((_, '0')) => value.push('\0'),
                Some((_, '\\')) => value.push('\\'),
                Some((_, '\'')) => value.push('\''),
                Some((_, '"')) => value.push('"'),
                Some((_, bad)) => {
                    return Err(ParseError::new(
                        Span {
                            start: position,
                            end: position + 1 + bad.len_utf8(),
                        },
                        format!("unknown escape {bad:?}"),
                    ));
                }
                None => break,
            },
            _ => value.push(ch),
        }
    }
    Err(ParseError::new(
        Span {
            start,
            end: start + 1,
        },
        "unterminated quoted literal",
    ))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Bind,
    Identifier(String),
    Integer(String),
    Float(String),
    String(String),
    Char(char),
    Symbol(&'static str),
}

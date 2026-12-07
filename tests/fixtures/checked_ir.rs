// Construct proof inputs directly because redesign collections use managed maps,
// while loop-bounds/v1 applies to fixed storage and borrowed slices.
use vita::diagnostic::Span;
use vita::ir::{
    Binary, Block, Expression, ExpressionKind as E, Function, Local, Scalar, Statement as S, Type,
};

pub(super) fn program_with_return(value: Expression, result: Scalar) -> vita::Program {
    program(vec![function(
        "main",
        vec![],
        result,
        vec![],
        block([S::Return(value)]),
    )])
}

pub(super) fn freestanding_scalars() -> vita::Program {
    let i64 = Scalar::Integer {
        bits: 64,
        signed: true,
    };
    let u64 = Scalar::Integer {
        bits: 64,
        signed: false,
    };
    let u8 = Scalar::Integer {
        bits: 8,
        signed: false,
    };
    let bool = Type::Scalar(Scalar::Bool);
    let values = [
        integer(i64, -42),
        integer(u8, 0),
        expression(bool.clone(), E::Boolean(true)),
        expression(bool, E::Boolean(false)),
        integer(u64, i128::from(u64::MAX)),
        integer(i64, i128::from(i64::MIN)),
    ];
    let mut body = block(values.map(|value| S::Print {
        value,
        newline: true,
    }));
    body.statements.push(S::Return(integer(i64, 7)));
    body.returns = true;
    program(vec![function("main", vec![], i64, vec![], body)])
}

const SPAN: Span = Span::new(1, 1);
const I8: Scalar = Scalar::Integer {
    bits: 8,
    signed: true,
};
pub(super) const I32: Scalar = Scalar::Integer {
    bits: 32,
    signed: true,
};
pub(super) const USIZE: Scalar = Scalar::Usize;

fn expression(ty: Type, kind: E) -> Expression {
    Expression {
        ty,
        kind,
        span: SPAN,
    }
}

pub(super) fn integer(ty: Scalar, value: i128) -> Expression {
    expression(Type::Scalar(ty), E::Integer(value))
}

fn read(ty: Type, local: usize) -> Expression {
    expression(ty, E::Local(local))
}

pub(super) fn binary(operation: Binary, left: Expression, right: Expression) -> Expression {
    expression(
        left.ty.clone(),
        E::CheckedBinary {
            operation,
            left: Box::new(left),
            right: Box::new(right),
        },
    )
}

fn index(element: Scalar, slice: Expression, index: Expression) -> Expression {
    expression(
        Type::Scalar(element),
        E::IndexChecked {
            slice: Box::new(slice),
            index: Box::new(index),
        },
    )
}

fn local(name: &str, ty: Type, mutable: bool) -> Local {
    Local {
        name: name.into(),
        ty,
        mutable,
        drop: None,
    }
}

fn block<const N: usize>(statements: [S; N]) -> Block {
    Block {
        returns: matches!(statements.last(), Some(S::Return(_))),
        statements: statements.into(),
        locals: Vec::new(),
    }
}

fn function(
    name: &str,
    parameters: Vec<usize>,
    result: Scalar,
    locals: Vec<Local>,
    body: Block,
) -> Function {
    Function {
        name: name.into(),
        parameters,
        result: Type::Scalar(result),
        receiver: false,
        locals,
        body,
    }
}

fn program(functions: Vec<Function>) -> vita::Program {
    vita::Program {
        source_files: Vec::new(),
        structs: Vec::new(),
        entry: functions.len() - 1,
        functions,
    }
}

pub(super) fn sum_program(data: &[i128], case: BoundsCase) -> vita::Program {
    let slice = Type::Slice(I32, false);
    let array = Type::Array(I32, data.len());
    let word = Type::Scalar(USIZE);
    let number = Type::Scalar(I32);
    let length = expression(word.clone(), E::Length(Box::new(read(slice.clone(), 0))));
    let index_read = read(word.clone(), 3);
    let element_index = if matches!(case, BoundsCase::OffsetIndex) {
        binary(Binary::Add, index_read.clone(), integer(USIZE, 1))
    } else {
        index_read.clone()
    };
    let root = usize::from(matches!(case, BoundsCase::OtherRoot));
    let accumulate = S::Assign {
        local: 2,
        value: binary(
            Binary::Add,
            read(number.clone(), 2),
            index(I32, read(slice.clone(), root), element_index),
        ),
    };
    let iteration = if matches!(case, BoundsCase::While) {
        S::While {
            condition: expression(
                Type::Scalar(Scalar::Bool),
                E::Compare {
                    operation: Binary::Less,
                    left: Box::new(index_read.clone()),
                    right: Box::new(length),
                },
            ),
            body: block([
                accumulate,
                S::Assign {
                    local: 3,
                    value: binary(Binary::Add, index_read, integer(USIZE, 1)),
                },
            ]),
            span: SPAN,
        }
    } else {
        let end = if matches!(case, BoundsCase::ArbitraryEnd) {
            integer(USIZE, 3)
        } else {
            length
        };
        S::For {
            index: 3,
            start: integer(USIZE, i128::from(matches!(case, BoundsCase::NonzeroStart))),
            end,
            body: block([accumulate]),
            span: SPAN,
        }
    };
    let sum = function(
        "sum",
        vec![0, 1],
        I32,
        vec![
            local("data", slice.clone(), false),
            local("other", slice.clone(), false),
            local("total", number.clone(), true),
            local("index", word, matches!(case, BoundsCase::While)),
        ],
        block([
            S::Initialize {
                local: 2,
                value: integer(I32, 0),
            },
            S::Initialize {
                local: 3,
                value: integer(USIZE, 0),
            },
            iteration,
            S::Return(read(number.clone(), 2)),
        ]),
    );
    let borrowed = expression(slice, E::SharedSlice(0));
    let main = function(
        "main",
        vec![],
        I32,
        vec![local("data", array.clone(), false)],
        block([
            S::Initialize {
                local: 0,
                value: expression(
                    array,
                    E::Array(data.iter().map(|&value| integer(I32, value)).collect()),
                ),
            },
            S::Return(expression(
                number,
                E::Call {
                    function: 0,
                    arguments: vec![borrowed.clone(), borrowed],
                },
            )),
        ]),
    );
    program(vec![sum, main])
}

#[derive(Clone, Copy, Debug)]
pub(super) enum BoundsCase {
    Canonical,
    NonzeroStart,
    OtherRoot,
    OffsetIndex,
    ArbitraryEnd,
    While,
}

pub(super) fn scale_program(data: i128, factors: impl IntoIterator<Item = i128>) -> vita::Program {
    let number = Type::Scalar(I8);
    let array = Type::Array(I8, 1);
    let slice = Type::Slice(I8, false);
    let scale = function(
        "scale",
        vec![0, 1],
        I8,
        vec![
            local("data", slice.clone(), false),
            local("factor", number.clone(), false),
        ],
        block([S::Return(binary(
            Binary::Multiply,
            index(I8, read(slice.clone(), 0), integer(USIZE, 0)),
            read(number.clone(), 1),
        ))]),
    );
    let mut main = function(
        "main",
        vec![],
        I8,
        vec![
            local("data", array.clone(), false),
            local("product", number.clone(), true),
        ],
        block([
            S::Initialize {
                local: 0,
                value: expression(array, E::Array(vec![integer(I8, data)])),
            },
            S::Initialize {
                local: 1,
                value: integer(I8, 0),
            },
        ]),
    );
    main.body
        .statements
        .extend(factors.into_iter().map(|factor| S::Assign {
            local: 1,
            value: expression(
                number.clone(),
                E::Call {
                    function: 0,
                    arguments: vec![
                        expression(slice.clone(), E::SharedSlice(0)),
                        integer(I8, factor),
                    ],
                },
            ),
        }));
    main.body.statements.push(S::Return(read(number, 1)));
    main.body.returns = true;
    program(vec![scale, main])
}

pub(super) fn training_program() -> vita::Program {
    let mut factors = [1; 20];
    factors[7] = 3;
    scale_program(10, factors)
}

pub(super) fn successor_program() -> vita::Program {
    let word = Type::Scalar(USIZE);
    let loop_body = [
        (1, Binary::Add, 1),
        (1, Binary::Add, 2),
        (2, Binary::Add, 1),
        (1, Binary::Subtract, 0),
    ]
    .map(|(local, op, right)| S::Assign {
        local: 0,
        value: binary(
            Binary::Add,
            read(word.clone(), 0),
            binary(op, read(word.clone(), local), integer(USIZE, right)),
        ),
    });
    program(vec![function(
        "main",
        vec![],
        USIZE,
        vec![
            local("total", word.clone(), true),
            local("index", word.clone(), false),
            local("other", word.clone(), true),
        ],
        block([
            S::Initialize {
                local: 0,
                value: integer(USIZE, 0),
            },
            S::Initialize {
                local: 2,
                value: integer(USIZE, 0),
            },
            S::For {
                index: 1,
                start: integer(USIZE, 0),
                end: integer(USIZE, 4),
                body: block(loop_body),
                span: SPAN,
            },
            S::Return(read(word, 0)),
        ]),
    )])
}

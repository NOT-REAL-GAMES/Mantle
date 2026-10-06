//! Internal typed bytecode. No serialized or stable bytecode format is promised.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Number,
    Boolean,
    String,
    Void,
    Array(Box<Type>),
    Record(Vec<(String, Type)>),
    Task(Box<Type>),
}
#[derive(Clone, Debug, PartialEq)]
pub enum Constant {
    Number(f64),
    Boolean(bool),
    String(String),
    Void,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unary {
    Neg,
    Not,
}
#[derive(Clone, Debug)]
pub enum Op {
    Constant {
        dst: usize,
        value: Constant,
    },
    Move {
        dst: usize,
        src: usize,
    },
    Binary {
        dst: usize,
        op: Binary,
        left: usize,
        right: usize,
    },
    Unary {
        dst: usize,
        op: Unary,
        src: usize,
    },
    Jump {
        target: usize,
    },
    JumpIfFalse {
        condition: usize,
        target: usize,
    },
    Call {
        dst: usize,
        function: usize,
        args: Vec<usize>,
    },
    HostCall {
        dst: usize,
        host: usize,
        args: Vec<usize>,
    },
    Return {
        src: usize,
    },
    Array {
        dst: usize,
        items: Vec<usize>,
    },
    Record {
        dst: usize,
        fields: Vec<usize>,
    },
    GetIndex {
        dst: usize,
        array: usize,
        index: usize,
    },
    SetIndex {
        array: usize,
        index: usize,
        src: usize,
    },
    GetField {
        dst: usize,
        object: usize,
        field: usize,
    },
    SetField {
        object: usize,
        field: usize,
        src: usize,
    },
    Length {
        dst: usize,
        array: usize,
    },
    Await {
        dst: usize,
        task: usize,
    },
}
#[derive(Clone, Debug)]
pub struct Instruction {
    pub op: Op,
    pub span: Span,
}
#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub params: usize,
    pub result: Type,
    pub is_async: bool,
    pub registers: Vec<Type>,
    pub code: Vec<Instruction>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSignature {
    pub name: String,
    pub params: Vec<Type>,
    pub result: Type,
    pub is_async: bool,
}
#[derive(Clone, Debug)]
pub struct Program {
    pub functions: Vec<Function>,
    pub entry: usize,
    pub hosts: Vec<HostSignature>,
}
pub fn standard_hosts() -> Vec<HostSignature> {
    vec![
        HostSignature {
            name: "console.log".into(),
            params: vec![Type::Number],
            result: Type::Void,
            is_async: false,
        },
        HostSignature {
            name: "console.write".into(),
            params: vec![Type::String],
            result: Type::Void,
            is_async: false,
        },
        HostSignature {
            name: "sleep".into(),
            params: vec![Type::Number],
            result: Type::Void,
            is_async: true,
        },
        HostSignature {
            name: "diagnostic.probeAdd".into(),
            params: vec![Type::Number, Type::Number],
            result: Type::Number,
            is_async: false,
        },
    ]
}

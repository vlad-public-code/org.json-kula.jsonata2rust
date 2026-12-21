//! The dynamic node used while parsing / post-processing. This mirrors the plain JS objects of
//! `parser.js` field for field (every field optional), which is what makes a line-by-line port of
//! `processAST` possible. It is converted into the typed [`crate::ast`] tree at the end
//! (`convert.rs`) and never escapes the parser.
use crate::error::Arg;
use crate::lexer::{TokenKind, TokenValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Ty {
    /// JS: `type` undefined (the `(end)` symbol)
    #[default]
    None,
    Name,
    Variable,
    Operator,
    String,
    Number,
    Value,
    Regex,
    Binary,
    Unary,
    Condition,
    Function,
    Partial,
    Lambda,
    Block,
    Wildcard,
    Descendant,
    Parent,
    Transform,
    Path,
    Sort,
    Bind,
    Apply,
}

impl Ty {
    pub fn as_str(self) -> &'static str {
        match self {
            Ty::None => "undefined",
            Ty::Name => "name",
            Ty::Variable => "variable",
            Ty::Operator => "operator",
            Ty::String => "string",
            Ty::Number => "number",
            Ty::Value => "value",
            Ty::Regex => "regex",
            Ty::Binary => "binary",
            Ty::Unary => "unary",
            Ty::Condition => "condition",
            Ty::Function => "function",
            Ty::Partial => "partial",
            Ty::Lambda => "lambda",
            Ty::Block => "block",
            Ty::Wildcard => "wildcard",
            Ty::Descendant => "descendant",
            Ty::Parent => "parent",
            Ty::Transform => "transform",
            Ty::Path => "path",
            Ty::Sort => "sort",
            Ty::Bind => "bind",
            Ty::Apply => "apply",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum RVal {
    #[default]
    None,
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
    Regex {
        pattern: String,
        flags: String,
    },
}

impl RVal {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            RVal::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn is_str(&self, s: &str) -> bool {
        matches!(self, RVal::Str(x) if x == s)
    }
    /// Value as an error-message argument (`JSON.stringify` semantics are applied later).
    pub fn to_arg(&self) -> Arg {
        match self {
            RVal::None => Arg::Undefined,
            RVal::Str(s) => Arg::Str(s.clone()),
            RVal::Num(n) => Arg::Num(*n),
            RVal::Bool(b) => Arg::Bool(*b),
            RVal::Null => Arg::Null,
            RVal::Regex { .. } => Arg::Json("{}".to_string()),
        }
    }
    pub fn from_token(v: &TokenValue) -> RVal {
        match v {
            TokenValue::Str(s) => RVal::Str(s.clone()),
            TokenValue::Num(n) => RVal::Num(*n),
            TokenValue::Bool(b) => RVal::Bool(*b),
            TokenValue::Null => RVal::Null,
            TokenValue::Regex { pattern, flags } => RVal::Regex { pattern: pattern.clone(), flags: flags.clone() },
        }
    }
}

pub(crate) fn ty_of_token(k: TokenKind) -> Ty {
    match k {
        TokenKind::Operator => Ty::Operator,
        TokenKind::Name => Ty::Name,
        TokenKind::Variable => Ty::Variable,
        TokenKind::String => Ty::String,
        TokenKind::Number => Ty::Number,
        TokenKind::Value => Ty::Value,
        TokenKind::Regex => Ty::Regex,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RFilter {
    pub expr: Raw,
    pub position: usize,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum RStage {
    Filter(RFilter),
    Index { name: String, position: usize },
}

#[derive(Debug, Clone)]
pub(crate) struct RGroup {
    pub pairs: Vec<(Raw, Raw)>,
    pub position: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct RTerm {
    pub descending: bool,
    pub expression: Raw,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Raw {
    /// symbol id of the token that produced the node (`node.id`): operator text, `(name)`,
    /// `(literal)`, `(regex)` or `(end)`
    pub id: &'static str,
    pub ty: Ty,
    pub value: RVal,
    pub position: usize,

    pub lhs: Option<Box<Raw>>,
    pub rhs: Option<Box<Raw>>,
    /// object-constructor pairs (unary `{` and the group-by form of binary `{`)
    pub pairs: Vec<(Raw, Raw)>,
    /// order-by terms of binary `^`
    pub terms: Vec<RTerm>,
    /// block / array-constructor items; unary-minus operand is in `expression`
    pub expressions: Vec<Raw>,
    pub expression: Option<Box<Raw>>,
    pub steps: Vec<Raw>,
    pub condition: Option<Box<Raw>>,
    pub then: Option<Box<Raw>>,
    pub else_: Option<Box<Raw>>,
    pub procedure: Option<Box<Raw>>,
    pub arguments: Vec<Raw>,
    pub body: Option<Box<Raw>>,
    pub signature: Option<String>,
    pub pattern: Option<Box<Raw>>,
    pub update: Option<Box<Raw>>,
    pub delete: Option<Box<Raw>>,

    pub predicate: Option<Vec<RFilter>>,
    pub stages: Option<Vec<RStage>>,
    pub group: Option<RGroup>,
    pub focus: Option<String>,
    pub index: Option<String>,
    pub tuple: bool,
    pub keep_array: bool,
    pub keep_singleton_array: bool,
    pub consarray: bool,
    pub thunk: bool,
    pub ancestor: Option<usize>,
    pub seeking_parent: Option<Vec<usize>>,
    pub slot: Option<usize>,
}

impl Raw {
    pub fn new(ty: Ty, value: RVal, position: usize) -> Raw {
        Raw { ty, value, position, ..Default::default() }
    }

    pub fn path(steps: Vec<Raw>) -> Raw {
        let position = steps.first().map(|s| s.position).unwrap_or(0);
        Raw { ty: Ty::Path, steps, position, ..Default::default() }
    }

    pub fn boxed(self) -> Option<Box<Raw>> {
        Some(Box::new(self))
    }
}

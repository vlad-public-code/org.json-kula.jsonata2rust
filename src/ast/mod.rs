//! The JSONata abstract syntax tree.
//!
//! This is the typed form of the tree produced by jsonata 2.x `parser.js` **after** its
//! `processAST` post-processing. It is therefore *not* a raw parse tree:
//!
//! * `a.b.c` is a flat [`Kind::Path`] with three steps (no nested `.` binary nodes);
//! * `x[pred]` does not exist as a binary node: the predicate is attached to the step (or to the
//!   node itself) as a [`Filter`] in [`Annotations::stages`] / [`Annotations::predicate`];
//! * `x{...}` (group-by) is attached as [`Annotations::group`]; `x^(...)` becomes a
//!   [`Kind::Sort`] step appended to a path;
//! * `@$v` / `#$i` become `focus` / `index` annotations plus the `tuple` flag;
//! * `-5` is a [`Kind::Num`]; other unary minus is [`Kind::Negate`];
//! * `%` (parent) is resolved: [`Kind::Parent`] holds a [`SlotId`] into [`Ast::slots`], and the
//!   steps that must emit the parent carry an `ancestor` slot (see [`Annotations`]);
//! * lambda bodies have their tail calls wrapped in `thunk` lambdas;
//! * the string-literal steps of a path (`a."b"`) are already [`Kind::Name`].
//!
//! Every node has a `position` (UTF-16 offset, jsonata's convention: the offset just after the
//! token that created the node). Nodes that the reference creates without a position (paths) get
//! the position of their first step.
//!
//! See `docs/frontend.md` for the full reference, [`visit`] for walkers and [`sexpr`] for the
//! S-expression dump.
pub mod sexpr;
pub mod visit;

/// Index into [`Ast::slots`]. Slots implement the `%` (parent) resolution of the reference:
/// a [`Kind::Parent`] node owns one slot; the step that provides the parent value has
/// `ancestor == Some(slot)`; at evaluation time tuples carry the value under `label`.
pub type SlotId = usize;

/// A parent-resolution slot (JS `{label, level, index}`; `index` is the position in
/// [`Ast::slots`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    /// tuple key under which the ancestor value is stored, e.g. `"!0"`
    pub label: String,
    /// remaining number of steps to climb; `0` once resolved
    pub level: i32,
}

/// A parsed expression.
#[derive(Debug, Clone, PartialEq)]
pub struct Ast {
    pub root: Node,
    /// all parent-resolution slots created while parsing (`Parent.slot`, `ancestor`,
    /// `seeking_parent` index into this)
    pub slots: Vec<Slot>,
}

impl Ast {
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn slot(&self, id: SlotId) -> &Slot {
        &self.slots[id]
    }
    pub fn label(&self, id: SlotId) -> &str {
        &self.slots[id].label
    }
}

/// One AST node: its variant, source position and the (rarely used) annotations.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// UTF-16 offset just past the originating token (jsonata convention)
    pub position: usize,
    pub kind: Kind,
    pub ann: Annotations,
}

/// Annotations the reference attaches to arbitrary nodes. All default to "absent".
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Annotations {
    /// `[]` was applied (keep singleton arrays). On a path step this also sets
    /// [`Path::keep_singleton_array`] on the enclosing path.
    pub keep_array: bool,
    /// the node (a path step, block or path) must be evaluated as a tuple stream
    /// (JS `tuple`): set by `@`, `#`, and by parent resolution
    pub tuple: bool,
    /// `@$name` context binding on this step (JS `focus`); `""` for `@$`
    pub focus: Option<String>,
    /// `#$name` position binding on this step, when no stage follows (JS `index`)
    pub index: Option<String>,
    /// array constructor (or block ending in one) used as first/last path step: its result must
    /// not be flattened (JS `consarray`)
    pub consarray: bool,
    /// this step supplies the value for the given parent slot (JS `ancestor`)
    pub ancestor: Option<SlotId>,
    /// parent slots requested somewhere below this node and not yet resolved (JS
    /// `seekingParent`); empty after a complete parse of a valid expression
    pub seeking_parent: Vec<SlotId>,
    /// filters applied directly to a non-step node, e.g. `$x[0]`, `(a+b)[1]` (JS `predicate`)
    pub predicate: Vec<Filter>,
    /// filters / index bindings applied after a path step (JS `stages`), in source order
    pub stages: Vec<Stage>,
    /// group-by expression `{k: v, ...}` attached to the node (JS `group`)
    pub group: Option<Group>,
}

/// `[expr]` predicate.
#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    pub expr: Box<Node>,
    pub position: usize,
}

/// A stage of a path step.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    Filter(Filter),
    /// `#$name` after predicates: bind the position to variable `name`
    Index {
        name: String,
        position: usize,
    },
}

/// Group-by: `{key: value, ...}` after a step or path.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub pairs: Vec<(Node, Node)>,
    pub position: usize,
}

/// Regex literal: pattern source and flags (`i`, `m`). The reference always adds `g`.
#[derive(Debug, Clone, PartialEq)]
pub struct RegexLit {
    pub pattern: String,
    pub flags: String,
}

/// Binary operators that remain as [`Kind::Binary`] after post-processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    /// `&`
    Concat,
    And,
    Or,
    In,
    /// `..` (only inside array constructors in valid programs, but kept general)
    Range,
}

impl BinaryOp {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<BinaryOp> {
        Some(match s {
            "+" => BinaryOp::Add,
            "-" => BinaryOp::Sub,
            "*" => BinaryOp::Mul,
            "/" => BinaryOp::Div,
            "%" => BinaryOp::Mod,
            "=" => BinaryOp::Eq,
            "!=" => BinaryOp::Ne,
            "<" => BinaryOp::Lt,
            ">" => BinaryOp::Gt,
            "<=" => BinaryOp::Le,
            ">=" => BinaryOp::Ge,
            "&" => BinaryOp::Concat,
            "and" => BinaryOp::And,
            "or" => BinaryOp::Or,
            "in" => BinaryOp::In,
            ".." => BinaryOp::Range,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Mod => "%",
            BinaryOp::Eq => "=",
            BinaryOp::Ne => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Gt => ">",
            BinaryOp::Le => "<=",
            BinaryOp::Ge => ">=",
            BinaryOp::Concat => "&",
            BinaryOp::And => "and",
            BinaryOp::Or => "or",
            BinaryOp::In => "in",
            BinaryOp::Range => "..",
        }
    }
}

/// Node variants.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// string literal (`"abc"`)
    Str(String),
    /// number literal (including folded `-5`)
    Num(f64),
    /// `true` / `false`
    Bool(bool),
    /// `null`
    Null,
    /// regex literal `/pattern/flags`
    Regex(RegexLit),
    /// `$name` (name without `$`; `""` is `$`, `"$"` is `$$`)
    Variable(String),
    /// field name; occurs as a path step (a bare name in the source is a one-step path)
    Name(String),
    /// `*`
    Wildcard,
    /// `**`
    Descendant,
    /// `%`: parent reference; the slot is resolved by an `ancestor` annotation on an earlier step
    Parent(SlotId),
    /// `?` argument placeholder of a partial application (only inside [`Kind::Partial`])
    Placeholder,
    /// location path: flat list of steps (each a `Name`, `Wildcard`, `Descendant`, `Variable`,
    /// `Block`, `Function`, `Array`, `Sort`, ... node)
    Path(Path),
    /// `^(...)` order-by step (only appears as a path step)
    Sort(Sort),
    Binary(Binary),
    /// `$x := expr`
    Bind(Bind),
    /// `lhs ~> rhs`
    Apply(Apply),
    /// unary minus of a non-literal
    Negate(Box<Node>),
    /// `[a, b, ...]` (items may be `Binary{Range}`)
    Array(Vec<Node>),
    /// `{k: v, ...}`
    Object(Vec<(Node, Node)>),
    Condition(Condition),
    /// `f(args)`
    Function(Call),
    /// `f(a, ?, b)`: some arguments are [`Kind::Placeholder`]
    Partial(Call),
    Lambda(Lambda),
    /// `( e1; e2; ... )`
    Block(Vec<Node>),
    /// `| pattern | update [, delete] |`
    Transform(Transform),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub steps: Vec<Node>,
    /// some step carried `[]`: do not collapse a singleton result
    pub keep_singleton_array: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SortTerm {
    pub descending: bool,
    pub expr: Node,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sort {
    pub terms: Vec<SortTerm>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Binary {
    pub op: BinaryOp,
    pub lhs: Box<Node>,
    pub rhs: Box<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bind {
    /// always a [`Kind::Variable`]
    pub lhs: Box<Node>,
    pub rhs: Box<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Apply {
    pub lhs: Box<Node>,
    pub rhs: Box<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub condition: Box<Node>,
    pub then: Box<Node>,
    pub else_: Option<Box<Node>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub procedure: Box<Node>,
    pub args: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lambda {
    /// parameter names without `$`
    pub params: Vec<String>,
    /// signature text including the angle brackets, e.g. `<s-:s>` (syntax validated at parse)
    pub signature: Option<String>,
    pub body: Box<Node>,
    /// tail-call thunk: a parameterless lambda wrapping a call in tail position of the enclosing
    /// lambda body; evaluated by the trampoline instead of recursing
    pub thunk: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transform {
    pub pattern: Box<Node>,
    pub update: Box<Node>,
    pub delete: Option<Box<Node>>,
}

impl Node {
    pub fn new(position: usize, kind: Kind) -> Node {
        Node { position, kind, ann: Annotations::default() }
    }

    /// Short JS-compatible type name of the node ("path", "binary", "function", ...).
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn type_name(&self) -> &'static str {
        match &self.kind {
            Kind::Str(_) => "string",
            Kind::Num(_) => "number",
            Kind::Bool(_) | Kind::Null => "value",
            Kind::Regex(_) => "regex",
            Kind::Variable(_) => "variable",
            Kind::Name(_) => "name",
            Kind::Wildcard => "wildcard",
            Kind::Descendant => "descendant",
            Kind::Parent(_) => "parent",
            Kind::Placeholder => "operator",
            Kind::Path(_) => "path",
            Kind::Sort(_) => "sort",
            Kind::Binary(_) => "binary",
            Kind::Bind(_) => "bind",
            Kind::Apply(_) => "apply",
            Kind::Negate(_) | Kind::Array(_) | Kind::Object(_) => "unary",
            Kind::Condition(_) => "condition",
            Kind::Function(_) => "function",
            Kind::Partial(_) => "partial",
            Kind::Lambda(_) => "lambda",
            Kind::Block(_) => "block",
            Kind::Transform(_) => "transform",
        }
    }

    /// True for literal nodes (string, number, boolean, null) without any annotation.
    pub fn is_plain_literal(&self) -> bool {
        matches!(self.kind, Kind::Str(_) | Kind::Num(_) | Kind::Bool(_) | Kind::Null)
            && self.ann == Annotations::default()
    }
}

//! The plan IR: the AST after name resolution. Variables are `(hops, slot)` pairs, built-ins are
//! direct function references, frames are explicit (`Block.frame_slots`, `Lambda.frame_slots`)
//! and every path step knows whether it runs in tuple mode.
//!
//! `lower` builds it from the (optimised) AST; `explain` prints it; `compile` turns it into
//! closures. See `docs/design.md`.

pub mod explain;
pub mod lower;

use std::sync::Arc;

use crate::ast::BinaryOp;
use crate::runtime::value::NativeFn;

/// `Kind::Builtin::slot` of a built-in named in `$eval` code that the main expression does not name:
/// a caller binding of that name is found by a lookup through the named frames at run time.
pub const SHADOW_BY_NAME: u32 = u32::MAX - 1;

/// A plan node: the operation plus the annotations jsonata's `evaluate` applies afterwards.
#[derive(Debug)]
pub struct Node {
    pub pos: usize,
    pub kind: Kind,
    /// `[]` applied to this node (mark a result sequence keep-singleton)
    pub keep_array: bool,
    /// predicates applied to the result (`$x[0]`, `(a+b)[1]`)
    pub preds: Vec<Pred>,
    /// the predicates run on a tuple stream and are compiled inside a tuple scope
    pub preds_tuple: bool,
    /// group-by applied to the result of a non-path node
    pub group: Option<Group>,
}

impl Node {
    pub fn new(pos: usize, kind: Kind) -> Node {
        Node { pos, kind, keep_array: false, preds: Vec::new(), preds_tuple: false, group: None }
    }
}

/// A `[...]` filter.
#[derive(Debug)]
pub enum Pred {
    /// literal number: select by position (`a[0]`, `a[-1]`)
    Index(f64),
    Expr(Node),
}

#[derive(Debug, Clone)]
pub enum Cst {
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
}

/// Where a variable lives.
#[derive(Debug, Clone, PartialEq)]
pub enum Loc {
    Slot {
        hops: u32,
        slot: u32,
    },
    /// look up by name through named frames (tuple variables, `%` labels)
    Dyn(String),
    /// never bound (evaluates to undefined)
    Unbound,
}

#[derive(Debug)]
pub struct Group {
    pub pos: usize,
    pub pairs: Vec<(Node, Node)>,
}

#[derive(Debug)]
pub enum Kind {
    Const(Cst),
    Regex {
        pattern: String,
        flags: String,
    },
    /// `$`
    Context,
    Var(Loc),
    /// a variable whose slot may still be unbound (`:=` later in its scope): falls back to the
    /// binding of the same name further out
    VarUnbound {
        hops: u32,
        slot: u32,
        fallback: Option<Box<Node>>,
    },
    /// a built-in (or registered native) referenced by name; `(hops, slot)` is the global-frame
    /// slot that, when bound by the caller, overrides it (`u32::MAX`: none, [`SHADOW_BY_NAME`]:
    /// looked up by name)
    Builtin {
        f: &'static NativeFn,
        hops: u32,
        slot: u32,
    },
    /// `name`: field of the context item
    Name(String),
    Wildcard,
    Descendant,
    Placeholder,
    Path(Box<PathPlan>),
    Binary {
        op: BinaryOp,
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    Negate(Box<Node>),
    Bind {
        hops: u32,
        slot: u32,
        rhs: Box<Node>,
    },
    Apply {
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    Array {
        items: Vec<Node>,
        cons: bool,
    },
    Object(Group),
    Cond {
        cond: Box<Node>,
        then: Box<Node>,
        else_: Option<Box<Node>>,
    },
    Call(Box<CallPlan>),
    Partial(Box<CallPlan>),
    Lambda(Arc<LambdaPlan>),
    /// tail-call thunk (see `Lambda.thunk` in the AST)
    Thunk(Box<ThunkPlan>),
    Block {
        frame_slots: Option<usize>,
        exprs: Vec<Node>,
    },
    Transform(Box<TransformPlan>),
}

#[derive(Debug)]
pub struct CallPlan {
    pub proc: Node,
    pub args: Vec<Node>,
    /// function name for error tokens (`$name` / bare `name`), may be empty
    pub name: String,
    /// bare-name procedure (`foo(...)`): where a variable of that name would live, for the
    /// "did you forget the `$`" errors T1005 / T1007
    pub hint: Option<Node>,
    /// scope snapshot for `$eval` call sites
    pub eval_scope: Option<Arc<crate::analysis::EvalScope>>,
    pub pos: usize,
}

#[derive(Debug)]
pub struct LambdaPlan {
    pub params: usize,
    pub frame_slots: usize,
    pub signature: Option<String>,
    pub body: Node,
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub pos: usize,
}

#[derive(Debug)]
pub struct ThunkPlan {
    pub proc: Node,
    pub args: Vec<Node>,
    pub pos: usize,
    pub name: String,
}

#[derive(Debug)]
pub struct TransformPlan {
    pub pattern: Node,
    pub update: Node,
    pub delete: Option<Node>,
    /// where `$clone` resolves
    pub clone_loc: Loc,
    pub clone_builtin: Option<&'static NativeFn>,
    pub pos: usize,
}

#[derive(Debug)]
pub struct PathPlan {
    pub steps: Vec<Step>,
    pub keep_singleton: bool,
    /// the path node itself is flagged `tuple`: its result is the tuple stream
    pub tuple_result: bool,
    /// index of the first tuple-mode step, if any
    pub first_tuple: Option<usize>,
    /// first step is `$...` (absolute path): the input is wrapped in a singleton sequence
    pub first_is_var: bool,
    pub group: Option<Group>,
}

#[derive(Debug)]
pub struct Step {
    pub node: StepNode,
    pub tuple: bool,
    pub focus: Option<String>,
    pub index: Option<String>,
    /// tuple key under which the step stores its input (the `%` ancestor label)
    pub ancestor: Option<String>,
    pub consarray: bool,
    pub stages: Vec<Stage>,
    /// the step's expressions are compiled inside a tuple frame
    pub in_tuple_scope: bool,
}

#[derive(Debug)]
pub enum StepNode {
    Expr(Node),
    Sort(Vec<SortTerm>),
}

#[derive(Debug)]
pub struct SortTerm {
    pub desc: bool,
    pub expr: Node,
}

#[derive(Debug)]
pub enum Stage {
    Filter(Pred),
    Index(String),
}

/// A lowered program.
#[derive(Debug)]
pub struct Program {
    pub root: Node,
    /// names of the global frame's slots (slot 0 is `$$`)
    pub global_names: Vec<String>,
    /// names that may be provided by bindings (free, non-builtin variables)
    pub free_names: Vec<String>,
    /// number of lambda params / frame slots of an `$eval` wrapper
    pub top_frame_slots: usize,
}

/// Could evaluating `n` leave a reference to the *current frame* alive after it returns (a closure,
/// a tail-call thunk, a transform, an `$eval` scope, a tuple frame)? When it cannot, a lambda body's
/// frame may be reused by the next call of the same closure (see `compile::call::run_closure`).
/// Conservative: anything unusual answers `true`.
pub fn may_capture_frame(n: &Node) -> bool {
    fn group(g: &Group) -> bool {
        g.pairs.iter().any(|(k, v)| may_capture_frame(k) || may_capture_frame(v))
    }
    fn pred(p: &Pred) -> bool {
        matches!(p, Pred::Expr(e) if may_capture_frame(e))
    }
    if n.preds_tuple || n.preds.iter().any(pred) || n.group.as_ref().is_some_and(group) {
        return true;
    }
    match &n.kind {
        Kind::Const(_)
        | Kind::Regex { .. }
        | Kind::Context
        | Kind::Var(_)
        | Kind::Builtin { .. }
        | Kind::Name(_)
        | Kind::Wildcard
        | Kind::Descendant
        | Kind::Placeholder => false,
        Kind::VarUnbound { fallback, .. } => fallback.as_deref().is_some_and(may_capture_frame),
        Kind::Binary { lhs, rhs, .. } | Kind::Apply { lhs, rhs } => may_capture_frame(lhs) || may_capture_frame(rhs),
        Kind::Negate(e) | Kind::Bind { rhs: e, .. } => may_capture_frame(e),
        Kind::Array { items, .. } => items.iter().any(may_capture_frame),
        Kind::Object(g) => group(g),
        Kind::Cond { cond, then, else_ } => {
            may_capture_frame(cond) || may_capture_frame(then) || else_.as_deref().is_some_and(may_capture_frame)
        }
        Kind::Call(c) => {
            c.eval_scope.is_some()
                || may_capture_frame(&c.proc)
                || c.args.iter().any(may_capture_frame)
                || c.hint.as_ref().is_some_and(may_capture_frame)
        }
        Kind::Block { exprs, .. } => exprs.iter().any(may_capture_frame),
        Kind::Path(p) => {
            p.tuple_result
                || p.first_tuple.is_some()
                || p.group.as_ref().is_some_and(group)
                || p.steps.iter().any(|s| {
                    s.tuple
                        || s.focus.is_some()
                        || s.index.is_some()
                        || s.ancestor.is_some()
                        || s.in_tuple_scope
                        || !s.stages.is_empty()
                            && s.stages.iter().any(|st| match st {
                                Stage::Filter(p) => pred(p),
                                Stage::Index(_) => true,
                            })
                        || match &s.node {
                            StepNode::Expr(e) => may_capture_frame(e),
                            StepNode::Sort(terms) => terms.iter().any(|t| may_capture_frame(&t.expr)),
                        }
                })
        }
        // A tail call keeps its frame only until the trampoline of the enclosing call has evaluated
        // its operands there, before the next call; `run_closure` marks a reused frame busy for that
        // time. So only what its operands capture counts.
        Kind::Thunk(t) => may_capture_frame(&t.proc) || t.args.iter().any(may_capture_frame),
        // closures, partial applications and transforms hold the frame (or its children)
        Kind::Partial(_) | Kind::Lambda(_) | Kind::Transform(_) => true,
    }
}

//! AST -> plan lowering: name resolution, frame layout, tuple-mode decisions.

use std::sync::Arc;

use super::*;
use crate::analysis::{direct_binds, tuple_vars, Located, Scope, ScopeKind, Scopes};
use crate::ast::{self, Ast};
use crate::error::Result;

/// Resolves a free `$name` to a native function (built-ins and registered functions).
pub type NativeLookup<'e> = &'e dyn Fn(&str) -> Option<&'static NativeFn>;

pub struct Lowerer<'e> {
    ast: &'e Ast,
    scopes: Scopes,
    lookup: NativeLookup<'e>,
    /// compiling the argument of `$eval`: free names are looked up dynamically
    eval_mode: bool,
    /// the first (outermost) scope is the global frame of this lowering
    free: Vec<String>,
    /// the node being lowered is the procedure of a call (`$eval(...)` stays a direct call;
    /// a `$eval` used as a value is bound to its scope, see `compile::eval::EVAL_REF`)
    proc_pos: bool,
}

/// Lower the main expression.
pub fn lower_program(ast: &Ast, lookup: NativeLookup<'_>) -> Result<Program> {
    let mut scopes = Scopes::new();
    let mut g = Scope::new(ScopeKind::Global);
    g.declare("$");
    let mut binds = Vec::new();
    direct_binds(std::iter::once(&ast.root), &mut binds);
    for b in &binds {
        g.declare(b);
        g.binds.insert(b.clone());
    }
    scopes.push(g);
    let mut lw = Lowerer { ast, scopes, lookup, eval_mode: false, free: Vec::new(), proc_pos: false };
    let root = lw.node(&ast.root)?;
    let global = lw.scopes.pop();
    Ok(Program { root, global_names: global.names, free_names: lw.free, top_frame_slots: 0 })
}

/// Lower an expression passed to `$eval`, on top of the scope chain of the call site.
pub fn lower_eval(ast: &Ast, lookup: NativeLookup<'_>, mut base: Scopes) -> Result<Program> {
    let mut sc = Scope::new(ScopeKind::Block);
    let mut binds = Vec::new();
    direct_binds(std::iter::once(&ast.root), &mut binds);
    for b in &binds {
        sc.declare(b);
        sc.binds.insert(b.clone());
    }
    base.push(sc);
    let mut lw = Lowerer { ast, scopes: base, lookup, eval_mode: true, free: Vec::new(), proc_pos: false };
    let root = lw.node(&ast.root)?;
    let top = lw.scopes.pop();
    Ok(Program { root, global_names: Vec::new(), free_names: Vec::new(), top_frame_slots: top.names.len() })
}

impl<'e> Lowerer<'e> {
    /// Resolve `$name` to a plan node kind.
    fn resolve(&mut self, name: &str) -> Kind {
        self.resolve_skip(name, 0)
    }

    fn resolve_skip(&mut self, name: &str, skip: usize) -> Kind {
        match self.scopes.locate_skip(name, skip) {
            Located::Slot { hops, slot, unbound } => {
                if unbound {
                    let fb = self.resolve_skip(name, hops as usize + 1);
                    let fallback = match fb {
                        Kind::Var(Loc::Unbound) => None,
                        k => Some(Box::new(Node::new(0, k))),
                    };
                    return Kind::VarUnbound { hops, slot, fallback };
                }
                if hops == self.scopes.hops_to_global() && self.scopes.stack[0].shadow.contains(name) {
                    if let Some(f) = (self.lookup)(name) {
                        return Kind::Builtin { f, hops, slot };
                    }
                }
                Kind::Var(Loc::Slot { hops, slot })
            }
            Located::Dyn => Kind::Var(Loc::Dyn(name.to_string())),
            Located::Free => {
                if let Some(f) = (self.lookup)(name) {
                    if self.eval_mode {
                        // the caller may bind this name (`Bindings`) without the main expression naming it
                        Kind::Builtin { f, hops: 0, slot: SHADOW_BY_NAME }
                    } else {
                        let (hops, slot) = self.scopes.declare_global(name);
                        self.scopes.stack[0].shadow.insert(name.to_string());
                        Kind::Builtin { f, hops, slot }
                    }
                } else if self.eval_mode {
                    Kind::Var(Loc::Dyn(name.to_string()))
                } else {
                    let (hops, slot) = self.scopes.declare_global(name);
                    if !self.free.iter().any(|n| n == name) {
                        self.free.push(name.to_string());
                    }
                    Kind::Var(Loc::Slot { hops, slot })
                }
            }
        }
    }

    fn pred(&mut self, f: &ast::Filter) -> Result<Pred> {
        if let ast::Kind::Num(n) = &f.expr.kind {
            return Ok(Pred::Index(*n));
        }
        Ok(Pred::Expr(self.node(&f.expr)?))
    }

    fn group(&mut self, g: &ast::Group) -> Result<Group> {
        let mut pairs = Vec::with_capacity(g.pairs.len());
        for (k, v) in &g.pairs {
            pairs.push((self.node(k)?, self.node(v)?));
        }
        Ok(Group { pos: g.position, pairs })
    }

    pub fn node(&mut self, n: &ast::Node) -> Result<Node> {
        if crate::runtime::stack::exhausted() {
            return Err(crate::runtime::stack::too_deep(n.position));
        }
        let kind = self.kind(n)?;
        let mut out = Node::new(n.position, kind);
        out.keep_array = n.ann.keep_array;
        if !n.ann.predicate.is_empty() {
            let tuple_node = n.ann.tuple && matches!(n.kind, ast::Kind::Path(_) | ast::Kind::Block(_));
            if tuple_node {
                let mut sc = Scope::new(ScopeKind::Tuple);
                sc.tuple_vars = tuple_vars(self.ast, std::slice::from_ref(n));
                self.scopes.push(sc);
            }
            let mut res = Ok(());
            for p in &n.ann.predicate {
                match self.pred(p) {
                    Ok(x) => out.preds.push(x),
                    Err(e) => {
                        res = Err(e);
                        break;
                    }
                }
            }
            if tuple_node {
                self.scopes.pop();
                out.preds_tuple = true;
            }
            res?;
        }
        if !matches!(n.kind, ast::Kind::Path(_)) {
            if let Some(g) = &n.ann.group {
                out.group = Some(self.group(g)?);
            }
        }
        Ok(out)
    }

    fn call(&mut self, c: &ast::Call, pos: usize, partial: bool) -> Result<CallPlan> {
        // a partial application's procedure is a value (a `$eval` there is bound to this scope)
        self.proc_pos = !partial;
        let proc = self.node(&c.procedure);
        self.proc_pos = false;
        let proc = proc?;
        let mut args = Vec::with_capacity(c.args.len());
        for a in &c.args {
            args.push(self.node(a)?);
        }
        let (name, hint) = match &c.procedure.kind {
            ast::Kind::Variable(n) => (n.clone(), None),
            ast::Kind::Path(p) => match p.steps.first().map(|s| &s.kind) {
                Some(ast::Kind::Name(n)) => {
                    let k = self.resolve(n);
                    (n.clone(), Some(Node::new(pos, k)))
                }
                _ => (String::new(), None),
            },
            _ => (String::new(), None),
        };
        let eval_scope = match &proc.kind {
            Kind::Builtin { f, .. } if f.name == "eval" => {
                Some(Arc::new(crate::analysis::EvalScope::new(self.scopes.clone())))
            }
            _ => None,
        };
        Ok(CallPlan { proc, args, name, hint, eval_scope, pos })
    }

    fn kind(&mut self, n: &ast::Node) -> Result<Kind> {
        use ast::Kind as K;
        let is_proc = std::mem::take(&mut self.proc_pos);
        Ok(match &n.kind {
            K::Str(s) => Kind::Const(Cst::Str(s.clone())),
            K::Num(x) => Kind::Const(Cst::Num(*x)),
            K::Bool(b) => Kind::Const(Cst::Bool(*b)),
            K::Null => Kind::Const(Cst::Null),
            K::Regex(r) => Kind::Regex { pattern: r.pattern.clone(), flags: r.flags.clone() },
            K::Variable(name) => {
                if name.is_empty() {
                    Kind::Context
                } else {
                    match self.resolve(name) {
                        Kind::Builtin { f, hops, slot } if !is_proc && f.name == "eval" => {
                            // `$eval` as a value: bind it to this scope, frame and context item
                            let target = Node::new(n.position, Kind::Builtin { f, hops, slot });
                            let r = &crate::compile::eval::EVAL_REF;
                            Kind::Call(Box::new(CallPlan {
                                proc: Node::new(n.position, Kind::Builtin { f: r, hops: 0, slot: u32::MAX }),
                                args: vec![target],
                                name: name.clone(),
                                hint: None,
                                eval_scope: Some(Arc::new(crate::analysis::EvalScope::new(self.scopes.clone()))),
                                pos: n.position,
                            }))
                        }
                        k => k,
                    }
                }
            }
            K::Name(s) => Kind::Name(s.clone()),
            K::Wildcard => Kind::Wildcard,
            K::Descendant => Kind::Descendant,
            K::Parent(slot) => Kind::Var(Loc::Dyn(self.ast.label(*slot).to_string())),
            K::Placeholder => Kind::Placeholder,
            K::Path(p) => self.path(n, p)?,
            K::Sort(_) => {
                return Err(crate::error::JsonataError::custom("S0500", n.position, "sort outside a path").boxed())
            }
            K::Binary(b) => {
                Kind::Binary { op: b.op, lhs: Box::new(self.node(&b.lhs)?), rhs: Box::new(self.node(&b.rhs)?) }
            }
            K::Bind(b) => {
                let rhs = self.node(&b.rhs)?;
                let name = match &b.lhs.kind {
                    K::Variable(v) => v.as_str(),
                    _ => "",
                };
                let (hops, slot) = self.scopes.bind_target(name);
                Kind::Bind { hops, slot, rhs: Box::new(rhs) }
            }
            K::Apply(a) => Kind::Apply { lhs: Box::new(self.node(&a.lhs)?), rhs: Box::new(self.node(&a.rhs)?) },
            K::Negate(e) => Kind::Negate(Box::new(self.node(e)?)),
            K::Array(items) => {
                let mut v = Vec::with_capacity(items.len());
                for i in items {
                    v.push(self.node(i)?);
                }
                Kind::Array { items: v, cons: n.ann.consarray }
            }
            K::Object(pairs) => {
                let mut v = Vec::with_capacity(pairs.len());
                for (k, val) in pairs {
                    v.push((self.node(k)?, self.node(val)?));
                }
                Kind::Object(Group { pos: n.position, pairs: v })
            }
            K::Condition(c) => Kind::Cond {
                cond: Box::new(self.node(&c.condition)?),
                then: Box::new(self.node(&c.then)?),
                else_: match &c.else_ {
                    Some(e) => Some(Box::new(self.node(e)?)),
                    None => None,
                },
            },
            K::Function(c) => Kind::Call(Box::new(self.call(c, n.position, false)?)),
            K::Partial(c) => Kind::Partial(Box::new(self.call(c, n.position, true)?)),
            K::Lambda(l) => {
                if l.thunk {
                    if let ast::Kind::Function(c) = &l.body.kind {
                        self.proc_pos = true;
                        let proc = self.node(&c.procedure);
                        self.proc_pos = false;
                        let proc = proc?;
                        if matches!(&proc.kind, Kind::Builtin { f, .. } if f.name == "eval") {
                            // `$eval` reads the scope of its call site: no tail-call thunk (whose
                            // trampoline runs at some outer call site), a direct call right here
                            return Ok(Kind::Call(Box::new(self.call(c, l.body.position, false)?)));
                        }
                        let mut args = Vec::new();
                        for a in &c.args {
                            args.push(self.node(a)?);
                        }
                        let name = match &c.procedure.kind {
                            ast::Kind::Variable(v) => v.clone(),
                            _ => String::new(),
                        };
                        return Ok(Kind::Thunk(Box::new(ThunkPlan { proc, args, pos: c.procedure.position, name })));
                    }
                }
                let mut sc = Scope::new(ScopeKind::Lambda);
                for p in &l.params {
                    sc.declare(p);
                }
                let mut binds = Vec::new();
                direct_binds(std::iter::once(&*l.body), &mut binds);
                for b in &binds {
                    sc.declare(b);
                    sc.binds.insert(b.clone());
                }
                self.scopes.push(sc);
                let body = self.node(&l.body);
                let sc = self.scopes.pop();
                let body = body?;
                Kind::Lambda(Arc::new(LambdaPlan {
                    params: l.params.len(),
                    frame_slots: sc.names.len().max(l.params.len()),
                    signature: l.signature.clone(),
                    body,
                    pos: n.position,
                }))
            }
            K::Block(exprs) => {
                let mut binds = Vec::new();
                direct_binds(exprs.iter(), &mut binds);
                let framed = !binds.is_empty();
                if framed {
                    let mut sc = Scope::new(ScopeKind::Block);
                    for b in &binds {
                        sc.declare(b);
                        sc.binds.insert(b.clone());
                    }
                    self.scopes.push(sc);
                }
                let mut out = Vec::with_capacity(exprs.len());
                let mut err = None;
                for e in exprs {
                    match self.node(e) {
                        Ok(x) => out.push(x),
                        Err(e) => {
                            err = Some(e);
                            break;
                        }
                    }
                }
                let slots = if framed { Some(self.scopes.pop().names.len()) } else { None };
                if let Some(e) = err {
                    return Err(e);
                }
                Kind::Block { frame_slots: slots, exprs: out }
            }
            K::Transform(t) => {
                let pattern = self.node(&t.pattern)?;
                let update = self.node(&t.update)?;
                let delete = match &t.delete {
                    Some(d) => Some(self.node(d)?),
                    None => None,
                };
                let (clone_loc, clone_builtin) = match self.resolve("clone") {
                    Kind::Var(l) => (l, None),
                    Kind::Builtin { f, hops, slot } => (
                        match slot {
                            u32::MAX => Loc::Unbound,
                            SHADOW_BY_NAME => Loc::Dyn("clone".to_string()),
                            _ => Loc::Slot { hops, slot },
                        },
                        Some(f),
                    ),
                    _ => (Loc::Unbound, None),
                };
                Kind::Transform(Box::new(TransformPlan {
                    pattern,
                    update,
                    delete,
                    clone_loc,
                    clone_builtin,
                    pos: n.position,
                }))
            }
        })
    }

    fn path(&mut self, n: &ast::Node, p: &ast::Path) -> Result<Kind> {
        let first_tuple = p.steps.iter().position(|s| s.ann.tuple);
        let vars = if first_tuple.is_some() { tuple_vars(self.ast, &p.steps) } else { Default::default() };
        let mut steps = Vec::with_capacity(p.steps.len());
        for (i, s) in p.steps.iter().enumerate() {
            let consarray = i == 0 && s.ann.consarray;
            let in_tuple = matches!(first_tuple, Some(f) if i >= f) && !consarray;
            if in_tuple {
                let mut sc = Scope::new(ScopeKind::Tuple);
                sc.tuple_vars = vars.clone();
                self.scopes.push(sc);
            }
            let r = self.step(s, in_tuple, consarray);
            if in_tuple {
                self.scopes.pop();
            }
            steps.push(r?);
        }
        let group = match &n.ann.group {
            Some(g) => {
                if first_tuple.is_some() {
                    let mut sc = Scope::new(ScopeKind::Tuple);
                    sc.tuple_vars = vars.clone();
                    self.scopes.push(sc);
                }
                let r = self.group(g);
                if first_tuple.is_some() {
                    self.scopes.pop();
                }
                Some(r?)
            }
            None => None,
        };
        let first_is_var = matches!(p.steps.first().map(|s| &s.kind), Some(ast::Kind::Variable(_)));
        Ok(Kind::Path(Box::new(PathPlan {
            steps,
            keep_singleton: p.keep_singleton_array,
            tuple_result: n.ann.tuple,
            first_tuple,
            first_is_var,
            group,
        })))
    }

    fn step(&mut self, s: &ast::Node, in_tuple: bool, consarray: bool) -> Result<Step> {
        let node = match &s.kind {
            ast::Kind::Sort(sort) => {
                let mut terms = Vec::with_capacity(sort.terms.len());
                for t in &sort.terms {
                    terms.push(SortTerm { desc: t.descending, expr: self.node(&t.expr)? });
                }
                StepNode::Sort(terms)
            }
            _ => {
                // the step's own annotations (keepArray/predicates) belong to the node, stages
                // are handled by the path
                let nn = self.node(s)?;
                StepNode::Expr(nn)
            }
        };
        let mut stages = Vec::new();
        for st in &s.ann.stages {
            match st {
                ast::Stage::Filter(f) => stages.push(Stage::Filter(self.pred(f)?)),
                ast::Stage::Index { name, .. } => stages.push(Stage::Index(name.clone())),
            }
        }
        Ok(Step {
            node,
            tuple: s.ann.tuple,
            focus: s.ann.focus.clone(),
            index: s.ann.index.clone(),
            ancestor: s.ann.ancestor.map(|a| self.ast.label(a).to_string()),
            consarray,
            stages,
            in_tuple_scope: in_tuple,
        })
    }
}

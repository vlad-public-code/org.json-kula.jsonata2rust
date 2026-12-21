//! Traversal helpers for the AST.
//!
//! * [`Node::for_each_child`] / [`Node::for_each_child_mut`]: direct children, in source-ish
//!   order: the variant's own children first, then `predicate` filters, `stages` filters, and
//!   the group-by key/value expressions.
//! * [`Node::walk`] / [`Node::walk_mut`]: pre-order traversal of the whole subtree.
//! * [`Visitor`]: trait with `visit_node` override point; call [`walk_children`] from an
//!   override to continue the descent.
use super::*;

impl Node {
    /// Calls `f` on every direct child node.
    pub fn for_each_child<'a>(&'a self, f: &mut dyn FnMut(&'a Node)) {
        match &self.kind {
            Kind::Str(_)
            | Kind::Num(_)
            | Kind::Bool(_)
            | Kind::Null
            | Kind::Regex(_)
            | Kind::Variable(_)
            | Kind::Name(_)
            | Kind::Wildcard
            | Kind::Descendant
            | Kind::Parent(_)
            | Kind::Placeholder => {}
            Kind::Path(p) => p.steps.iter().for_each(&mut *f),
            Kind::Sort(s) => s.terms.iter().for_each(|t| f(&t.expr)),
            Kind::Binary(b) => {
                f(&b.lhs);
                f(&b.rhs);
            }
            Kind::Bind(b) => {
                f(&b.lhs);
                f(&b.rhs);
            }
            Kind::Apply(b) => {
                f(&b.lhs);
                f(&b.rhs);
            }
            Kind::Negate(e) => f(e),
            Kind::Array(v) | Kind::Block(v) => v.iter().for_each(&mut *f),
            Kind::Object(pairs) => pairs.iter().for_each(|(k, v)| {
                f(k);
                f(v);
            }),
            Kind::Condition(c) => {
                f(&c.condition);
                f(&c.then);
                if let Some(e) = &c.else_ {
                    f(e);
                }
            }
            Kind::Function(c) | Kind::Partial(c) => {
                f(&c.procedure);
                c.args.iter().for_each(&mut *f);
            }
            Kind::Lambda(l) => f(&l.body),
            Kind::Transform(t) => {
                f(&t.pattern);
                f(&t.update);
                if let Some(d) = &t.delete {
                    f(d);
                }
            }
        }
        for p in &self.ann.predicate {
            f(&p.expr);
        }
        for s in &self.ann.stages {
            if let Stage::Filter(p) = s {
                f(&p.expr);
            }
        }
        if let Some(g) = &self.ann.group {
            for (k, v) in &g.pairs {
                f(k);
                f(v);
            }
        }
    }

    /// Mutable variant of [`Node::for_each_child`] (same order).
    pub fn for_each_child_mut(&mut self, f: &mut dyn FnMut(&mut Node)) {
        match &mut self.kind {
            Kind::Str(_)
            | Kind::Num(_)
            | Kind::Bool(_)
            | Kind::Null
            | Kind::Regex(_)
            | Kind::Variable(_)
            | Kind::Name(_)
            | Kind::Wildcard
            | Kind::Descendant
            | Kind::Parent(_)
            | Kind::Placeholder => {}
            Kind::Path(p) => p.steps.iter_mut().for_each(&mut *f),
            Kind::Sort(s) => s.terms.iter_mut().for_each(|t| f(&mut t.expr)),
            Kind::Binary(b) => {
                f(&mut b.lhs);
                f(&mut b.rhs);
            }
            Kind::Bind(b) => {
                f(&mut b.lhs);
                f(&mut b.rhs);
            }
            Kind::Apply(b) => {
                f(&mut b.lhs);
                f(&mut b.rhs);
            }
            Kind::Negate(e) => f(e),
            Kind::Array(v) | Kind::Block(v) => v.iter_mut().for_each(&mut *f),
            Kind::Object(pairs) => pairs.iter_mut().for_each(|(k, v)| {
                f(k);
                f(v);
            }),
            Kind::Condition(c) => {
                f(&mut c.condition);
                f(&mut c.then);
                if let Some(e) = &mut c.else_ {
                    f(e);
                }
            }
            Kind::Function(c) | Kind::Partial(c) => {
                f(&mut c.procedure);
                c.args.iter_mut().for_each(&mut *f);
            }
            Kind::Lambda(l) => f(&mut l.body),
            Kind::Transform(t) => {
                f(&mut t.pattern);
                f(&mut t.update);
                if let Some(d) = &mut t.delete {
                    f(d);
                }
            }
        }
        for p in &mut self.ann.predicate {
            f(&mut p.expr);
        }
        for s in &mut self.ann.stages {
            if let Stage::Filter(p) = s {
                f(&mut p.expr);
            }
        }
        if let Some(g) = &mut self.ann.group {
            for (k, v) in &mut g.pairs {
                f(k);
                f(v);
            }
        }
    }

    /// Pre-order traversal of the subtree rooted at `self` (including `self`).
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Node)) {
        f(self);
        self.for_each_child(&mut |c| c.walk(f));
    }

    /// Pre-order mutable traversal (the callback runs before the children are visited).
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn walk_mut(&mut self, f: &mut dyn FnMut(&mut Node)) {
        f(self);
        self.for_each_child_mut(&mut |c| c.walk_mut(f));
    }

    /// Number of nodes in the subtree.
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn count(&self) -> usize {
        let mut n = 0;
        self.walk(&mut |_| n += 1);
        n
    }
}

/// A visitor over the AST. Override [`Visitor::visit_node`]; call [`walk_children`] inside it to
/// descend (the default implementation does exactly that).
#[allow(dead_code)] // kept for tests and tooling (crate-private)
pub trait Visitor {
    fn visit_node(&mut self, node: &Node) {
        walk_children(self, node);
    }
}

/// Visits all direct children of `node` with `v`.
#[allow(dead_code)] // kept for tests and tooling (crate-private)
pub fn walk_children<V: Visitor + ?Sized>(v: &mut V, node: &Node) {
    node.for_each_child(&mut |c| v.visit_node(c));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_counts_nodes() {
        let ast = crate::parser::parse("a.b[c = 1].d + $f(x, 2)").unwrap();
        let mut names = vec![];
        ast.root.walk(&mut |n| {
            if let Kind::Name(s) = &n.kind {
                names.push(s.clone())
            }
        });
        assert_eq!(names, ["a", "b", "c", "d", "x"]);
        assert!(ast.root.count() > 10);
    }

    #[test]
    fn visitor_default_descends() {
        struct C(usize);
        impl Visitor for C {
            fn visit_node(&mut self, n: &Node) {
                if matches!(n.kind, Kind::Num(_)) {
                    self.0 += 1;
                }
                walk_children(self, n);
            }
        }
        let ast = crate::parser::parse("[1, 2, {\"a\": 3}]").unwrap();
        let mut c = C(0);
        c.visit_node(&ast.root);
        assert_eq!(c.0, 3);
    }
}

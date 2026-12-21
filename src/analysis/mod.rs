//! Compile-time scope analysis: which frames exist at run time, which names live in which slot,
//! and which variable references must fall back to a dynamic (by-name) lookup.
//!
//! Frame-creating scopes (each corresponds to exactly one run-time [`Frame`](crate::runtime::lambda::Frame)):
//!
//! | scope | created by | slots |
//! |---|---|---|
//! | `Global` | `Expression::evaluate` | `$$`, external bindings, top-level `:=`, shadowable built-ins |
//! | `Lambda` | each call of a lambda | parameters, then `:=` bindings made directly in the body |
//! | `Block` | a `( ... )` that directly contains `:=` | those bindings |
//! | `Tuple` | each tuple of a tuple-mode path step | none statically; names come from the tuple |
//!
//! A variable reference becomes `Slot { hops, slot }`; `Tuple` scopes force `Dyn(name)` for the
//! names the path can bind (`@$x`, `#$i`, `%` labels).

use std::collections::{HashMap, HashSet};

use crate::ast::{Ast, Kind, Node, Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    Global,
    Lambda,
    Block,
    Tuple,
}

#[derive(Debug, Clone)]
pub struct Scope {
    pub kind: ScopeKind,
    /// slot order; only grown through [`Scope::declare`], which keeps `index` in step
    pub names: Vec<String>,
    /// name -> slot (O(1) lookups: a block with thousands of `:=` stays linear to compile)
    index: HashMap<String, usize>,
    /// For `Tuple` scopes: every name the path (or a nested path) can bind in its tuples.
    pub tuple_vars: HashSet<String>,
    /// `Global` only: names declared as shadowable built-ins (not `:=` bindings)
    pub shadow: HashSet<String>,
    /// names bound by a direct `:=` in this scope (their slots start unbound)
    pub binds: HashSet<String>,
}

impl Scope {
    pub fn new(kind: ScopeKind) -> Scope {
        Scope {
            kind,
            names: Vec::new(),
            index: HashMap::new(),
            tuple_vars: HashSet::new(),
            shadow: HashSet::new(),
            binds: HashSet::new(),
        }
    }
    pub fn slot_of(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }
    pub fn declare(&mut self, name: &str) -> usize {
        match self.slot_of(name) {
            Some(i) => i,
            None => {
                self.names.push(name.to_string());
                self.index.insert(name.to_string(), self.names.len() - 1);
                self.names.len() - 1
            }
        }
    }
}

/// Result of resolving a variable name against the scope chain.
#[derive(Debug, Clone, PartialEq)]
pub enum Located {
    /// Declared in a frame `hops` levels up.
    Slot { hops: u32, slot: u32, unbound: bool },
    /// Must be looked up by name at run time (tuple variables).
    Dyn,
    /// Not declared in any scope.
    Free,
}

/// The compile-time scope chain (innermost last).
#[derive(Debug, Clone, Default)]
pub struct Scopes {
    pub stack: Vec<Scope>,
}

impl Scopes {
    pub fn new() -> Scopes {
        Scopes { stack: Vec::new() }
    }
    pub fn push(&mut self, s: Scope) {
        self.stack.push(s)
    }
    pub fn pop(&mut self) -> Scope {
        self.stack.pop().expect("scope stack underflow")
    }
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn current(&mut self) -> &mut Scope {
        self.stack.last_mut().expect("no scope")
    }

    /// Resolve `name`, innermost scope first. The `Global` scope is searched like any other, so
    /// `Free` means "not even in the global frame".
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn locate(&self, name: &str) -> Located {
        self.locate_skip(name, 0)
    }

    /// Like [`locate`](Self::locate) but ignoring matches in the innermost `skip` scopes.
    pub fn locate_skip(&self, name: &str, skip: usize) -> Located {
        let mut hops = 0u32;
        for (k, sc) in self.stack.iter().rev().enumerate() {
            if k < skip {
                hops += 1;
                continue;
            }
            if sc.kind == ScopeKind::Tuple {
                if sc.tuple_vars.contains(name) {
                    return Located::Dyn;
                }
            } else if let Some(i) = sc.slot_of(name) {
                return Located::Slot {
                    hops,
                    slot: i as u32,
                    unbound: sc.binds.contains(name) && sc.kind != ScopeKind::Global,
                };
            }
            hops += 1;
        }
        Located::Free
    }

    /// Hops from the innermost frame to the global frame (the outermost scope).
    pub fn hops_to_global(&self) -> u32 {
        (self.stack.len() as u32).saturating_sub(1)
    }

    /// Slot of `name` in the global scope, declaring it if needed.
    pub fn declare_global(&mut self, name: &str) -> (u32, u32) {
        let hops = self.hops_to_global();
        let g = &mut self.stack[0];
        let i = g.declare(name);
        (hops, i as u32)
    }

    /// Resolve the target of a `:=`: the nearest non-tuple scope that declares `name`
    /// (pre-declared by `direct_binds`); falls back to declaring in the nearest non-tuple scope.
    pub fn bind_target(&mut self, name: &str) -> (u32, u32) {
        let mut hops = 0u32;
        let n = self.stack.len();
        for idx in (0..n).rev() {
            let sc = &mut self.stack[idx];
            if sc.kind != ScopeKind::Tuple {
                let i = sc.declare(name);
                return (hops, i as u32);
            }
            hops += 1;
        }
        unreachable!("no frame scope")
    }
}

/// Names bound by `:=` that are evaluated directly in the frame of the node being scanned:
/// the scan does not enter nested blocks or lambdas (they own their frames).
pub fn direct_binds<'a>(nodes: impl IntoIterator<Item = &'a Node>, out: &mut Vec<String>) {
    // first-seen order is kept; the set makes the duplicate check O(1)
    let mut seen: HashSet<String> = out.iter().cloned().collect();
    fn visit(n: &Node, out: &mut Vec<String>, seen: &mut HashSet<String>) {
        match &n.kind {
            Kind::Bind(b) => {
                if let Kind::Variable(name) = &b.lhs.kind {
                    if seen.insert(name.clone()) {
                        out.push(name.clone());
                    }
                }
                visit(&b.rhs, out, seen);
                visit_ann(n, out, seen);
                return;
            }
            Kind::Block(_) => {
                visit_ann(n, out, seen);
                return;
            }
            Kind::Lambda(l) if !l.thunk => return,
            _ => {}
        }
        n.for_each_child(&mut |c| visit(c, out, seen));
    }
    // annotations (predicates/stages/group) of a block node are evaluated in the enclosing frame
    fn visit_ann(n: &Node, out: &mut Vec<String>, seen: &mut HashSet<String>) {
        for p in &n.ann.predicate {
            visit(&p.expr, out, seen);
        }
        for s in &n.ann.stages {
            if let Stage::Filter(p) = s {
                visit(&p.expr, out, seen);
            }
        }
        if let Some(g) = &n.ann.group {
            for (k, v) in &g.pairs {
                visit(k, out, seen);
                visit(v, out, seen);
            }
        }
    }
    for n in nodes {
        visit(n, out, &mut seen);
    }
}

/// Every name a tuple-mode path starting at `steps` can bind in its tuples: `@$x`, `#$i`
/// (including nested paths, whose tuples are merged into the outer one) and `%` labels.
pub fn tuple_vars(ast: &Ast, steps: &[Node]) -> HashSet<String> {
    let mut set = HashSet::new();
    fn visit(ast: &Ast, n: &Node, set: &mut HashSet<String>) {
        if let Some(f) = &n.ann.focus {
            set.insert(f.clone());
        }
        if let Some(i) = &n.ann.index {
            set.insert(i.clone());
        }
        if let Some(a) = n.ann.ancestor {
            set.insert(ast.label(a).to_string());
        }
        if let Kind::Parent(s) = &n.kind {
            set.insert(ast.label(*s).to_string());
        }
        for s in &n.ann.stages {
            if let Stage::Index { name, .. } = s {
                set.insert(name.clone());
            }
        }
        n.for_each_child(&mut |c| visit(ast, c, set));
    }
    for s in steps {
        visit(ast, s, &mut set);
    }
    set
}

/// A snapshot of the compile-time scope chain at a `$eval` call site, so that the expression
/// passed to `$eval` can be lowered against the same frame layout at run time.
#[derive(Debug)]
pub struct EvalScope {
    pub id: u64,
    pub scopes: Scopes,
}

impl EvalScope {
    pub fn new(scopes: Scopes) -> EvalScope {
        use std::sync::atomic::{AtomicU64, Ordering};
        static IDS: AtomicU64 = AtomicU64::new(1);
        EvalScope { id: IDS.fetch_add(1, Ordering::Relaxed), scopes }
    }
}

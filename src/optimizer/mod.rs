//! Semantics-preserving AST rewrites.
//!
//! The optimizer is deliberately conservative: it only rewrites when the result is provably
//! identical to what the reference evaluator produces, including `undefined`/`null`/sequence
//! behaviour **and the errors that would be raised**. Nothing that could raise a run-time error is
//! folded, and no operand of unknown type is ever dropped (the JSonata2Java optimizer's `x + 0`,
//! `x * 1`, `x & ""`, `X and false` style identities are unsafe for exactly that reason and are
//! not ported).
//!
//! Rewrites (applied bottom-up in one pass; the result is a fixed point, so `optimize` is
//! idempotent). "Plain literal" means a string/number/boolean/null node without annotations.
//!
//! | # | Rewrite | Why it is safe |
//! |---|---------|----------------|
//! | R1 | `-(number literal)` -> negated number | pure; `-0` preserved |
//! | R2 | `n1 + n2`, `n1 - n2`, `n1 * n2` of plain number literals -> number | only when the result is finite (infinity would raise D1001 at run time) |
//! | R3 | `n1 / n2`, `n1 % n2` -> number | only when `n2 != 0` and the result is finite |
//! | R4 | `s1 & s2` of plain string literals -> string | pure (number operands are not folded: `$string` formatting is runtime's job) |
//! | R5 | `=`/`!=` of two plain literals of any kind -> boolean; `<`,`<=`,`>`,`>=` of two numbers or two strings -> boolean | mixed-type ordering raises T2009/T2010 and is left alone; strings compare by UTF-16 code units like JS |
//! | R6 | `lit and lit`, `lit or lit` -> boolean | uses `$boolean` semantics of the literals |
//! | R7 | `falsy-literal and X` -> `false`; `truthy-literal or X` -> `true` | the reference short-circuits: `X` is never evaluated. Only the *left* literal may absorb (a right literal would skip evaluation of a left operand that can throw) |
//! | R8 | `lit ? a : b` -> `a` or `b` (`lit ? a` -> `a` when truthy) | the condition is a constant. A falsy literal condition without `else` is kept (the result is `undefined`, which has no node) |
//! | R9 | step `(n1.n2...)` (a one-expression block holding a path made only of plain name/wildcard steps, optionally with filter stages) inside an enclosing non-tuple path -> the inner steps are spliced into the outer path | `a.(b.c)` evaluates `b.c` per `a` item and flattens, exactly like `a.b.c`; sorts, variables, array constructors, tuple/focus/index/parent annotations and `[]` are excluded |
//!
//! Not done on purpose: unwrapping other single-expression blocks (blocks open a variable frame),
//! `true and X` / `false or X` (would need a `$boolean(X)` wrapper), `x & ""`, `x + 0`, double
//! negation, and anything touching `Parent`/ancestor slots.
use crate::ast::*;

/// Optimizes a whole tree.
pub fn optimize(ast: Ast) -> Ast {
    Ast { root: optimize_node(ast.root), slots: ast.slots }
}

/// Optimizes one subtree.
pub fn optimize_node(mut node: Node) -> Node {
    if crate::runtime::stack::trip() {
        return node; // the caller turns the record into S0218
    }
    node.for_each_child_mut(&mut |c| {
        let n = std::mem::replace(c, Node::new(0, Kind::Null));
        *c = optimize_node(n);
    });
    rewrite(node)
}

fn no_ann(n: &Node) -> bool {
    n.ann == Annotations::default()
}

/// `$boolean()` of a plain literal.
fn truthy(n: &Node) -> Option<bool> {
    if !n.is_plain_literal() {
        return None;
    }
    Some(match &n.kind {
        Kind::Bool(b) => *b,
        Kind::Null => false,
        Kind::Num(v) => *v != 0.0,
        Kind::Str(s) => !s.is_empty(),
        _ => return None,
    })
}

fn cmp_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn rewrite(node: Node) -> Node {
    match node.kind {
        Kind::Negate(ref inner) if no_ann(&node) => {
            if let (Kind::Num(v), true) = (&inner.kind, no_ann(inner)) {
                let mut n = Node::new(inner.position, Kind::Num(-v)); // R1
                n.ann = Annotations::default();
                return n;
            }
            node
        }
        Kind::Binary(ref b) if no_ann(&node) => match fold_binary(b, node.position) {
            Some(k) => Node::new(node.position, k),
            None => node,
        },
        Kind::Condition(_) if no_ann(&node) => fold_condition(node),
        Kind::Path(_) => flatten_path(node),
        _ => node,
    }
}

fn fold_binary(b: &Binary, _pos: usize) -> Option<Kind> {
    let (l, r) = (&*b.lhs, &*b.rhs);
    // R7: absorbing left literal
    if let Some(lt) = truthy(l) {
        match b.op {
            BinaryOp::And if !lt => return Some(Kind::Bool(false)),
            BinaryOp::Or if lt => return Some(Kind::Bool(true)),
            _ => {}
        }
        // R6
        if let Some(rt) = truthy(r) {
            match b.op {
                BinaryOp::And => return Some(Kind::Bool(lt && rt)),
                BinaryOp::Or => return Some(Kind::Bool(lt || rt)),
                _ => {}
            }
        }
    }
    if !l.is_plain_literal() || !r.is_plain_literal() {
        return None;
    }
    match (&l.kind, &r.kind) {
        (Kind::Num(x), Kind::Num(y)) => {
            let (x, y) = (*x, *y);
            let fin = |v: f64| if v.is_finite() { Some(Kind::Num(v)) } else { None };
            match b.op {
                BinaryOp::Add => fin(x + y),
                BinaryOp::Sub => fin(x - y),
                BinaryOp::Mul => fin(x * y),
                BinaryOp::Div if y != 0.0 => fin(x / y),
                BinaryOp::Mod if y != 0.0 => fin(x % y),
                BinaryOp::Eq => Some(Kind::Bool(x == y)),
                BinaryOp::Ne => Some(Kind::Bool(x != y)),
                BinaryOp::Lt => Some(Kind::Bool(x < y)),
                BinaryOp::Le => Some(Kind::Bool(x <= y)),
                BinaryOp::Gt => Some(Kind::Bool(x > y)),
                BinaryOp::Ge => Some(Kind::Bool(x >= y)),
                _ => None,
            }
        }
        (Kind::Str(x), Kind::Str(y)) => {
            use std::cmp::Ordering::*;
            match b.op {
                BinaryOp::Concat => Some(Kind::Str(format!("{}{}", x, y))),
                BinaryOp::Eq => Some(Kind::Bool(x == y)),
                BinaryOp::Ne => Some(Kind::Bool(x != y)),
                BinaryOp::Lt => Some(Kind::Bool(cmp_utf16(x, y) == Less)),
                BinaryOp::Le => Some(Kind::Bool(cmp_utf16(x, y) != Greater)),
                BinaryOp::Gt => Some(Kind::Bool(cmp_utf16(x, y) == Greater)),
                BinaryOp::Ge => Some(Kind::Bool(cmp_utf16(x, y) != Less)),
                _ => None,
            }
        }
        (Kind::Bool(x), Kind::Bool(y)) => match b.op {
            BinaryOp::Eq => Some(Kind::Bool(x == y)),
            BinaryOp::Ne => Some(Kind::Bool(x != y)),
            _ => None,
        },
        (Kind::Null, Kind::Null) => match b.op {
            BinaryOp::Eq => Some(Kind::Bool(true)),
            BinaryOp::Ne => Some(Kind::Bool(false)),
            _ => None,
        },
        // different literal kinds: (in)equality is well defined, ordering raises an error
        _ => match b.op {
            BinaryOp::Eq => Some(Kind::Bool(false)),
            BinaryOp::Ne => Some(Kind::Bool(true)),
            _ => None,
        },
    }
}

fn fold_condition(node: Node) -> Node {
    let Kind::Condition(c) = &node.kind else { return node };
    let Some(t) = truthy(&c.condition) else { return node };
    if t {
        let Kind::Condition(c) = node.kind else { unreachable!() };
        *c.then
    } else if c.else_.is_some() {
        let Kind::Condition(c) = node.kind else { unreachable!() };
        *c.else_.unwrap()
    } else {
        node
    }
}

/// A step that is a plain name or wildcard, optionally with filter stages.
fn simple_step(s: &Node) -> bool {
    let a = &s.ann;
    matches!(s.kind, Kind::Name(_) | Kind::Wildcard)
        && !a.keep_array
        && !a.tuple
        && a.focus.is_none()
        && a.index.is_none()
        && !a.consarray
        && a.ancestor.is_none()
        && a.seeking_parent.is_empty()
        && a.predicate.is_empty()
        && a.group.is_none()
        && a.stages.iter().all(|st| matches!(st, Stage::Filter(_)))
}

/// R9 candidate: a block step holding exactly one path of simple steps.
fn splice_candidate(step: &Node) -> bool {
    if !no_ann(step) {
        return false;
    }
    let Kind::Block(items) = &step.kind else { return false };
    if items.len() != 1 {
        return false;
    }
    let inner = &items[0];
    match &inner.kind {
        Kind::Path(p) => {
            !p.keep_singleton_array && no_ann(inner) && !p.steps.is_empty() && p.steps.iter().all(simple_step)
        }
        _ => false,
    }
}

fn flatten_path(mut node: Node) -> Node {
    let outer_ok = no_ann(&node) || {
        let a = &node.ann;
        !a.tuple && a.group.is_none() && a.seeking_parent.is_empty()
    };
    let Kind::Path(p) = &mut node.kind else { return node };
    if !outer_ok || p.steps.iter().any(|s| s.ann.tuple) || !p.steps.iter().any(splice_candidate) {
        return node;
    }
    let old = std::mem::take(&mut p.steps);
    for s in old {
        if splice_candidate(&s) {
            let Kind::Block(mut items) = s.kind else { unreachable!() };
            let Kind::Path(inner) = items.pop().unwrap().kind else { unreachable!() };
            p.steps.extend(inner.steps);
        } else {
            p.steps.push(s);
        }
    }
    node
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;

    fn opt(src: &str) -> String {
        optimize(parse(src).unwrap()).to_sexpr()
    }

    #[test]
    fn folds_arithmetic_and_strings() {
        assert_eq!(opt("1 + 2 * 3"), "(num 7)");
        assert_eq!(opt("-(1 + 2)"), "(neg (block (num 3)))");
        assert_eq!(opt("\"a\" & \"b\""), "(str \"ab\")");
        assert_eq!(opt("10 / 4"), "(num 2.5e0)");
        assert_eq!(opt("7 % 4"), "(num 3)");
    }

    #[test]
    fn never_folds_errors() {
        assert_eq!(opt("1 / 0"), "(/ (num 1) (num 0))");
        assert_eq!(opt("1 % 0"), "(% (num 1) (num 0))");
        assert!(opt("1e308 * 10").starts_with("(* "));
        assert_eq!(opt("1 < \"a\""), "(< (num 1) (str \"a\"))");
        assert_eq!(opt("\"a\" + 1"), "(+ (str \"a\") (num 1))");
        assert_eq!(opt("x + 0"), "(+ (path (name \"x\")) (num 0))");
        assert_eq!(opt("x & \"\""), "(& (path (name \"x\")) (str \"\"))");
    }

    #[test]
    fn comparisons_and_booleans() {
        assert_eq!(opt("1 < 2"), "(bool true)");
        assert_eq!(opt("\"a\" = \"a\""), "(bool true)");
        assert_eq!(opt("1 = \"1\""), "(bool false)");
        assert_eq!(opt("null = null"), "(bool true)");
        assert_eq!(opt("true and false"), "(bool false)");
        assert_eq!(opt("false and $error(\"x\")"), "(bool false)");
        assert_eq!(opt("true or $error(\"x\")"), "(bool true)");
        // right literal must not absorb: left may throw
        assert_eq!(opt("$error(\"x\") and false"), "(and (call (var \"error\") (str \"x\")) (bool false))");
        // left literal that does not decide stays
        assert_eq!(opt("true and x"), "(and (bool true) (path (name \"x\")))");
    }

    #[test]
    fn conditions() {
        assert_eq!(opt("true ? 1 : 2"), "(num 1)");
        assert_eq!(opt("0 ? 1 : 2"), "(num 2)");
        assert_eq!(opt("false ? 1"), "(if (bool false) (num 1))");
        assert_eq!(opt("x ? 1 : 2"), "(if (path (name \"x\")) (num 1) (num 2))");
    }

    #[test]
    fn path_flatten() {
        assert_eq!(opt("a.(b.c)"), "(path (name \"a\") (name \"b\") (name \"c\"))");
        assert_eq!(opt("(a.b).c"), "(path (name \"a\") (name \"b\") (name \"c\"))");
        // sorts and variables are not spliced
        assert!(opt("a.(b^(c))").contains("block"));
        assert!(opt("a.($x.b)").contains("block"));
        assert!(opt("a.(b.c)[0]").contains("block"));
    }
}

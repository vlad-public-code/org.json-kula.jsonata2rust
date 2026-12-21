//! Text dump of a lowered program (`Expression::explain`).

use super::*;

pub fn explain(p: &Program, notes: &[String]) -> String {
    let mut out = String::new();
    out.push_str("global frame: ");
    out.push_str(&format!("{:?}\n", p.global_names));
    if !p.free_names.is_empty() {
        out.push_str(&format!("external bindings: {:?}\n", p.free_names));
    }
    for n in notes {
        out.push_str(n);
        out.push('\n');
    }
    node(&p.root, 0, &mut out);
    out
}

fn pad(d: usize, out: &mut String) {
    for _ in 0..d {
        out.push_str("  ");
    }
}

fn loc(l: &Loc) -> String {
    match l {
        Loc::Slot { hops, slot } => format!("slot({hops},{slot})"),
        Loc::Dyn(n) => format!("dyn({n})"),
        Loc::Unbound => "unbound".into(),
    }
}

fn pred(p: &Pred, d: usize, out: &mut String) {
    match p {
        Pred::Index(i) => {
            pad(d, out);
            out.push_str(&format!("index {i}\n"));
        }
        Pred::Expr(n) => {
            pad(d, out);
            out.push_str("filter\n");
            node(n, d + 1, out);
        }
    }
}

fn node(n: &Node, d: usize, out: &mut String) {
    pad(d, out);
    let mut flags = String::new();
    if n.keep_array {
        flags.push_str(" []");
    }
    match &n.kind {
        Kind::Const(c) => out.push_str(&format!("const {c:?}{flags}\n")),
        Kind::Regex { pattern, flags: f } => out.push_str(&format!("regex /{pattern}/{f}\n")),
        Kind::Context => out.push_str("context\n"),
        Kind::Var(l) => out.push_str(&format!("var {}{flags}\n", loc(l))),
        Kind::VarUnbound { hops, slot, fallback } => {
            out.push_str(&format!(
                "var slot({hops},{slot}) [may be unbound]{}
",
                if fallback.is_some() { " with fallback" } else { "" }
            ));
            if let Some(f) = fallback {
                node(f, d + 1, out);
            }
        }
        Kind::Builtin { f, hops, slot } => out.push_str(&format!("builtin ${} (shadow slot {hops},{slot})\n", f.name)),
        Kind::Name(s) => out.push_str(&format!("name {s}{flags}\n")),
        Kind::Wildcard => out.push_str("wildcard\n"),
        Kind::Descendant => out.push_str("descendant\n"),
        Kind::Placeholder => out.push_str("placeholder\n"),
        Kind::Path(p) => {
            out.push_str(&format!(
                "path{}{}{}{}\n",
                if p.keep_singleton { " keep-singleton" } else { "" },
                if p.first_tuple.is_some() { " TUPLE-MODE" } else { "" },
                if p.tuple_result { " tuple-result" } else { "" },
                flags
            ));
            for s in &p.steps {
                pad(d + 1, out);
                out.push_str(&format!(
                    "step{}{}{}{}\n",
                    if s.in_tuple_scope { " [tuple]" } else { "" },
                    s.focus.as_ref().map(|f| format!(" @${f}")).unwrap_or_default(),
                    s.index.as_ref().map(|f| format!(" #${f}")).unwrap_or_default(),
                    s.ancestor.as_ref().map(|f| format!(" ancestor={f}")).unwrap_or_default(),
                ));
                match &s.node {
                    StepNode::Expr(e) => node(e, d + 2, out),
                    StepNode::Sort(terms) => {
                        for t in terms {
                            pad(d + 2, out);
                            out.push_str(if t.desc { "sort desc\n" } else { "sort asc\n" });
                            node(&t.expr, d + 3, out);
                        }
                    }
                }
                for st in &s.stages {
                    match st {
                        Stage::Filter(p) => pred(p, d + 2, out),
                        Stage::Index(i) => {
                            pad(d + 2, out);
                            out.push_str(&format!("index-binding ${i}\n"));
                        }
                    }
                }
            }
            if let Some(g) = &p.group {
                group(g, d + 1, out);
            }
        }
        Kind::Binary { op, lhs, rhs } => {
            out.push_str(&format!("binary {}{flags}\n", op.as_str()));
            node(lhs, d + 1, out);
            node(rhs, d + 1, out);
        }
        Kind::Negate(e) => {
            out.push_str("negate\n");
            node(e, d + 1, out);
        }
        Kind::Bind { hops, slot, rhs } => {
            out.push_str(&format!("bind slot({hops},{slot})\n"));
            node(rhs, d + 1, out);
        }
        Kind::Apply { lhs, rhs } => {
            out.push_str("apply\n");
            node(lhs, d + 1, out);
            node(rhs, d + 1, out);
        }
        Kind::Array { items, cons } => {
            out.push_str(&format!("array{}\n", if *cons { " cons" } else { "" }));
            for i in items {
                node(i, d + 1, out);
            }
        }
        Kind::Object(g) => group(g, d, out),
        Kind::Cond { cond, then, else_ } => {
            out.push_str("if\n");
            node(cond, d + 1, out);
            node(then, d + 1, out);
            if let Some(e) = else_ {
                node(e, d + 1, out);
            }
        }
        Kind::Call(c) | Kind::Partial(c) => {
            out.push_str(&format!(
                "{} ${}\n",
                if matches!(n.kind, Kind::Call(_)) { "call" } else { "partial" },
                c.name
            ));
            node(&c.proc, d + 1, out);
            for a in &c.args {
                node(a, d + 1, out);
            }
        }
        Kind::Lambda(l) => {
            out.push_str(&format!("lambda params={} frame={}\n", l.params, l.frame_slots));
            node(&l.body, d + 1, out);
        }
        Kind::Thunk(t) => {
            out.push_str("thunk (tail call)\n");
            node(&t.proc, d + 1, out);
            for a in &t.args {
                node(a, d + 1, out);
            }
        }
        Kind::Block { frame_slots, exprs } => {
            out.push_str(&format!("block{}\n", frame_slots.map(|s| format!(" frame={s}")).unwrap_or_default()));
            for e in exprs {
                node(e, d + 1, out);
            }
        }
        Kind::Transform(t) => {
            out.push_str("transform\n");
            node(&t.pattern, d + 1, out);
            node(&t.update, d + 1, out);
            if let Some(x) = &t.delete {
                node(x, d + 1, out);
            }
        }
    }
    for p in &n.preds {
        pred(p, d + 1, out);
    }
    if let Some(g) = &n.group {
        group(g, d + 1, out);
    }
}

fn group(g: &Group, d: usize, out: &mut String) {
    pad(d, out);
    out.push_str("group\n");
    for (k, v) in &g.pairs {
        node(k, d + 1, out);
        node(v, d + 2, out);
    }
}

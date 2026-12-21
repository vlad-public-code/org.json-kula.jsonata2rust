//! S-expression dump of the AST (for tests, debugging and `explain` output).
//!
//! Examples:
//! ```text
//! a.b[c = 1]   =>  (path (name "a") (name "b" :stages ((filter (= (path (name "c")) (num 1))))))
//! $x + 1       =>  (+ (var "x") (num 1))
//! ```
//! Annotations are appended as `:keyword value` pairs after the node's own children.
use super::*;
use std::fmt::{self, Write};

fn q(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn num(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{:e}", n)
    }
}

impl Node {
    /// Renders this subtree as an S-expression.
    pub fn to_sexpr(&self) -> String {
        let mut s = String::new();
        self.write_sexpr(&mut s);
        s
    }

    fn write_list(out: &mut String, items: &[Node]) {
        for (i, n) in items.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            n.write_sexpr(out);
        }
    }

    fn write_sexpr(&self, out: &mut String) {
        out.push('(');
        match &self.kind {
            Kind::Str(s) => {
                out.push_str("str ");
                out.push_str(&q(s));
            }
            Kind::Num(n) => {
                out.push_str("num ");
                out.push_str(&num(*n));
            }
            Kind::Bool(b) => {
                let _ = write!(out, "bool {}", b);
            }
            Kind::Null => out.push_str("null"),
            Kind::Regex(r) => {
                let _ = write!(out, "regex {} {}", q(&r.pattern), q(&r.flags));
            }
            Kind::Variable(v) => {
                let _ = write!(out, "var {}", q(v));
            }
            Kind::Name(v) => {
                let _ = write!(out, "name {}", q(v));
            }
            Kind::Wildcard => out.push('*'),
            Kind::Descendant => out.push_str("**"),
            Kind::Parent(s) => {
                let _ = write!(out, "parent #{}", s);
            }
            Kind::Placeholder => out.push('?'),
            Kind::Path(p) => {
                out.push_str("path ");
                Self::write_list(out, &p.steps);
                if p.keep_singleton_array {
                    out.push_str(" :keep-singleton");
                }
            }
            Kind::Sort(s) => {
                out.push_str("sort");
                for t in &s.terms {
                    out.push_str(if t.descending { " (desc " } else { " (asc " });
                    t.expr.write_sexpr(out);
                    out.push(')');
                }
            }
            Kind::Binary(b) => {
                out.push_str(b.op.as_str());
                out.push(' ');
                b.lhs.write_sexpr(out);
                out.push(' ');
                b.rhs.write_sexpr(out);
            }
            Kind::Bind(b) => {
                out.push_str("bind ");
                b.lhs.write_sexpr(out);
                out.push(' ');
                b.rhs.write_sexpr(out);
            }
            Kind::Apply(b) => {
                out.push_str("apply ");
                b.lhs.write_sexpr(out);
                out.push(' ');
                b.rhs.write_sexpr(out);
            }
            Kind::Negate(e) => {
                out.push_str("neg ");
                e.write_sexpr(out);
            }
            Kind::Array(v) => {
                out.push_str("array");
                if !v.is_empty() {
                    out.push(' ');
                }
                Self::write_list(out, v);
            }
            Kind::Object(pairs) => {
                out.push_str("object");
                for (k, v) in pairs {
                    out.push_str(" (");
                    k.write_sexpr(out);
                    out.push(' ');
                    v.write_sexpr(out);
                    out.push(')');
                }
            }
            Kind::Condition(c) => {
                out.push_str("if ");
                c.condition.write_sexpr(out);
                out.push(' ');
                c.then.write_sexpr(out);
                if let Some(e) = &c.else_ {
                    out.push(' ');
                    e.write_sexpr(out);
                }
            }
            Kind::Function(c) | Kind::Partial(c) => {
                out.push_str(if matches!(self.kind, Kind::Partial(_)) { "partial " } else { "call " });
                c.procedure.write_sexpr(out);
                for a in &c.args {
                    out.push(' ');
                    a.write_sexpr(out);
                }
            }
            Kind::Lambda(l) => {
                out.push_str(if l.thunk { "thunk" } else { "lambda" });
                let ps: Vec<String> = l.params.iter().map(|p| q(p)).collect();
                let _ = write!(out, " ({})", ps.join(" "));
                if let Some(s) = &l.signature {
                    let _ = write!(out, " {}", q(s));
                }
                out.push(' ');
                l.body.write_sexpr(out);
            }
            Kind::Block(v) => {
                out.push_str("block");
                if !v.is_empty() {
                    out.push(' ');
                }
                Self::write_list(out, v);
            }
            Kind::Transform(t) => {
                out.push_str("transform ");
                t.pattern.write_sexpr(out);
                out.push(' ');
                t.update.write_sexpr(out);
                if let Some(d) = &t.delete {
                    out.push(' ');
                    d.write_sexpr(out);
                }
            }
        }
        self.write_ann(out);
        out.push(')');
    }

    fn write_ann(&self, out: &mut String) {
        let a = &self.ann;
        if a.keep_array {
            out.push_str(" :keep-array");
        }
        if a.tuple {
            out.push_str(" :tuple");
        }
        if let Some(f) = &a.focus {
            let _ = write!(out, " :focus {}", q(f));
        }
        if let Some(i) = &a.index {
            let _ = write!(out, " :index {}", q(i));
        }
        if a.consarray {
            out.push_str(" :consarray");
        }
        if let Some(s) = a.ancestor {
            let _ = write!(out, " :ancestor #{}", s);
        }
        if !a.seeking_parent.is_empty() {
            let _ = write!(out, " :seeking-parent {:?}", a.seeking_parent);
        }
        if !a.predicate.is_empty() {
            out.push_str(" :predicate (");
            for (i, p) in a.predicate.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                out.push_str("(filter ");
                p.expr.write_sexpr(out);
                out.push(')');
            }
            out.push(')');
        }
        if !a.stages.is_empty() {
            out.push_str(" :stages (");
            for (i, s) in a.stages.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                match s {
                    Stage::Filter(p) => {
                        out.push_str("(filter ");
                        p.expr.write_sexpr(out);
                        out.push(')');
                    }
                    Stage::Index { name, .. } => {
                        let _ = write!(out, "(index {})", q(name));
                    }
                }
            }
            out.push(')');
        }
        if let Some(g) = &a.group {
            out.push_str(" :group (");
            for (i, (k, v)) in g.pairs.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                out.push('(');
                k.write_sexpr(out);
                out.push(' ');
                v.write_sexpr(out);
                out.push(')');
            }
            out.push(')');
        }
    }
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_sexpr())
    }
}

impl fmt::Display for Ast {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_sexpr())
    }
}

impl Ast {
    /// S-expression dump of the whole tree.
    pub fn to_sexpr(&self) -> String {
        let mut s = self.root.to_sexpr();
        if !self.slots.is_empty() {
            s.push_str(" :slots (");
            for (i, sl) in self.slots.iter().enumerate() {
                if i > 0 {
                    s.push(' ');
                }
                let _ = write!(s, "({} {})", q(&sl.label), sl.level);
            }
            s.push(')');
        }
        s
    }
}

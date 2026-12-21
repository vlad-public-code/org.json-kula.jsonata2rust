//! Conversion of the dynamic post-processed tree into the typed [`crate::ast`] tree.
use super::err;
use super::raw::*;
use crate::ast::*;
use crate::error::{Arg, Result};

pub(super) fn finish(root: Raw, slots: Vec<Slot>) -> Result<Ast> {
    Ok(Ast { root: conv(root)?, slots })
}

fn bx(o: Option<Box<Raw>>, what: &str) -> Result<Box<Node>> {
    match o {
        Some(b) => Ok(Box::new(conv(*b)?)),
        None => Err(err("S0206", 0, Some(Arg::Str(format!("missing {}", what))), None)),
    }
}

fn list(v: Vec<Raw>) -> Result<Vec<Node>> {
    v.into_iter().map(conv).collect()
}

fn pairs(v: Vec<(Raw, Raw)>) -> Result<Vec<(Node, Node)>> {
    v.into_iter().map(|(k, v)| Ok((conv(k)?, conv(v)?))).collect()
}

fn filter(f: RFilter) -> Result<Filter> {
    Ok(Filter { expr: Box::new(conv(f.expr)?), position: f.position })
}

fn conv(r: Raw) -> Result<Node> {
    if crate::runtime::stack::exhausted() {
        return Err(crate::runtime::stack::too_deep(r.position));
    }
    let position = r.position;
    let name = |v: &RVal| v.as_str().unwrap_or("").to_string();
    let kind = match r.ty {
        Ty::String => Kind::Str(name(&r.value)),
        Ty::Number => Kind::Num(match r.value {
            RVal::Num(n) => n,
            _ => 0.0,
        }),
        Ty::Value => match r.value {
            RVal::Bool(b) => Kind::Bool(b),
            _ => Kind::Null,
        },
        Ty::Regex => match &r.value {
            RVal::Regex { pattern, flags } => Kind::Regex(RegexLit { pattern: pattern.clone(), flags: flags.clone() }),
            _ => Kind::Regex(RegexLit { pattern: String::new(), flags: String::new() }),
        },
        Ty::Variable => Kind::Variable(name(&r.value)),
        Ty::Name => Kind::Name(name(&r.value)),
        Ty::Wildcard => Kind::Wildcard,
        Ty::Descendant => Kind::Descendant,
        Ty::Parent => Kind::Parent(r.slot.expect("parent without slot")),
        Ty::Operator => Kind::Placeholder,
        Ty::Path => Kind::Path(Path { steps: list(r.steps)?, keep_singleton_array: r.keep_singleton_array }),
        Ty::Sort => {
            let mut terms = Vec::new();
            for t in r.terms {
                terms.push(SortTerm { descending: t.descending, expr: conv(t.expression)? });
            }
            Kind::Sort(Sort { terms })
        }
        Ty::Binary => {
            let op = BinaryOp::from_str(r.value.as_str().unwrap_or(""))
                .ok_or_else(|| err("S0206", position, Some(r.value.to_arg()), None))?;
            Kind::Binary(Binary { op, lhs: bx(r.lhs, "lhs")?, rhs: bx(r.rhs, "rhs")? })
        }
        Ty::Bind => Kind::Bind(Bind { lhs: bx(r.lhs, "lhs")?, rhs: bx(r.rhs, "rhs")? }),
        Ty::Apply => Kind::Apply(Apply { lhs: bx(r.lhs, "lhs")?, rhs: bx(r.rhs, "rhs")? }),
        Ty::Unary => {
            if r.value.is_str("[") {
                Kind::Array(list(r.expressions)?)
            } else if r.value.is_str("{") {
                Kind::Object(pairs(r.pairs)?)
            } else {
                Kind::Negate(bx(r.expression, "operand")?)
            }
        }
        Ty::Condition => Kind::Condition(Condition {
            condition: bx(r.condition, "condition")?,
            then: bx(r.then, "then")?,
            else_: match r.else_ {
                Some(e) => Some(Box::new(conv(*e)?)),
                None => None,
            },
        }),
        Ty::Function | Ty::Partial => {
            let call = Call { procedure: bx(r.procedure, "procedure")?, args: list(r.arguments)? };
            if r.ty == Ty::Function {
                Kind::Function(call)
            } else {
                Kind::Partial(call)
            }
        }
        Ty::Lambda => Kind::Lambda(Lambda {
            params: r.arguments.iter().map(|a| name(&a.value)).collect(),
            signature: r.signature,
            body: bx(r.body, "body")?,
            thunk: r.thunk,
        }),
        Ty::Block => Kind::Block(list(r.expressions)?),
        Ty::Transform => Kind::Transform(Transform {
            pattern: bx(r.pattern, "pattern")?,
            update: bx(r.update, "update")?,
            delete: match r.delete {
                Some(d) => Some(Box::new(conv(*d)?)),
                None => None,
            },
        }),
        Ty::None => return Err(err("S0207", position, Some(r.value.to_arg()), None)),
    };

    let mut ann = Annotations {
        keep_array: r.keep_array,
        tuple: r.tuple,
        focus: r.focus,
        index: r.index,
        consarray: r.consarray,
        ancestor: r.ancestor,
        seeking_parent: r.seeking_parent.unwrap_or_default(),
        ..Default::default()
    };
    if let Some(p) = r.predicate {
        ann.predicate = p.into_iter().map(filter).collect::<Result<_>>()?;
    }
    if let Some(s) = r.stages {
        for st in s {
            ann.stages.push(match st {
                RStage::Filter(f) => Stage::Filter(filter(f)?),
                RStage::Index { name, position } => Stage::Index { name, position },
            });
        }
    }
    if let Some(g) = r.group {
        ann.group = Some(Group { pairs: pairs(g.pairs)?, position: g.position });
    }
    Ok(Node { position, kind, ann })
}

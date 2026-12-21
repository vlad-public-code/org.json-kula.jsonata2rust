//! Port of the post-parse stage of `parser.js`: `processAST`, `seekParent`, `pushAncestry`,
//! `resolveAncestry` and `tailCallOptimize`. Structure and evaluation order follow the JS code
//! exactly (the order matters: it determines the numbering of parent slots).
use super::raw::*;
use super::{err, Parser};
use crate::ast::Slot;
use crate::error::{Arg, Result};

fn take(o: &mut Option<Box<Raw>>) -> Raw {
    *o.take().expect("malformed raw node")
}

fn truthy_focus(r: &Raw) -> bool {
    matches!(&r.focus, Some(f) if !f.is_empty())
}

/// JS `pushAncestry(result, value)`.
fn push_ancestry(result: &mut Raw, value: &Raw) {
    if value.seeking_parent.is_some() || value.ty == Ty::Parent {
        let mut slots = value.seeking_parent.clone().unwrap_or_default();
        if value.ty == Ty::Parent {
            slots.push(value.slot.expect("parent without slot"));
        }
        match &mut result.seeking_parent {
            None => result.seeking_parent = Some(slots),
            Some(v) => v.extend(slots),
        }
    }
}

/// JS `tailCallOptimize`.
fn tail_call_optimize(mut expr: Raw) -> Raw {
    match expr.ty {
        Ty::Function if expr.predicate.is_none() => {
            let mut thunk = Raw::new(Ty::Lambda, RVal::None, expr.position);
            thunk.thunk = true;
            thunk.body = Some(Box::new(expr));
            thunk
        }
        Ty::Condition => {
            let then = take(&mut expr.then);
            expr.then = Some(Box::new(tail_call_optimize(then)));
            if let Some(e) = expr.else_.take() {
                expr.else_ = Some(Box::new(tail_call_optimize(*e)));
            }
            expr
        }
        Ty::Block => {
            if let Some(last) = expr.expressions.pop() {
                expr.expressions.push(tail_call_optimize(last));
            }
            expr
        }
        _ => expr,
    }
}

impl Parser {
    /// JS `seekParent(node, slot)`.
    fn seek_parent(&mut self, node: &mut Raw, slot: usize) -> Result<()> {
        match node.ty {
            Ty::Name | Ty::Wildcard => {
                self.slots[slot].level -= 1;
                if self.slots[slot].level == 0 {
                    match node.ancestor {
                        None => node.ancestor = Some(slot),
                        Some(existing) => {
                            // reuse the existing label
                            let label = self.slots[existing].label.clone();
                            self.slots[slot].label = label;
                            node.ancestor = Some(slot);
                        }
                    }
                    node.tuple = true;
                }
            }
            Ty::Parent => self.slots[slot].level += 1,
            Ty::Block => {
                // look in last expression in the block
                if !node.expressions.is_empty() {
                    node.tuple = true;
                    let last = node.expressions.len() - 1;
                    self.seek_parent(&mut node.expressions[last], slot)?;
                }
            }
            Ty::Path => {
                // last step in path
                node.tuple = true;
                let mut index = node.steps.len() as isize - 1;
                self.seek_parent(&mut node.steps[index as usize], slot)?;
                index -= 1;
                while self.slots[slot].level > 0 && index >= 0 {
                    // check previous steps
                    self.seek_parent(&mut node.steps[index as usize], slot)?;
                    index -= 1;
                }
            }
            _ => return Err(err("S0217", node.position, Some(Arg::Str(node.ty.as_str().to_string())), None)),
        }
        Ok(())
    }

    /// JS `resolveAncestry(path)`.
    fn resolve_ancestry(&mut self, path: &mut Raw) -> Result<()> {
        let last = path.steps.len() - 1;
        let laststep = &path.steps[last];
        let mut slots = laststep.seeking_parent.clone().unwrap_or_default();
        if laststep.ty == Ty::Parent {
            slots.push(laststep.slot.expect("parent without slot"));
        }
        for slot in slots {
            let mut index = path.steps.len() as isize - 2;
            while self.slots[slot].level > 0 {
                if index < 0 {
                    match &mut path.seeking_parent {
                        None => path.seeking_parent = Some(vec![slot]),
                        Some(v) => v.push(slot),
                    }
                    break;
                }
                // try previous step
                let mut step = index as usize;
                index -= 1;
                // multiple contiguous steps that bind the focus should be skipped
                while index >= 0 && truthy_focus(&path.steps[step]) && truthy_focus(&path.steps[index as usize]) {
                    step = index as usize;
                    index -= 1;
                }
                self.seek_parent(&mut path.steps[step], slot)?;
            }
        }
        Ok(())
    }

    /// JS `processAST`.
    pub(super) fn process(&mut self, mut expr: Raw) -> Result<Raw> {
        if crate::runtime::stack::exhausted() {
            return Err(crate::runtime::stack::too_deep(expr.position));
        }
        let keep_array = expr.keep_array;
        let mut result: Raw = match expr.ty {
            Ty::Binary => {
                let op = expr.value.as_str().unwrap_or("").to_string();
                match op.as_str() {
                    "." => {
                        let lstep = self.process(take(&mut expr.lhs))?;
                        let lparent = if lstep.ty == Ty::Parent { lstep.slot } else { None };
                        let mut result = if lstep.ty == Ty::Path { lstep } else { Raw::path(vec![lstep]) };
                        if let Some(s) = lparent {
                            result.seeking_parent = Some(vec![s]);
                        }
                        let mut rest = self.process(take(&mut expr.rhs))?;
                        if rest.ty == Ty::Path {
                            result.steps.append(&mut rest.steps);
                        } else {
                            if let Some(p) = rest.predicate.take() {
                                rest.stages = Some(p.into_iter().map(RStage::Filter).collect());
                            }
                            result.steps.push(rest);
                        }
                        // literal steps: numbers/booleans/null are errors, strings become names
                        for step in &result.steps {
                            if matches!(step.ty, Ty::Number | Ty::Value) {
                                return Err(err("S0213", step.position, None, Some(step.value.to_arg())));
                            }
                        }
                        for step in result.steps.iter_mut() {
                            if step.ty == Ty::String {
                                step.ty = Ty::Name;
                            }
                        }
                        if result.steps.iter().any(|s| s.keep_array) {
                            result.keep_singleton_array = true;
                        }
                        let is_arr = |s: &Raw| s.ty == Ty::Unary && s.value.is_str("[");
                        if is_arr(&result.steps[0]) {
                            result.steps[0].consarray = true;
                        }
                        let l = result.steps.len() - 1;
                        if is_arr(&result.steps[l]) {
                            result.steps[l].consarray = true;
                        }
                        self.resolve_ancestry(&mut result)?;
                        result
                    }
                    "[" => {
                        // predicated step
                        let mut result = self.process(take(&mut expr.lhs))?;
                        let is_path = result.ty == Ty::Path;
                        let step: &mut Raw = if is_path { result.steps.last_mut().unwrap() } else { &mut result };
                        if step.group.is_some() {
                            return Err(err("S0209", expr.position, None, None));
                        }
                        if is_path {
                            step.stages.get_or_insert_with(Vec::new);
                        } else {
                            step.predicate.get_or_insert_with(Vec::new);
                        }
                        let predicate = self.process(take(&mut expr.rhs))?;
                        if let Some(sp) = predicate.seeking_parent.clone() {
                            for slot in sp {
                                if self.slots[slot].level == 1 {
                                    self.seek_parent(step, slot)?;
                                } else {
                                    self.slots[slot].level -= 1;
                                }
                            }
                            push_ancestry(step, &predicate);
                        }
                        let filter = RFilter { expr: predicate, position: expr.position };
                        if is_path {
                            step.stages.as_mut().unwrap().push(RStage::Filter(filter));
                        } else {
                            step.predicate.as_mut().unwrap().push(filter);
                        }
                        result
                    }
                    "{" => {
                        // group-by
                        let mut result = self.process(take(&mut expr.lhs))?;
                        if result.group.is_some() {
                            return Err(err("S0210", expr.position, None, None));
                        }
                        let mut pairs = Vec::with_capacity(expr.pairs.len());
                        for (k, v) in std::mem::take(&mut expr.pairs) {
                            let k = self.process(k)?;
                            let v = self.process(v)?;
                            pairs.push((k, v));
                        }
                        result.group = Some(RGroup { pairs, position: expr.position });
                        result
                    }
                    "^" => {
                        // order-by
                        let mut result = self.process(take(&mut expr.lhs))?;
                        if result.ty != Ty::Path {
                            result = Raw::path(vec![result]);
                        }
                        let mut sort = Raw::new(Ty::Sort, RVal::None, expr.position);
                        let mut terms = Vec::new();
                        for t in std::mem::take(&mut expr.terms) {
                            let expression = self.process(t.expression)?;
                            push_ancestry(&mut sort, &expression);
                            terms.push(RTerm { descending: t.descending, expression });
                        }
                        sort.terms = terms;
                        result.steps.push(sort);
                        self.resolve_ancestry(&mut result)?;
                        result
                    }
                    ":=" => {
                        let mut result = Raw::new(Ty::Bind, expr.value.clone(), expr.position);
                        let lhs = self.process(take(&mut expr.lhs))?;
                        let rhs = self.process(take(&mut expr.rhs))?;
                        push_ancestry(&mut result, &rhs);
                        result.lhs = lhs.boxed();
                        result.rhs = rhs.boxed();
                        result
                    }
                    "@" => {
                        let mut result = self.process(take(&mut expr.lhs))?;
                        let step: &mut Raw =
                            if result.ty == Ty::Path { result.steps.last_mut().unwrap() } else { &mut result };
                        // only predicates can have been applied at this point
                        if step.stages.is_some() || step.predicate.is_some() {
                            return Err(err("S0215", expr.position, None, None));
                        }
                        if step.ty == Ty::Sort {
                            return Err(err("S0216", expr.position, None, None));
                        }
                        if expr.keep_array {
                            step.keep_array = true;
                        }
                        let rhs = take(&mut expr.rhs);
                        step.focus = Some(rhs.value.as_str().unwrap_or("").to_string());
                        step.tuple = true;
                        result
                    }
                    "#" => {
                        let mut result = self.process(take(&mut expr.lhs))?;
                        if result.ty != Ty::Path {
                            result = Raw::path(vec![result]);
                            let step = &mut result.steps[0];
                            if let Some(p) = step.predicate.take() {
                                step.stages = Some(p.into_iter().map(RStage::Filter).collect());
                            }
                        }
                        let rhs = take(&mut expr.rhs);
                        let name = rhs.value.as_str().unwrap_or("").to_string();
                        let step = result.steps.last_mut().unwrap();
                        match &mut step.stages {
                            None => step.index = Some(name),
                            Some(st) => st.push(RStage::Index { name, position: expr.position }),
                        }
                        step.tuple = true;
                        result
                    }
                    "~>" => {
                        let mut result = Raw::new(Ty::Apply, expr.value.clone(), expr.position);
                        let lhs = self.process(take(&mut expr.lhs))?;
                        let rhs = self.process(take(&mut expr.rhs))?;
                        result.keep_array = lhs.keep_array || rhs.keep_array;
                        result.lhs = lhs.boxed();
                        result.rhs = rhs.boxed();
                        result
                    }
                    _ => {
                        let mut result = Raw::new(Ty::Binary, expr.value.clone(), expr.position);
                        let lhs = self.process(take(&mut expr.lhs))?;
                        let rhs = self.process(take(&mut expr.rhs))?;
                        push_ancestry(&mut result, &lhs);
                        push_ancestry(&mut result, &rhs);
                        result.lhs = lhs.boxed();
                        result.rhs = rhs.boxed();
                        result
                    }
                }
            }
            Ty::Unary => {
                let mut result = Raw::new(Ty::Unary, expr.value.clone(), expr.position);
                if expr.value.is_str("[") {
                    // array constructor - process each item
                    for item in std::mem::take(&mut expr.expressions) {
                        let value = self.process(item)?;
                        push_ancestry(&mut result, &value);
                        result.expressions.push(value);
                    }
                    result
                } else if expr.value.is_str("{") {
                    // object constructor - process each pair
                    for (k, v) in std::mem::take(&mut expr.pairs) {
                        let key = self.process(k)?;
                        push_ancestry(&mut result, &key);
                        let value = self.process(v)?;
                        push_ancestry(&mut result, &value);
                        result.pairs.push((key, value));
                    }
                    result
                } else {
                    // all other unary expressions - just process the expression
                    let inner = self.process(take(&mut expr.expression))?;
                    if expr.value.is_str("-") && inner.ty == Ty::Number {
                        // unary minus on a number: pre-process
                        let mut n = inner;
                        if let RVal::Num(v) = n.value {
                            n.value = RVal::Num(-v);
                        }
                        n
                    } else {
                        push_ancestry(&mut result, &inner);
                        result.expression = inner.boxed();
                        result
                    }
                }
            }
            Ty::Function | Ty::Partial => {
                let mut result = Raw::new(expr.ty, expr.value.clone(), expr.position);
                for arg in std::mem::take(&mut expr.arguments) {
                    let a = self.process(arg)?;
                    push_ancestry(&mut result, &a);
                    result.arguments.push(a);
                }
                result.procedure = self.process(take(&mut expr.procedure))?.boxed();
                result
            }
            Ty::Lambda => {
                let mut result = Raw::new(Ty::Lambda, RVal::None, expr.position);
                result.arguments = std::mem::take(&mut expr.arguments);
                result.signature = expr.signature.take();
                let body = self.process(take(&mut expr.body))?;
                result.body = tail_call_optimize(body).boxed();
                result
            }
            Ty::Condition => {
                let mut result = Raw::new(Ty::Condition, RVal::None, expr.position);
                let c = self.process(take(&mut expr.condition))?;
                push_ancestry(&mut result, &c);
                result.condition = c.boxed();
                let t = self.process(take(&mut expr.then))?;
                push_ancestry(&mut result, &t);
                result.then = t.boxed();
                if let Some(e) = expr.else_.take() {
                    let e = self.process(*e)?;
                    push_ancestry(&mut result, &e);
                    result.else_ = e.boxed();
                }
                result
            }
            Ty::Transform => {
                let mut result = Raw::new(Ty::Transform, RVal::None, expr.position);
                result.pattern = self.process(take(&mut expr.pattern))?.boxed();
                result.update = self.process(take(&mut expr.update))?.boxed();
                if let Some(d) = expr.delete.take() {
                    result.delete = self.process(*d)?.boxed();
                }
                result
            }
            Ty::Block => {
                let mut result = Raw::new(Ty::Block, RVal::None, expr.position);
                for item in std::mem::take(&mut expr.expressions) {
                    let part = self.process(item)?;
                    push_ancestry(&mut result, &part);
                    if part.consarray || (part.ty == Ty::Path && part.steps[0].consarray) {
                        result.consarray = true;
                    }
                    result.expressions.push(part);
                }
                result
            }
            Ty::Name => {
                let ka = expr.keep_array;
                let mut result = Raw::path(vec![expr]);
                if ka {
                    result.keep_singleton_array = true;
                }
                result
            }
            Ty::Parent => {
                let id = self.slots.len();
                self.slots.push(Slot { label: format!("!{}", self.ancestor_label), level: 1 });
                self.ancestor_label += 1;
                let mut result = Raw::new(Ty::Parent, expr.value.clone(), expr.position);
                result.slot = Some(id);
                result
            }
            Ty::String | Ty::Number | Ty::Value | Ty::Wildcard | Ty::Descendant | Ty::Variable | Ty::Regex => expr,
            Ty::Operator => {
                // the tokens 'and', 'or' and 'in' might have been used as a name rather than an operator
                if expr.value.is_str("and") || expr.value.is_str("or") || expr.value.is_str("in") {
                    expr.ty = Ty::Name;
                    self.process(expr)?
                } else if expr.value.is_str("?") {
                    // partial application placeholder
                    expr
                } else {
                    return Err(err("S0201", expr.position, Some(expr.value.to_arg()), None));
                }
            }
            _ => {
                let code = if expr.id == "(end)" { "S0207" } else { "S0206" };
                return Err(err(code, expr.position, Some(expr.value.to_arg()), None));
            }
        };
        if keep_array {
            result.keep_array = true;
        }
        Ok(result)
    }
}

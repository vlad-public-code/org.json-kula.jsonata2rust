//! Parser: a faithful port of jsonata 2.x `parser.js` (Pratt / top-down operator precedence
//! parser plus the `processAST` post-processing stage).
//!
//! `parse(src)` returns the same logical tree as the reference parser and fails with the same
//! error codes, positions and tokens (non-recovering mode). The pipeline is
//!
//! 1. [`crate::lexer`] tokens, pulled one at a time (the parser tells the lexer whether a `/`
//!    may start a regex),
//! 2. Pratt parsing into a dynamic, JS-object-shaped `raw::Raw` tree,
//! 3. `process` (this module's port of `processAST`): path flattening, predicate/group/sort
//!    attachment, tuple/focus/index flags, `%` ancestry resolution, tail-call thunks,
//! 4. conversion into the typed [`crate::ast`] tree.
//!
//! Deviations from the JS parser are listed in `docs/frontend.md` (no `recover` mode, regex
//! patterns are not validated, nodes the JS creates without a position get one).
mod convert;
mod process;
mod raw;
pub mod signature;

use crate::ast::{Ast, Slot};
use crate::error::{Arg, JsonataError, Result};
use crate::lexer::{Lexer, TokenKind};
use raw::*;

/// Parses a JSONata expression.
pub fn parse(src: &str) -> Result<Ast> {
    let mut p = Parser::new(src);
    let root = p.parse_program()?;
    convert::finish(root, p.slots)
}

pub(crate) fn err(code: &str, position: usize, token: Option<Arg>, value: Option<Arg>) -> Box<JsonataError> {
    let mut args: Vec<(&str, Arg)> = Vec::new();
    if let Some(t) = token {
        args.push(("token", t));
    }
    if let Some(v) = value {
        args.push(("value", v));
    }
    Box::new(JsonataError::with_args(code, position, &args))
}

/// Maps an operator token text to the symbol id of the Pratt symbol table (`None` when the
/// reference has no symbol for it, e.g. `!` and `~`: error S0204).
fn sym_id(op: &str) -> Option<&'static str> {
    Some(match op {
        ":" => ":",
        ";" => ";",
        "," => ",",
        ")" => ")",
        "]" => "]",
        "}" => "}",
        ".." => "..",
        "." => ".",
        "+" => "+",
        "-" => "-",
        "*" => "*",
        "/" => "/",
        "%" => "%",
        "=" => "=",
        "<" => "<",
        ">" => ">",
        "!=" => "!=",
        "<=" => "<=",
        ">=" => ">=",
        "&" => "&",
        "and" => "and",
        "or" => "or",
        "in" => "in",
        "~>" => "~>",
        "??" => "??",
        "**" => "**",
        "(" => "(",
        "[" => "[",
        "^" => "^",
        "{" => "{",
        ":=" => ":=",
        "@" => "@",
        "#" => "#",
        "?" => "?",
        "?:" => "?:",
        "|" => "|",
        _ => return None,
    })
}

/// Left binding power of a symbol (JS `symbol.lbp`).
fn lbp(id: &str) -> u32 {
    match id {
        "." => 75,
        "[" | "(" | "@" | "#" => 80,
        "{" => 70,
        "?" => 20,
        "+" | "-" | "&" => 50,
        "*" | "/" | "%" => 60,
        "=" | "<" | ">" | "!=" | "<=" | ">=" | "~>" | "?:" | "??" | "in" | "^" => 40,
        "and" => 30,
        "or" => 25,
        ":=" => 10,
        _ => 0,
    }
}

pub(crate) struct Parser {
    lexer: Lexer,
    node: Raw,
    source_len: usize,
    pub(crate) slots: Vec<Slot>,
    pub(crate) ancestor_label: usize,
    depth: usize,
}

/// Deepest nesting of sub-expressions the parser accepts (`S0218`). The later phases recurse on the
/// same tree, so this also bounds their native stack use; the stack check covers small threads.
pub const MAX_NESTING: usize = 400;

impl Parser {
    fn new(src: &str) -> Parser {
        let lexer = Lexer::new(src);
        let source_len = lexer.len();
        Parser { lexer, node: Raw::default(), source_len, slots: Vec::new(), ancestor_label: 0, depth: 0 }
    }

    fn end_node(&self) -> Raw {
        let mut n = Raw::new(Ty::None, RVal::Str("(end)".to_string()), self.source_len);
        n.id = "(end)";
        n
    }

    fn parse_program(&mut self) -> Result<Raw> {
        self.advance(None, false)?;
        let expr = self.expression(0)?;
        if self.node.id != "(end)" {
            return Err(err("S0201", self.node.position, Some(self.node.value.to_arg()), None));
        }
        let expr = self.process(expr)?;
        if expr.ty == Ty::Parent || expr.seeking_parent.is_some() {
            // error - trying to derive ancestor at top level
            return Err(err("S0217", expr.position, Some(Arg::Str(expr.ty.as_str().to_string())), None));
        }
        Ok(expr)
    }

    /// JS `advance(id, infix)`.
    fn advance(&mut self, id: Option<&str>, infix: bool) -> Result<()> {
        if let Some(id) = id {
            if self.node.id != id {
                let code = if self.node.id == "(end)" { "S0203" } else { "S0202" };
                return Err(err(
                    code,
                    self.node.position,
                    Some(self.node.value.to_arg()),
                    Some(Arg::Str(id.to_string())),
                ));
            }
        }
        let tok = match self.lexer.next(infix)? {
            None => {
                self.node = self.end_node();
                return Ok(());
            }
            Some(t) => t,
        };
        let value = RVal::from_token(&tok.value);
        let (idv, ty) = match tok.kind {
            TokenKind::Name | TokenKind::Variable => ("(name)", ty_of_token(tok.kind)),
            TokenKind::Operator => {
                let text = value.as_str().unwrap_or("");
                match sym_id(text) {
                    Some(id) => (id, Ty::Operator),
                    None => return Err(err("S0204", tok.position, Some(value.to_arg()), None)),
                }
            }
            TokenKind::String | TokenKind::Number | TokenKind::Value => ("(literal)", ty_of_token(tok.kind)),
            TokenKind::Regex => ("(regex)", Ty::Regex),
        };
        let mut n = Raw::new(ty, value, tok.position);
        n.id = idv;
        self.node = n;
        Ok(())
    }

    /// Pratt's algorithm.
    fn expression(&mut self, rbp: u32) -> Result<Raw> {
        if self.depth >= MAX_NESTING || crate::runtime::stack::exhausted() {
            return Err(err("S0218", self.node.position, None, None));
        }
        let saved = self.depth;
        self.depth += 1;
        let r = self.expression_inner(rbp);
        self.depth = saved;
        r
    }

    fn expression_inner(&mut self, rbp: u32) -> Result<Raw> {
        let mut t = std::mem::take(&mut self.node);
        self.advance(None, true)?;
        let mut left = self.nud(t)?;
        while rbp < lbp(self.node.id) {
            // each operator applied to `left` makes the tree one level deeper (`a+b+c` is left-deep)
            self.depth += 1;
            if self.depth >= MAX_NESTING {
                return Err(err("S0218", self.node.position, None, None));
            }
            t = std::mem::take(&mut self.node);
            self.advance(None, false)?;
            left = self.led(t, left)?;
        }
        Ok(left)
    }

    fn nud(&mut self, mut t: Raw) -> Result<Raw> {
        match t.id {
            "(end)" | "(name)" | "(literal)" | "(regex)" | "and" | "or" | "in" => Ok(t),
            "-" => {
                t.expression = self.expression(70)?.boxed();
                t.ty = Ty::Unary;
                Ok(t)
            }
            "*" => {
                t.ty = Ty::Wildcard;
                Ok(t)
            }
            "**" => {
                t.ty = Ty::Descendant;
                Ok(t)
            }
            "%" => {
                t.ty = Ty::Parent;
                Ok(t)
            }
            "(" => {
                // parenthesis - block expression
                let mut expressions = Vec::new();
                while self.node.id != ")" {
                    expressions.push(self.expression(0)?);
                    if self.node.id != ";" {
                        break;
                    }
                    self.advance(Some(";"), false)?;
                }
                self.advance(Some(")"), true)?;
                t.ty = Ty::Block;
                t.expressions = expressions;
                Ok(t)
            }
            "[" => {
                // array constructor
                let mut a = Vec::new();
                if self.node.id != "]" {
                    loop {
                        let mut item = self.expression(0)?;
                        if self.node.id == ".." {
                            // range operator
                            let mut range = Raw::new(Ty::Binary, RVal::Str("..".to_string()), self.node.position);
                            range.lhs = item.boxed();
                            self.advance(Some(".."), false)?;
                            range.rhs = self.expression(0)?.boxed();
                            item = range;
                        }
                        a.push(item);
                        if self.node.id != "," {
                            break;
                        }
                        self.advance(Some(","), false)?;
                    }
                }
                self.advance(Some("]"), true)?;
                t.expressions = a;
                t.ty = Ty::Unary;
                Ok(t)
            }
            "{" => self.object_parser(t, None),
            "|" => {
                // object transformer
                t.ty = Ty::Transform;
                t.pattern = self.expression(0)?.boxed();
                self.advance(Some("|"), false)?;
                t.update = self.expression(0)?.boxed();
                if self.node.id == "," {
                    self.advance(Some(","), false)?;
                    t.delete = self.expression(0)?.boxed();
                }
                self.advance(Some("|"), false)?;
                Ok(t)
            }
            _ => {
                // symbol has been invoked as a unary operator
                Err(err("S0211", t.position, Some(t.value.to_arg()), None))
            }
        }
    }

    fn object_parser(&mut self, mut t: Raw, left: Option<Raw>) -> Result<Raw> {
        let mut a = Vec::new();
        if self.node.id != "}" {
            loop {
                let n = self.expression(0)?;
                self.advance(Some(":"), false)?;
                let v = self.expression(0)?;
                a.push((n, v));
                if self.node.id != "," {
                    break;
                }
                self.advance(Some(","), false)?;
            }
        }
        self.advance(Some("}"), true)?;
        t.pairs = a;
        match left {
            None => t.ty = Ty::Unary, // NUD - unary prefix form
            Some(l) => {
                t.lhs = l.boxed(); // LED - binary infix form
                t.ty = Ty::Binary;
            }
        }
        Ok(t)
    }

    fn led(&mut self, mut t: Raw, left: Raw) -> Result<Raw> {
        match t.id {
            "." | "+" | "-" | "*" | "/" | "%" | "=" | "<" | ">" | "!=" | "<=" | ">=" | "&" | "and" | "or" | "in"
            | "~>" => {
                let bp = lbp(t.id);
                t.lhs = left.boxed();
                t.rhs = self.expression(bp)?.boxed();
                t.ty = Ty::Binary;
                Ok(t)
            }
            "??" => {
                // coalescing operator: `l ?? r` is `$exists(l) ? l : r`
                t.ty = Ty::Condition;
                let mut proc = Raw::new(Ty::Variable, RVal::Str("exists".to_string()), t.position);
                proc.id = "(name)";
                let mut cond = Raw::new(Ty::Function, RVal::Str("(".to_string()), t.position);
                cond.procedure = proc.boxed();
                cond.arguments = vec![left.clone()];
                t.condition = cond.boxed();
                t.then = left.boxed();
                t.else_ = self.expression(0)?.boxed();
                Ok(t)
            }
            "(" => self.function_led(t, left),
            "[" => {
                // filter - predicate or array index
                if self.node.id == "]" {
                    // empty predicate means maintain singleton arrays in the output
                    let mut left = left;
                    {
                        let mut step = &mut left;
                        while step.ty == Ty::Binary && step.value.is_str("[") {
                            step = step.lhs.as_mut().expect("binary without lhs");
                        }
                        step.keep_array = true;
                    }
                    self.advance(Some("]"), false)?;
                    Ok(left)
                } else {
                    t.lhs = left.boxed();
                    t.rhs = self.expression(0)?.boxed();
                    t.ty = Ty::Binary;
                    self.advance(Some("]"), true)?;
                    Ok(t)
                }
            }
            "^" => {
                // order-by
                self.advance(Some("("), false)?;
                let mut terms = Vec::new();
                loop {
                    let mut descending = false;
                    if self.node.id == "<" {
                        self.advance(Some("<"), false)?; // ascending sort
                    } else if self.node.id == ">" {
                        descending = true; // descending sort
                        self.advance(Some(">"), false)?;
                    }
                    let expression = self.expression(0)?;
                    terms.push(RTerm { descending, expression });
                    if self.node.id != "," {
                        break;
                    }
                    self.advance(Some(","), false)?;
                }
                self.advance(Some(")"), false)?;
                t.lhs = left.boxed();
                t.terms = terms;
                t.ty = Ty::Binary;
                Ok(t)
            }
            "{" => self.object_parser(t, Some(left)),
            ":=" => {
                // bind variable (right associative)
                if left.ty != Ty::Variable {
                    return Err(err("S0212", left.position, Some(left.value.to_arg()), None));
                }
                t.lhs = left.boxed();
                t.rhs = self.expression(10 - 1)?.boxed();
                t.ty = Ty::Binary;
                Ok(t)
            }
            "@" | "#" => {
                // focus variable bind / index (position) variable bind
                t.lhs = left.boxed();
                let rhs = self.expression(80)?;
                if rhs.ty != Ty::Variable {
                    return Err(err("S0214", rhs.position, Some(Arg::Str(t.id.to_string())), None));
                }
                t.rhs = rhs.boxed();
                t.ty = Ty::Binary;
                Ok(t)
            }
            "?" => {
                // if/then/else ternary operator
                t.ty = Ty::Condition;
                t.condition = left.boxed();
                t.then = self.expression(0)?.boxed();
                if self.node.id == ":" {
                    self.advance(Some(":"), false)?;
                    t.else_ = self.expression(0)?.boxed();
                }
                Ok(t)
            }
            "?:" => {
                // elvis/default operator; condition and then must be independent nodes
                t.ty = Ty::Condition;
                t.condition = left.clone().boxed();
                t.then = left.boxed();
                t.else_ = self.expression(0)?.boxed();
                Ok(t)
            }
            _ => Err(err("S0201", t.position, Some(t.value.to_arg()), None)),
        }
    }

    /// `(` as an infix operator: function call, partial application or lambda definition.
    fn function_led(&mut self, mut t: Raw, left: Raw) -> Result<Raw> {
        t.ty = Ty::Function;
        t.arguments = Vec::new();
        if self.node.id != ")" {
            loop {
                if self.node.ty == Ty::Operator && self.node.id == "?" {
                    // partial function application
                    t.ty = Ty::Partial;
                    t.arguments.push(self.node.clone());
                    self.advance(Some("?"), false)?;
                } else {
                    let e = self.expression(0)?;
                    t.arguments.push(e);
                }
                if self.node.id != "," {
                    break;
                }
                self.advance(Some(","), false)?;
            }
        }
        self.advance(Some(")"), true)?;
        // if the name of the function is 'function' or λ, then this is a function definition
        if left.ty == Ty::Name && (left.value.is_str("function") || left.value.is_str("\u{3BB}")) {
            // all of the args must be variable tokens
            for (index, arg) in t.arguments.iter().enumerate() {
                if arg.ty != Ty::Variable {
                    return Err(err(
                        "S0208",
                        arg.position,
                        Some(arg.value.to_arg()),
                        Some(Arg::Num((index + 1) as f64)),
                    ));
                }
            }
            t.ty = Ty::Lambda;
            // is the next token a '<' - if so, parse the function signature
            if self.node.id == "<" {
                let sig_pos = self.node.position;
                let mut depth = 1;
                let mut sig = String::from("<");
                while depth > 0 && self.node.id != "{" && self.node.id != "(end)" {
                    self.advance(None, false)?;
                    if self.node.id == ">" {
                        depth -= 1;
                    } else if self.node.id == "<" {
                        depth += 1;
                    }
                    match &self.node.value {
                        RVal::Str(s) => sig.push_str(s),
                        RVal::Num(n) => sig.push_str(&Arg::Num(*n).plain()),
                        RVal::Bool(b) => sig.push_str(&b.to_string()),
                        RVal::Null => sig.push_str("null"),
                        _ => {}
                    }
                }
                self.advance(Some(">"), false)?;
                if let Err(e) = signature::validate(&sig) {
                    return Err(err(e.code, sig_pos + e.offset, None, e.value.map(Arg::Str)));
                }
                t.signature = Some(sig);
            }
            // parse the function body
            self.advance(Some("{"), false)?;
            t.body = self.expression(0)?.boxed();
            self.advance(Some("}"), false)?;
        } else {
            t.procedure = left.boxed();
        }
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sx(src: &str) -> String {
        parse(src).unwrap_or_else(|e| panic!("{}: {}", src, e)).to_sexpr()
    }
    fn code(src: &str) -> String {
        parse(src).unwrap_err().code.clone()
    }

    #[test]
    fn paths_flatten() {
        assert_eq!(sx("a.b.c"), r#"(path (name "a") (name "b") (name "c"))"#);
        assert_eq!(sx("a"), r#"(path (name "a"))"#);
        assert_eq!(sx("a.\"b c\""), r#"(path (name "a") (name "b c"))"#);
        assert_eq!(sx("a.b[]"), r#"(path (name "a") (name "b" :keep-array) :keep-singleton)"#);
    }

    #[test]
    fn predicates_and_groups() {
        assert_eq!(
            sx("a[b = 1].c"),
            r#"(path (name "a" :stages ((filter (= (path (name "b")) (num 1))))) (name "c"))"#
        );
        assert_eq!(sx("$x[0]"), r#"(var "x" :predicate ((filter (num 0))))"#);
        assert_eq!(sx("a{b: c}"), r#"(path (name "a") :group (((path (name "b")) (path (name "c")))))"#);
    }

    #[test]
    fn operators() {
        assert_eq!(sx("1 + 2 * 3"), "(+ (num 1) (* (num 2) (num 3)))");
        assert_eq!(sx("-5"), "(num -5)");
        assert_eq!(sx("-a"), r#"(neg (path (name "a")))"#);
        assert_eq!(sx("$x := 1"), r#"(bind (var "x") (num 1))"#);
        assert_eq!(sx("a ~> $f()"), r#"(apply (path (name "a")) (call (var "f")))"#);
        assert_eq!(sx("[1..3]"), "(array (.. (num 1) (num 3)))");
        assert_eq!(sx("and"), r#"(path (name "and"))"#);
    }

    #[test]
    fn lambdas_and_thunks() {
        assert_eq!(
            sx("function($n){ $n < 2 ? 1 : $f($n - 1) }"),
            r#"(lambda ("n") (if (< (var "n") (num 2)) (num 1) (thunk () (call (var "f") (- (var "n") (num 1))))))"#
        );
        assert_eq!(sx("function($a)<n:n>{$a}"), r#"(lambda ("a") "<n:n>" (var "a"))"#);
    }

    #[test]
    fn focus_index_sort_parent() {
        assert_eq!(sx("a@$x.b#$i"), r#"(path (name "a" :tuple :focus "x") (name "b" :tuple :index "i"))"#);
        assert_eq!(sx("a^(>b, c)"), r#"(path (name "a") (sort (desc (path (name "b"))) (asc (path (name "c")))))"#);
        let s = sx("a.b.%.c");
        assert!(s.contains(":ancestor"), "{}", s);
    }

    #[test]
    fn errors() {
        assert_eq!(code("1 +"), "S0207");
        assert_eq!(code(""), "S0207");
        assert_eq!(code("(1"), "S0203");
        assert_eq!(code("(1 2)"), "S0202");
        assert_eq!(code("1 2"), "S0201");
        assert_eq!(code("a !"), "S0204");
        assert_eq!(code(")"), "S0211");
        assert_eq!(code("1 := 2"), "S0212");
        assert_eq!(code("a.1"), "S0213");
        assert_eq!(code("%"), "S0217");
        assert_eq!(code("function(a){a}"), "S0208");
        assert_eq!(code("a{b:c}{d:e}"), "S0210");
        assert_eq!(code("/a"), "S0302");
        assert_eq!(code("//"), "S0301");
    }
}

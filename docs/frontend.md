# Front end: lexer, parser, AST, optimizer

Modules: `src/lexer`, `src/parser`, `src/ast`, `src/optimizer`, plus the error catalogue in
`src/error.rs`. The parser is a line-by-line port of jsonata 2.2.x `parser.js` including
`processAST`; the AST is the typed form of the *post-processed* JS tree.

```rust
let ast = jsonata2rust::__private::parse("a.b[c > 1].d")?;   // hidden, unstable facade for tests and tools
let ast = ast.optimize();   // optional, semantics preserving
println!("{}", ast.to_sexpr());
```

## Public API

(Crate-private since 2026-12-19: the items below are internal; outside the crate only the `__private` facade above is reachable.)

| Item | Purpose |
|---|---|
| `parser::parse(&str) -> Result<Ast>` | parse; error codes/positions/tokens identical to jsonata |
| `parser::signature::validate(&str)` | syntax check of `<s-:s>` signatures (S0401/S0402) |
| `lexer::Lexer`, `Token`, `TokenKind`, `TokenValue` | tokenizer (UTF-16 offsets, jsonata's end-of-token positions) |
| `optimizer::{optimize, optimize_node}` | rewrites listed below |
| `ast::*` | tree types (below) |
| `Node::for_each_child[_mut]`, `walk`, `walk_mut`, `count`, `ast::visit::{Visitor, walk_children}` | traversal |
| `Node::to_sexpr`, `Ast::to_sexpr`, `Display` | S-expression dump |
| `error::{JsonataError::new/with_args/custom, Arg, render_template, message_template, ERROR_CATALOGUE}` | errors |

## AST reference

`Ast { root: Node, slots: Vec<Slot> }`, `Node { position, kind: Kind, ann: Annotations }`.
`position` is a UTF-16 offset **just after** the originating token (jsonata convention). Nodes the
reference builds without a position (paths) use the position of their first step.

### `Kind`

| Variant | Source | Notes |
|---|---|---|
| `Str(String)`, `Num(f64)`, `Bool`, `Null` | literals | `-5` is folded to `Num(-5)` by the parser |
| `Regex(RegexLit{pattern, flags})` | `/p/im` | flags only `i`,`m`; JS always adds `g` (implied) |
| `Variable(String)` | `$x` | `""` = `$`, `"$"` = `$$` |
| `Name(String)` | field name | only as a path step (a bare `a` is `Path[Name a]`); string-literal steps become `Name` |
| `Wildcard`, `Descendant` | `*`, `**` | step or standalone |
| `Parent(SlotId)` | `%` | resolved through `ancestor` annotations |
| `Placeholder` | `?` in `f(?, 1)` | only inside `Partial` |
| `Path(Path{steps, keep_singleton_array})` | `a.b.c`, `a[0]`, `a^(x)`, `a@$v` | always flat |
| `Sort(Sort{terms})` | `^(<a, >b)` | only as a path step |
| `Binary(Binary{op,lhs,rhs})` | `+ - * / % = != < <= > >= & and or in ..` | |
| `Bind` / `Apply` | `$x := e` / `a ~> f` | `Bind.lhs` is always a `Variable` |
| `Negate(Box<Node>)` | `-e` | unary minus of a non-literal |
| `Array(Vec<Node>)` / `Object(Vec<(Node,Node)>)` | `[...]` / `{k: v}` | range `1..3` is `Binary{Range}` inside `Array` |
| `Condition{condition, then, else_}` | `c ? a : b`, `a ?: b`, `a ?? b` | `?:` and `??` are desugared (condition is an independent clone of `a`; `??` uses `$exists(a)`) |
| `Function(Call)` / `Partial(Call)` | `f(args)` / `f(?, x)` | |
| `Lambda{params, signature, body, thunk}` | `function($a)<n:n>{...}`, `λ` | `signature` is text incl. `<>`, validated; `thunk` lambdas wrap tail calls |
| `Block(Vec<Node>)` | `(a; b)` | |
| `Transform{pattern, update, delete}` | `\| p \| u [, d] \|` | |

### `Annotations` (on every node; default = absent)

`keep_array` (`[]`), `tuple`, `focus` (`@$v`), `index` (`#$i` with no stage), `consarray`
(array constructor used as first/last path step), `ancestor: Option<SlotId>`,
`seeking_parent: Vec<SlotId>`, `predicate: Vec<Filter>` (filters on a non-step node, e.g.
`$x[0]`), `stages: Vec<Stage>` (`Filter` or `Index{name}` on a path step), `group: Option<Group>`
(`{...}` after a step/path).

`%` resolution: `Ast.slots[i] = {label: "!n", level}`. A `Parent(slot)` node requests an ancestor;
the step that provides it carries `ancestor == Some(slot)` and `tuple`; at run time the tuple key
`slots[slot].label` holds the value. `level` is 0 for every resolved slot. A tree whose root is
`Parent` or has unresolved `seeking_parent` is rejected with `S0217`.

### Traversal and dump

`for_each_child` order: variant children, `predicate` filters, `stages` filters, group pairs.
S-expression example:

```
a.b[c = 1]  =>  (path (name "a") (name "b" :stages ((filter (= (path (name "c")) (num 1))))))
```
`Ast::to_sexpr` appends ` :slots (("!0" 0) ...)` when slots exist. Numbers print as integers below
1e15, else `{:e}` (`2.5e0`).

## Error catalogue

`error::ERROR_CATALOGUE` holds all 100 jsonata 2.2.x codes plus the codes of this crate (`S0218` expression nested too deeply, `D1014` arena limit, `D1015` string result too large, `D1016` Roman numeral too large, `D1017` picture string too long, `D1040` document from another engine, `S0219` expression source too long; `D3120` is reused for an `$eval` source over the size cap and `D1011` for `$eval` nesting) with message templates
(`S01xx` lexer, `S02xx` parser, `S03xx` regex literal, `S04xx` signature syntax, `S0500`,
`T04xx` signature validation, `T1xxx/T2xxx` type, `D1xxx/D2xxx/D3xxx` dynamic), plus `U1001`
(`U1001_STACK`, `U1001_TIMEOUT`). Templates use `{{x}}` = `JSON.stringify(x)` and `{{{x}}}` = raw.

* `JsonataError::new(code, position, token: Option<&str>, value: Option<&str>)` fills `message`
  (strings render quoted, as in jsonata).
* `JsonataError::with_args(code, position, &[("token", ..), ("value", 2usize.into()), ("index", ..)])`
  for numbers or other placeholders (`value2`, `exp`, `type`, `functionName`, `message`).
* `JsonataError::custom(code, pos, msg)` for `$error`/`$assert` (`D3137`, `D3141`).
* `.boxed()` / `.into()` to get `Box<JsonataError>` for `error::Result`.

Parse-time codes produced here: S0101-S0106, S0201-S0218 (S0218 is ours: nesting too deep), S0301, S0302, S0401, S0402.
S0301 is also the code of a regex literal that does not compile (raised by the closure compiler); its message then
names the cause instead of the catalogue text ("Regular expression is too large: its compiled program exceeds the
1 MiB size limit (...)" or "Regular expression failed to compile (...)", the underlying error cut to 200 bytes).

## Optimizer rewrites

Bottom-up, single pass, idempotent (checked over the whole suite). Never folds anything that can
raise a run-time error; never drops an operand of unknown type.

1. `-(number)` -> number.
2. `+ - *` of two number literals -> number, only if finite.
3. `/ %` of two number literals -> number, only if divisor != 0 and result finite.
4. `&` of two string literals -> string.
5. `= !=` of any two plain literals; `< <= > >=` of two numbers or two strings (UTF-16 order) -> boolean.
6. `and`/`or` of two literals -> boolean (`$boolean` semantics).
7. `falsy and X` -> `false`, `truthy or X` -> `true` (left literal only; the reference short-circuits).
8. literal-condition `?:` with a decided branch -> that branch (falsy without `else` kept).
9. `a.(b.c)` / `(a.b).c`: a one-expression block holding a path of plain name/wildcard steps
   (filters allowed) inside a non-tuple path is spliced into the outer path.

Deliberately not done: `x + 0`, `x * 1`, `x & ""`, `X and false`, double negation, unwrapping other
blocks, number-to-string folding, anything involving `%`/ancestor slots.

## Deviations from jsonata `parser.js`

* No `recover` mode (the first error aborts, as with the default `jsonata()` options).
* Regex literal text is not validated at parse time (the JS lexer calls `new RegExp`, which can
  throw an un-coded `SyntaxError`); flags are stored without the implicit `g`.
* `seeking_parent` lists are per node. The JS code aliases one array between a node and its parent,
  so child lists grow when the parent merges more slots; the lists are never read after parsing.
  The differential test strips them from both sides.
* Nodes created without a `position` in JS (paths, the synthesised `$exists(...)` of `??`) get one.
* `??`/`?:` clone via a Rust deep clone (JS uses `JSON.parse(JSON.stringify())`, which would turn a
  regex literal into `{}`).
* Lone surrogate `\uD800` escapes in string literals decode to U+FFFD (Rust strings cannot hold
  them).

## Verification

* `tests/frontend_suite.rs::official_suite_front_end`: all 1,686 cases of the official suite parse
  (suite: `$JSONATA_TEST_SUITE`, else `tests/test-suite`, else the reference checkout); the 41 cases
  expecting `S0xxx` fail with exactly that code (and token where given); optimizer idempotent on all.
* `matches_reference_parser`: differential test against `tests/frontend_golden.jsonl`, the AST
  S-expression (or error code/position/token) produced by the real `parser.js` for 1,673
  expressions (suite + edge cases). Regenerate with
  `node tests/tools/ast_dump.js <jsonata checkout> > tests/frontend_golden.jsonl`.
* `truncated_expressions_never_panic`, plus unit tests in each module.

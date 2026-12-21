// Generates tests/frontend_golden.jsonl: for every expression of the official suite (plus a few
// extra edge cases) the AST produced by the *reference* jsonata parser (src/parser.js), printed
// in the same S-expression format as `Ast::to_sexpr` (src/ast/sexpr.rs), or the error it throws.
//
// usage: node tests/tools/ast_dump.js [path to jsonata checkout] [suite dir] > tests/frontend_golden.jsonl
// (checkout default: $JSONATA_JS_DIR, else ../../js/jsonata relative to this repository)
'use strict';
const fs = require('fs');
const path = require('path');
const jsonataDir = path.resolve(
  process.argv[2] || process.env.JSONATA_JS_DIR || path.join(__dirname, '..', '..', '..', '..', 'js', 'jsonata'),
);
const suiteDir = path.resolve(process.argv[3] || path.join(jsonataDir, 'test', 'test-suite'));
const parser = require(path.join(jsonataDir, 'src', 'parser.js'));

const q = (s) => JSON.stringify(s);
const num = (n) => (Number.isInteger(n) && Math.abs(n) < 1e15 ? String(n) : n.toExponential().replace("e+", "e"));

function ann(n) {
    let o = '';
    if (n.keepArray) o += ' :keep-array';
    if (n.tuple) o += ' :tuple';
    if (typeof n.focus !== 'undefined') o += ' :focus ' + q(n.focus);
    if (typeof n.index !== 'undefined') o += ' :index ' + q(n.index);
    if (n.consarray) o += ' :consarray';
    if (typeof n.ancestor !== 'undefined') o += ' :ancestor #' + n.ancestor.index;
    if (n.seekingParent && n.seekingParent.length) o += ' :seeking-parent [' + n.seekingParent.map((s) => s.index).join(', ') + ']';
    const filt = (f) => '(filter ' + sx(f.expr) + ')';
    if (n.predicate && n.predicate.length) o += ' :predicate (' + n.predicate.map(filt).join(' ') + ')';
    if (n.stages && n.stages.length)
        o += ' :stages (' + n.stages.map((s) => (s.type === 'filter' ? filt(s) : '(index ' + q(s.value) + ')')).join(' ') + ')';
    if (n.group) o += ' :group (' + n.group.lhs.map((p) => '(' + sx(p[0]) + ' ' + sx(p[1]) + ')').join(' ') + ')';
    return o;
}

const slots = new Map();
function sx(n) {
    let s;
    switch (n.type) {
        case 'string': s = 'str ' + q(n.value); break;
        case 'number': s = 'num ' + num(n.value); break;
        case 'value': s = n.value === null ? 'null' : 'bool ' + n.value; break;
        case 'regex': s = 'regex ' + q(n.value.source) + ' ' + q(n.value.flags.replace('g', '')); break;
        case 'variable': s = 'var ' + q(n.value); break;
        case 'name': s = 'name ' + q(n.value); break;
        case 'wildcard': s = '*'; break;
        case 'descendant': s = '**'; break;
        case 'parent': slots.set(n.slot.index, n.slot); s = 'parent #' + n.slot.index; break;
        case 'operator': s = '?'; break;
        case 'path': s = 'path ' + n.steps.map(sx).join(' ') + (n.keepSingletonArray ? ' :keep-singleton' : ''); break;
        case 'sort': s = 'sort' + n.terms.map((t) => (t.descending ? ' (desc ' : ' (asc ') + sx(t.expression) + ')').join(''); break;
        case 'binary': s = n.value + ' ' + sx(n.lhs) + ' ' + sx(n.rhs); break;
        case 'bind': s = 'bind ' + sx(n.lhs) + ' ' + sx(n.rhs); break;
        case 'apply': s = 'apply ' + sx(n.lhs) + ' ' + sx(n.rhs); break;
        case 'unary':
            if (n.value === '[') s = 'array' + (n.expressions.length ? ' ' : '') + n.expressions.map(sx).join(' ');
            else if (n.value === '{') s = 'object' + n.lhs.map((p) => ' (' + sx(p[0]) + ' ' + sx(p[1]) + ')').join('');
            else s = 'neg ' + sx(n.expression);
            break;
        case 'condition': s = 'if ' + sx(n.condition) + ' ' + sx(n.then) + (typeof n.else !== 'undefined' ? ' ' + sx(n.else) : ''); break;
        case 'function': s = 'call ' + sx(n.procedure) + n.arguments.map((a) => ' ' + sx(a)).join(''); break;
        case 'partial': s = 'partial ' + sx(n.procedure) + n.arguments.map((a) => ' ' + sx(a)).join(''); break;
        case 'lambda':
            s = (n.thunk ? 'thunk' : 'lambda') + ' (' + n.arguments.map((a) => q(a.value)).join(' ') + ')' +
                (n.signature ? ' ' + q(n.signature.definition) : '') + ' ' + sx(n.body);
            break;
        case 'block': s = 'block' + (n.expressions.length ? ' ' : '') + n.expressions.map(sx).join(' '); break;
        case 'transform': s = 'transform ' + sx(n.pattern) + ' ' + sx(n.update) + (n.delete ? ' ' + sx(n.delete) : ''); break;
        default: throw new Error('unknown node type ' + n.type);
    }
    return '(' + s + ann(n) + ')';
}

function dump(expr) {
    slots.clear();
    try {
        const ast = parser(expr);
        let s = sx(ast);
        if (slots.size) {
            s += ' :slots (' + [...slots.entries()].sort((a, b) => a[0] - b[0]).map(([i, sl]) => '(' + q(sl.label) + ' ' + sl.level + ')').join(' ') + ')';
        }
        return { expr, sexpr: s };
    } catch (e) {
        return { expr, error: { code: e.code, position: typeof e.position === 'number' ? e.position : null, token: typeof e.token === 'string' ? e.token : null } };
    }
}

const exprs = new Set();
for (const g of fs.readdirSync(path.join(suiteDir, 'groups'))) {
    const dir = path.join(suiteDir, 'groups', g);
    for (const f of fs.readdirSync(dir).filter((f) => f.endsWith('.json'))) {
        let spec = JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8'));
        if (!Array.isArray(spec)) spec = [spec];
        for (const c of spec) {
            if (c['expr-file']) exprs.add(fs.readFileSync(path.join(dir, c['expr-file']), 'utf8'));
            else if (typeof c.expr === 'string') exprs.add(c.expr);
        }
    }
}
const extra = [
    'a.b.%.c', 'a.b.%', 'a.%.%.c', 'a.b[%.c = 1].d', '$.%', 'a.(b.%).c', 'a.b^(%.x).c', 'a ?: b', 'a ?? b', '$f(?, 1)',
    'x[0][1]', 'x[0]{a:b}', 'x{a:b}[0]', 'a@$x#$i.b', 'a@$x@$y.b', '(a;b;)', '()', '[]', '{}', '[1,2][0]', '"a"[0]',
    'a.b[].c', 'a[][0]', '$x:=1;$y', '(/a/i)', '$match(x, /a\\/b[/]/i)', 'λ($x){$x}', 'function($x)<(sn)-:s>{$x}',
    '-(-3)', '- 3', '1..3', '[1..3, 5]', 'a.and.or.in', 'and and or', '$$.a', '$.a', 'a.`b c`.d', '* .a', '**.a', 'a.*.b',
    'a/*c*/ + b', "'it\\'s'", '"\\u00e9\\ud83d\\ude00"', 'a ~> b ~> c', 'a ~> $f(1)', '| a | {"b": 1}, ["c"] |',
    'function($f){ $f($f) }', '($a := function($n){ $n > 0 ? $a($n-1) : 0 }; $a(3))', 'a[b][c]', 'a.b@$l.c@$m[x]',
    'Account.Order.Product.{"o": %.OrderID}', 'x.(y.%.z)', 'f(1', 'a.(', 'a b', '1 +', '@', 'a@b', '$f(?:)', 'a{}', 'a{b:c,d:e}',
];
extra.forEach((e) => exprs.add(e));
const out = [...exprs].map((e) => JSON.stringify(dump(e)));
process.stdout.write(out.join('\n') + '\n');

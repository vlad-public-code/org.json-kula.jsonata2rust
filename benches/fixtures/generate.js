'use strict';
// Regenerates the derived fixture files (deterministic):
//   inputs/orders.json, inputs/items.json, inputs/numbers.json   (micro-benchmark inputs)
//   analytical_reduced.jsonata                                   (fixture reduced to what all three Rust crates support)
// Inputs shared with the Java/JS ports (`analytical.jsonata`, `inputs/analytical.json`) are copied, not generated.
// Usage: node generate.js
const fs = require('fs'), path = require('path');
const dir = __dirname;
function rng(seed) { return function () { seed |= 0; seed = (seed + 0x6D2B79F5) | 0; let t = Math.imul(seed ^ (seed >>> 15), 1 | seed); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }; }
const rand = rng(20261114);
const words = ['alpha', 'beta', 'gamma', 'delta', 'epsilon', 'zeta', 'eta', 'theta', 'iota', 'kappa', 'lambda', 'mu'];

// orders.json: same shape as jsonata2js test/bench.js (200 orders x 3 products)
const orders = { Account: { Order: Array.from({ length: 200 }, (_, i) => ({
  OrderID: `order${i}`,
  Product: Array.from({ length: 3 }, (_, j) => ({ ProductID: i * 3 + j, Price: (i + j) * 1.5, Quantity: j + 1 })),
})) } };

// items.json: 2,000 flat objects
const items = { items: Array.from({ length: 2000 }, (_, i) => ({
  id: i,
  name: 'item-' + i,
  category: 'c' + (i % 8),
  price: ((i * 37) % 400) / 2 + 1,
  qty: (i * 13) % 9 + 1,
  tags: [words[i % 12], words[(i * 7) % 12]],
  text: Array.from({ length: 12 }, () => words[Math.floor(rand() * 12)]).join(' '),
})) };

// numbers.json: 10,000 integers
const numbers = { n: Array.from({ length: 10000 }, (_, i) => i + 1) };

for (const [n, v] of [['orders', orders], ['items', items], ['numbers', numbers]])
  fs.writeFileSync(path.join(dir, 'inputs', n + '.json'), JSON.stringify(v));

// analytical_reduced.jsonata: `jsonata` 0.0.0 lacks $average, $round, $join, $distinct (and sort, regex,
// transform, parent, ...). Rewrite those few calls with equivalents it supports.
let src = fs.readFileSync(path.join(dir, 'analytical.jsonata'), 'utf8');
function args(s, start) { // s[start] is just after "name(" ; returns [argStrings, endIndexAfterClosingParen]
  let depth = 1, i = start, cur = '', out = [], q = null;
  for (; i < s.length; i++) {
    const c = s[i];
    if (q) { cur += c; if (c === q) q = null; continue; }
    if (c === '"' || c === "'") { q = c; cur += c; continue; }
    if (c === '(' || c === '[' || c === '{') depth++;
    if (c === ')' || c === ']' || c === '}') { depth--; if (depth === 0) { out.push(cur.trim()); return [out, i + 1]; } }
    if (c === ',' && depth === 1) { out.push(cur.trim()); cur = ''; continue; }
    cur += c;
  }
  throw new Error('unbalanced');
}
function rewrite(s) {
  for (;;) {
    const m = /\$(average|round|join|distinct)\(/.exec(s);
    if (!m) return s;
    const [a, end] = args(s, m.index + m[0].length);
    const x = a[0].replace(/\$(average|round|join|distinct)\(/g, (q) => q); // inner handled on the next loop pass
    let rep;
    if (m[1] === 'average') rep = `($sum(${x}) / $count(${x}))`;
    else if (m[1] === 'round') { const p = Math.pow(10, Number(a[1] || 0)); rep = p === 1 ? `$floor((${x}) + 0.5)` : `($floor((${x}) * ${p} + 0.5) / ${p})`; }
    else if (m[1] === 'join') rep = `(${x})`;
    else rep = `(${x})`;
    s = s.slice(0, m.index) + rep + s.slice(end);
  }
}
fs.writeFileSync(path.join(dir, 'analytical_reduced.jsonata'), rewrite(src));
console.log('ok');

// ---------------------------------------------------------------------------------------------
// cases.json: the single list of benchmark cases read by the Rust comparison bench and by the JS and
// Java port harnesses. `expr_file` is relative to this directory; `input` is a file in inputs/.
const C = (id, group, input, expr, desc) => ({ id, group, input, expr, desc });
const cases = [
  { id: 'family/analytical', group: 'fixture', input: 'analytical', expr_file: 'analytical.jsonata',
    desc: 'The shared analytical fixture of the Java and JS ports (~200 sub-expressions, small company dataset).' },
  { id: 'family/analytical-reduced', group: 'reduced', input: 'analytical', expr_file: 'analytical_reduced.jsonata',
    desc: 'The fixture with $average/$round/$join/$distinct rewritten so that all three Rust crates can run it.' },

  C('orders/field', 'micro', 'orders', 'Account.Order[0].OrderID', 'single field path (fixed per-evaluation overhead)'),
  C('orders/path', 'micro', 'orders', 'Account.Order.Product.ProductID', 'path navigation over 200 x 3 nested arrays'),
  C('orders/predicate', 'micro', 'orders', 'Account.Order.Product[Price > 50].ProductID', 'predicate filter'),
  C('orders/aggregate', 'micro', 'orders', '$sum(Account.Order.Product.(Price * Quantity))', 'aggregation over a path with arithmetic'),
  C('orders/map-filter', 'micro', 'orders', '$map(Account.Order, function($o){ $count($o.Product[Price>10]) })', 'map with a lambda and nested filter'),
  C('orders/sort', 'micro', 'orders', 'Account.Order.Product^(Price)[0].ProductID', 'order-by on 600 items'),

  C('hof/map-sum', 'micro', 'items', '$sum($map(items, function($i){ $i.price * $i.qty }))', '$map over 2,000 objects'),
  C('hof/filter-count', 'micro', 'items', '$count($filter(items, function($i){ $i.price > 50 and $i.qty < 5 }))', '$filter over 2,000 objects'),
  C('hof/reduce', 'micro', 'numbers', '$reduce(n, function($a, $b){ $a + $b })', '$reduce over 10,000 numbers'),
  C('hof/tail-recursion', 'micro', 'orders', '($f := function($x, $acc){ $x <= 0 ? $acc : $f($x - 1, $acc + $x) }; $f(1000, 0))', 'tail-recursive lambda, 1,000 iterations'),
  C('hof/sort-fn', 'micro', 'numbers', '$sort(n, function($a, $b){ $a < $b })[0]', '$sort with comparator lambda, 10,000 numbers'),

  C('string/build', 'micro', 'items', '$join($map(items[id < 500], function($i){ $uppercase($i.name) & "-" & $string($i.id) }), ",")', 'string building: uppercase, concatenation, $string, $join'),
  C('string/split', 'micro', 'items', '$sum($map(items, function($i){ $count($split($i.text, " ")) }))', '$split on 2,000 sentences'),
  C('string/contains', 'micro', 'items', '$count(items[$contains(text, "alpha beta")])', '$contains with a string pattern'),
  C('string/length', 'micro', 'items', '$length($join(items.name, ","))', '$join and $length over 2,000 strings'),

  C('regex/test', 'micro', 'items', '$count(items[$contains(name, /^item-[0-9]*7$/)])', 'regex test in a predicate'),
  C('regex/replace', 'micro', 'items', '$length($join($map(items, function($i){ $replace($i.text, /[aeiou]/, "_") }), ""))', 'regex $replace on 2,000 sentences'),
  C('regex/match', 'micro', 'items', '$sum($map(items, function($i){ $count($match($i.text, /a[a-z]+a/)) }))', 'regex $match on 2,000 sentences'),

  C('group/sum', 'micro', 'items', 'items{category: $sum(price)}', 'group-by with an aggregate'),
  C('group/nested', 'micro', 'items', 'items{category: {"n": $count($), "total": $sum(price)}}', 'group-by building an object per group'),

  C('sort/multi', 'micro', 'items', '(items^(price, >qty))[[0..9]].id', 'multi-key sort of 2,000 objects, first ten ids'),
  C('sort/desc', 'micro', 'items', '$count(items^(>price))', 'descending sort of 2,000 objects'),

  C('transform/update', 'micro', 'items', '($ ~> |items|{"total": price * qty}|).items[-1].total', 'transform operator copying 2,000 objects'),

  C('large/sum', 'micro', 'items', '$sum(items.price)', 'path + aggregate over 2,000 objects'),
  C('large/filter', 'micro', 'items', '$count(items[price > 50 and qty < 5])', 'compound predicate over 2,000 objects'),
  C('large/projection', 'micro', 'items', 'items.{"id": id, "total": price * qty}', 'object construction per element (2,000 objects out)'),
  C('large/index', 'micro', 'items', '[items[1000].name, items[-1].id]', 'positional access'),
  C('large/numbers', 'micro', 'numbers', '[$sum(n), $max(n), $count(n[$ % 3 = 0])]', 'aggregates and a numeric predicate over 10,000 numbers'),
  C('large/range', 'micro', 'numbers', '$sum($map([1..10000], function($x){ $x * 2 }))', 'range + $map'),
];
fs.writeFileSync(path.join(dir, 'cases.json'), JSON.stringify(cases, null, 1));
console.log('cases', cases.length);

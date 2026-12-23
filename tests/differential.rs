//! SPEC section 7: every specialised evaluation path against the generic closure reference
//! (`Engine::compile_reference`: no fast paths, no operand fusion) over missing / scalar / array
//! roots, array-valued fields, keep-singleton and negative / numeric indices.
use jsonata2rust::Engine;

const INPUTS: &[&str] = &[
    "null",
    "1",
    "\"s\"",
    "true",
    "[]",
    "[1,2,3]",
    "[{\"a\":1},{\"a\":2},{\"b\":3}]",
    "[[{\"a\":1}],[{\"a\":2},{\"a\":[3,4]}]]",
    "{}",
    "{\"a\":1}",
    "{\"a\":[1,2,3],\"b\":{\"c\":[{\"d\":1},{\"d\":[2,3]}],\"e\":5}}",
    "{\"a\":[],\"b\":{\"c\":[]}}",
    "{\"a\":{\"b\":{\"c\":7}},\"x\":[{\"y\":1,\"z\":\"q\"},{\"y\":2,\"z\":\"r\"},{\"y\":3}]}",
    "{\"a\":[[1,2],[3]],\"p\":1,\"q\":2.5,\"s\":\"str\",\"n\":null}",
    "{\"items\":[{\"name\":\"a\",\"price\":10,\"qty\":2,\"cat\":\"x\"},{\"name\":\"b\",\"price\":55,\"qty\":1,\"cat\":\"y\"},{\"name\":\"c\",\"price\":7.5,\"qty\":4,\"cat\":\"x\"}]}",
    "{\"items\":[{\"cat\":\"x\",\"price\":1},{\"cat\":\"y\"},{\"price\":5},{\"cat\":\"x\",\"price\":2.5}]}",
    "{\"items\":[{\"cat\":1,\"price\":1},{\"cat\":\"y\",\"price\":2}]}",
    "{\"items\":[{\"cat\":\"x\",\"price\":\"s\"},{\"cat\":\"y\",\"price\":2}]}",
    "{\"items\":[{\"cat\":\"x\",\"price\":null},{\"cat\":\"x\",\"price\":[1,2]}]}",
    "{\"items\":[{\"cat\":\"a\",\"price\":1},{\"cat\":\"b\",\"price\":2},{\"cat\":\"c\",\"price\":3},{\"cat\":\"d\",\"price\":4},{\"cat\":\"e\",\"price\":5},{\"cat\":\"f\",\"price\":6},{\"cat\":\"g\",\"price\":7},{\"cat\":\"h\",\"price\":8},{\"cat\":\"i\",\"price\":9},{\"cat\":\"a\",\"price\":10},{\"cat\":\"j\",\"price\":-0.0},{\"cat\":\"i\",\"price\":1e300}]}",
    "{\"items\":[{\"cat\":\"x\",\"price\":1}]}",
    "{\"items\":{\"cat\":\"x\",\"price\":4}}",
    "{\"items\":[]}",
    "{\"items\":[{\"cat\":\"_jsonata_lambda\",\"price\":1}]}",
    // single-pass path kernel: nested arrays, singleton arrays, empty arrays, null, mixed types,
    // an error on a later item, deep nesting
    "{\"p\":[[{\"q\":[{\"r\":1}]}],[{\"q\":{\"r\":[2,[3]]}}]],\"s\":[{\"t\":[{\"u\":[5]}]}],\"e\":[{\"f\":[]},{\"f\":[[]]},{\"g\":1}]}",
    "{\"n\":{\"m\":null},\"m\":[1,\"s\",{\"k\":2},[{\"k\":3}],null,true,{\"k\":[4,5]}],\"w\":[{\"v\":1,\"u\":[{\"t\":1}]},{\"v\":\"s\",\"u\":[{\"t\":2}]}]}",
    "{\"q\":{\"q\":[{\"q\":{\"q\":[{\"q\":{\"q\":{\"q\":{\"q\":{\"q\":1}}}}},{\"q\":{\"q\":{\"q\":{\"q\":[2,3]}}}}]}}]}}",
    "{\"w\":[{\"v\":2,\"u\":[{\"t\":[1,2]},{\"t\":3}]},{\"v\":0,\"u\":{\"t\":4}},{\"v\":5,\"u\":[]}],\"b\":{\"c\":{\"d\":[[1,2]]}}}",
    // arrays of arrays under filters and aggregates: a filter that keeps exactly one item that is
    // an array yields that array (a one-item sequence is its item), so `$count` sees its length
    "{\"a\":[[1,2,3]]}",
    "{\"a\":[[1,2,3],[4]],\"y\":[[1],[2,3]],\"z\":[[]],\"o\":[{\"k\":1}]}",
    "{\"b\":[[{},{\"b\":null,\"c\":\"s\",\"a\":{\"c\":null}}],[]]}",
    "{\"a\":[[[1,2],[3]]],\"y\":[[{\"k\":1},{\"k\":2}]],\"z\":[[],[[]]],\"o\":[[{\"k\":1}],{\"k\":2}]}",
    "{\"items\":[{\"cat\":\"x\",\"price\":[1,2,3]},{\"cat\":\"y\",\"price\":4}],\"a\":[[5,6],7]}",
];

const EXPRS: &[&str] = &[
    "items{cat: $count($)}", "items{cat: $max(price)}", "items{cat: $min(price)}", "items{cat: $average(price)}", "items{cat: $count(price)}",
    "items{cat: {\"lo\": $min(price), \"hi\": $max(price), \"avg\": $average(price), \"n\": $count($)}}",
    "($sum := function($x){ 42 }; items{cat: $sum(price)})", "items{cat: $sum(qty)}", "items{cat: {\"a\": $sum(price), \"a2\": $sum(price)}}",
    "items{$string(cat): $sum(price)}", "items{cat: $sum(price)}.x", "$count(items{cat: $sum(price)})",
    // paths
    "a", "a.b", "a.b.c", "a.b.c.d", "b.c.d", "x.y", "x.z", "x.y.z", "$.a", "$$.a.b", "$.x.y", "a[0]", "a[-1]", "a[1]", "a[5]",
    "a[0].b", "x[0].y", "x[-1].y", "x[1].z", "x[y > 1].z", "x.y[0]", "x.y[-1]", "x[0]", "x[1]", "x[[0,2]]", "x[[0..1]].y",
    "a[]", "a.b[]", "x.y[]", "x[0].y[]", "a.b.c[]", "$[0]", "$[-1]", "$[0].a", "$.a[0]", "$.a[1]", "*", "a.*", "**", "**.d", "a.**",
    "items.name", "items.price", "items[0].name", "items[-1].name", "items[price > 10].name", "items[cat = \"x\"].price",
    "items.(price * qty)", "items.{\"n\": name, \"t\": price * qty}", "items.{\"n\": name}", "items.{name: price}",
    "items{cat: $sum(price)}", "items{cat: name}", "items{cat: {\"n\": $count($), \"t\": $sum(price)}}", "items{name: price, cat: qty}",
    "{\"a\": a, \"b\": b}", "{\"a\": a.b, \"s\": s}", "{\"k\": 1, \"v\": [1,2]}", "{\"a\": a, \"a2\": a}", "{\"a\": nothing}", "{\"z\": nothing, \"y\": 1}",
    "[a, b]", "[a.b, x.y]", "[items.price]", "[items.price][]", "a.b.c.d.e.f",
    "$map(items, function($i){$i.price * $i.qty})", "$map(items, function($i){$i.name})", "$map(a, function($v){$v + 1})",
    "$filter(items, function($i){$i.price > 10}).name", "$count(items[price > 5])", "$sum(items.price)", "$sum(a)", "$max(items.price)",
    "$join(items.name, \",\")", "$join(items.name)", "$string(p)", "$string(a)", "$uppercase(s)", "$uppercase(p)", "$substring(s, 1)",
    "$substring(s, 1, 1)", "$substring(s, \"x\")", "$length(s)", "$length()", "$sum()", "$count()", "$contains(s, \"t\")", "$contains(s, /s.r/)",
    "$replace(s, \"t\", \"T\")", "$split(s, \"t\")", "$number(s)", "$number(p)", "$round(q)", "$round(q, 1)", "$floor(q)", "$abs(-p)",
    "$pad(s, 6, \"-\")", "$formatNumber(q, \"#.00\")", "$keys($)", "$lookup($, \"a\")", "$exists(a)", "$exists(nothing)", "$not(p)", "$boolean(a)",
    "$append(a, [9])", "$reverse(a)", "$sort(a)", "$distinct(a)", "$zip(a, a)", "$reduce(a, function($x,$y){$x+$y})", "$merge(items)", "$type(a)",
    // operators
    "p + q", "p - q", "p * q", "p / q", "p % q", "p & q", "p & \"x\" & q", "p & s & q & p", "p = q", "p != q", "p < q", "p <= q", "p > q", "p >= q",
    "s = \"str\"", "s < \"t\"", "s < p", "p and q", "p or nothing", "p in [1,2]", "a.b + 1", "a + 1", "a[0] + a[1]", "-p", "-a", "-s",
    "p + nothing", "nothing + 1", "nothing & \"x\"", "n + 1", "n = null", "n & s", "a = 1", "a = [1,2,3]", "1 + 2 * 3", "\"a\" & 1 & true",
    "p ? q : s", "nothing ? 1 : 2", "n ? 1 : 2", "$p := 5; $p + 1", "($p := a; $p[0])", "(p; q; s)", "($f := function($x){$x * 2}; $f(p))",
    "($f := function($x){$x > 0 ? $x + $f($x - 1) : 0}; $f(10))", "p ~> $string()", "a ~> $count()", "$[0] ~> $string()",
    "items#$i.{\"i\": $i, \"n\": name}", "items@$x.name", "items.name ~> $join(\"-\")", "(items.price)[0]", "(items.price)[-1]",
    "items[0].price + items[1].price", "items[0].price > items[1].price", "$sum(items.(price * qty))", "$count(items.name)",
    "$exists(items[price > 100])", "items^(price).name", "items^(>price).name", "$count(a)", "$count(a.b)",
    "\"p\" in [\"p\"]", "[1..3]", "[1..p]", "$map([1..5], function($x){$x * $x})", "$sum([1..100])", "p[0]", "p[-1]", "s[0]", "a[0][0]",
    // lambda parameters read as `$var.field`, boolean predicates, transform / clone, sort / reduce
    "$map(x, function($e){$e.y + 1})", "$map(a, function($v){$v.b})", "$map(items, function($i){$i.nothing * 2})",
    "$map(items, function($i){$i.cat = \"x\"})", "$map(x, function($e){$e.z & \"-\"})", "$map(a, function($e){$e.a * 2})",
    "$map($, function($e){$e.a + 1})", "$map(items, function($i){$i.price > $i.qty})", "$map(items, function($i){$i.cat})",
    "$filter(items, function($i){$i.price > 10 and $i.qty < 5})", "items[price > 10 and cat = \"x\"]",
    "items[price > 10 or cat = \"y\"].name", "items[price in [10, 7.5]].name", "x[y in [1,2]]", "items[name]", "items[$exists(cat)]",
    "a[$ > 1]", "a[$ = 2 or $ = 3]", "a[$ > 1][$ < 3]", "x[y > 1][z]", "items[price > 10][0]", "items[price > 100]", "[items[price > 100]]",
    "$ ~> |items|{\"total\": price * qty}|", "$ ~> |items|{\"total\": price * qty}, [\"cat\"]|",
    "($ ~> |items|{\"cat\": \"z\", \"new\": 1}|).items", "$ ~> |b.c|{\"d\": 9}|", "$ ~> |x|{\"y\": y * 10}|", "$ ~> |a|{\"q\": 1}|",
    "$clone($)", "$clone(items)", "$clone(a)", "$clone([1.1, 2.123456789012345678, 0.30000000000000004, 1e21, 5e-324])",
    "$string(0.1 + 0.2)", "$string(1 / 3)", "$string(q * 3)", "[q * 1.1, p / 3]",
    "$sort(a, function($l,$r){$l < $r})", "$sort(a, function($l,$r){$l > $r})", "$sort(items, function($l,$r){$l.price > $r.price}).name",
    "$sort(items, function($l,$r){$l.name < $r.name}).name", "$reduce(a, function($x,$y){$x+$y}, 10)",
    "$reduce(items, function($acc,$i){$acc + $i.price}, 0)", "$count($map(a, function($v, $i, $arr){$i}))",
    "$filter(a, function($v, $i){$i > 0})", "$map(a, function($v, $i){$v * $i})",
    "($f := function($x, $acc){ $x <= 0 ? $acc : $f($x - 1, $acc + $x) }; $f(100, 0))",
    "($f := function($a, $b, $c, $d, $e, $g, $h, $i, $j){ $a <= 0 ? $j : $f($a - 1, $b, $c, $d, $e, $g, $h, $i, $j + 1) }; $f(20, 1, 2, 3, 4, 5, 6, 7, 0))",
    "$count(items[$exists(name)])", "$count(items[$contains(name, \"a\")])", "$length(a)", "$length(p)", "$sum(items.price, 1)",
    "$count(1, 2)", "$exists()", "$join([1,2])", "$sum([\"a\"])", "$sum([1, \"a\"])", "$max(a)", "$count(p)", "$count(nothing)",
    // fused aggregates over a variable (single loop) against the generic evaluation
    "($e := items; $count($e[price > 10]))", "($e := items; $count($e[price > 10 and qty < 4]))", "($e := items; $exists($e[price > 100]))",
    "($e := items; $exists($e[price > 10]))", "($e := items; $sum($e.price))", "($e := items; $max($e.price))", "($e := items; $min($e.price))",
    "($e := items; $average($e.price))", "($e := items; $count($e.price))", "($e := items; $count($e.name))", "($e := items; $sum($e.name))",
    "($e := items; $sum($e.nothing))", "($e := items; $count($e.nothing))", "($e := items; $max($e.nothing))", "($e := x; $sum($e.y))",
    "($e := x; $count($e.z))", "($e := x; $min($e.y))", "($e := x; $average($e.y))", "($e := x; $count($e[y > 1]))", "($e := x; $count($e[z = \"q\"]))",
    "($e := a; $count($e[$ > 1]))", "($e := a; $exists($e[$ > 5]))", "($e := a; $sum($e.p))", "($e := nothing; $count($e[price > 1]))",
    "($e := nothing; $exists($e[price > 1]))", "($e := nothing; $sum($e.price))", "($e := nothing; $count($e.price))", "($e := {\"p\": 5}; $sum($e.p))",
    "($e := {\"p\": 5}; $count($e[p > 1]))", "($e := {\"p\": 5}; $count($e[p > 9]))", "($e := []; $sum($e.p))", "($e := []; $count($e[p > 1]))",
    "($e := [{\"p\": -0}, {\"p\": 0}]; $min($e.p))", "($e := [{\"p\": -0}, {\"p\": 0}]; $max($e.p))", "($e := [{\"p\": 1}, {\"p\": \"a\"}]; $sum($e.p))",
    "($e := [{\"p\": [1,2]}, {\"p\": 3}]; $sum($e.p))", "($e := [{\"p\": [1,2]}, {\"p\": 3}]; $count($e.p))", "($e := [{\"p\": null}]; $count($e.p))",
    "($e := [[{\"p\": 1}], [{\"p\": 2}]]; $sum($e.p))", "($e := [[{\"p\": 1}], [{\"p\": 2}]]; $count($e[p > 0]))", "($e := [1, 2, 3]; $count($e[$ > 1]))",
    "($e := [{\"p\": 0.1}, {\"p\": 0.2}, {\"p\": 0.3}]; $sum($e.p))",
    "($e := [{\"p\": 0.1}, {\"p\": 0.2}, {\"p\": 0.3}]; $average($e.p))", "($e := [{\"p\": 3}]; $max($e.p))", "($e := [{\"p\": \"a\"}]; $count($e[p = \"a\"]))",
    "($e := [{\"p\": \"a\"}, {\"p\": 1}]; $count($e[p = \"a\"]))", "($e := [{\"p\": \"a\"}, {\"p\": 1}]; $count($e[p > 0]))",
    "($e := items; $count($e[price > 10]) + $sum($e.qty))", "($f := function($e){$count($e[price > 10])}; $f(items))", "($f := function($e){$sum($e.price)}; $f(items))",
    "$map(items, function($i){$sum($i.price)})", "($count := function($x){42}; $e := items; $count($e[price > 10]))",
    "($sum := function($x){7}; $e := items; $sum($e.price))",
    "p % 2", "-p % 2", "q % 1", "5 % -3", "-5 % 3", "-6 % 3", "6 % -3", "0 % 5", "-0 % 5", "5 % 0", "1e20 % 7", "7 % 1e20", "5.5 % 2", "-5.5 % 2", "9007199254740993 % 2",
    "$map([1..10], function($x){$x % 3})", "$count([1..100][$ % 3 = 0])", "$split(\"a,b,,c\", \",\")", "$split(\"a b  c\", \" \")", "$split(\",a,\", \",\")",
    "$split(\"abc\", \"b\", 1)", "$split(\"a-b-c\", \"-\", 2)", "$split(\"ä,ö\", \",\")", "$split(\"a, b\", \", \")", "$split(\"x\", \"x\")",
    // frame reuse for non-capturing lambdas: recursion, re-entrancy, errors mid-call, closures, thunks
    "($f := function($n){ $n <= 1 ? 1 : $n * $f($n - 1) }; $f(10))", "($f := function($n){ $n <= 1 ? $n : $f($n - 1) + $f($n - 2) }; $f(12))",
    "($g := function($x){ $x + 1 }; $map([1,2,3], function($v){ $g($v) * $g($v + 1) }))",
    "($f := function($x){ ($y := $x * 2; $y + 1) }; [$f(1), $f(2), $f(3)])", "($f := function($x){ ($y := $x * 2; $z := $y + 1; $z) }; $map([1,2,3], $f))",
    "$map([1,2,3], function($v){ $map([10,20], function($w){ $v + $w }) })", "$map([1,2,3], function($v){ $filter([1,2,3,4], function($w){ $w > $v }) })",
    "$map([1,2,3], function($v){ function($z){ $z + $v } })", "$map([1,2,3], function($v){ function($z){ $z + $v } })[1](10)",
    "($mk := function($v){ function($z){ $z + $v } }; $a := $mk(1); $b := $mk(2); [$a(10), $b(10), $a(20)])",
    "$map([1,2,0,4], function($v){ 10 / $v })", "$map([1,\"a\",3], function($v){ $v + 1 })", "($f := function($x){ $x.p }; $map(items, $f))",
    "($f := function($a, $b){ $a + $b }; $reduce([1,2,3,4], $f))", "($f := function($a, $b){ $a < $b }; $sort([3,1,2], $f))",
    "($f := function($x){ $x > 1 ? $f($x - 1) + $x : 0 }; $map([1,2,3,4], function($v){ $f($v) }))",
    "($f := function($x, $acc){ $x <= 0 ? $acc : $f($x - 1, $acc + $x) }; $map([5, 10], function($v){ $f($v, 0) }))",
    "($f := function($x){ $eval(\"$x + 1\") }; $map([1,2], $f))", "($f := function($x){ $x ~> function($y){ $y * 2 } }; $map([1,2], $f))",
    "$map(items, function($i){ $i.price > 10 ? $i.name : $i.cat })", "($f := function($x){ [$x, $x * 2] }; $map([1,2,3], $f))",
    // step stages in the fast path, boolean built-in predicates, shadowed built-ins, fused chains from the context
    "$[0].a[0]", "*[0]", "a.b[0]", "x.y[1]", "x[y > 1][0].z", "items.cat[0]", "items[price > 5 and qty > 1].name", "items[0]", "items[-1].name",
    "items[1].name", "items[5].name", "items[price > 10][0].name", "items[price > 10][-1].name", "x[0].y", "x[1].y", "[x[0].y, x[-1].y]",
    "items[$contains(name, \"a\")].price", "items[$exists(cat)][0].name", "items[$not(price > 10)].name", "items[$boolean(qty)].name",
    "($contains := function($a, $b){ 0 }; items[$contains(name, \"a\")].price)", "($exists := function($x){ 1 }; items[$exists(name)].name)",
    "($not := function($x){ 2 }; items[$not(price)].name)", "($boolean := function($x){ [0, 2] }; items[$boolean(qty)].name)",
    "$count(items[$contains(name, \"a\")])", "($contains := function($a, $b){ 1 }; $count(items[$contains(name, \"a\")]))",
    "$sum(items.price)", "$sum(items.qty)", "$max(items.price)", "$min(items.price)", "$average(items.price)", "$count(items.name)", "$count(items.nothing)",
    "$sum(x.y)", "$sum(a)", "$sum(b.c.d)", "$count(b.c.d)", "$sum(b.c.d.e)", "$max(x.y)", "$count(x.z)", "$sum(a.b)", "$average(items)",
    "$count(items[price > 10])", "$exists(items[price > 100])", "$exists(x[y > 2])", "$count(x[y > 1])", "$count(b.c[d > 1])", "$count(a[$ > 1])",
    "$sum(items.price) + $count(items[qty > 1])", "$sum([items.price])", "($v := items; $sum($v.price) + $count($v[qty > 1]))",
    "$map(items, function($i){ $sum($i.price) })", "$sum(items.price ~> $string())",
    // direct comparator checks (`$l OP $r`, `$l.f OP $r.g`) against the real call: types, missing fields, errors
    "$sort([3,1,2,5,4], function($l,$r){$l > $r})", "$sort([3,1,2,5,4], function($l,$r){$l >= $r})", "$sort([3,1,2,5,4], function($l,$r){$r < $l})",
    "$sort([\"b\",\"a\",\"c\"], function($l,$r){$l > $r})", "$sort([\"b\",\"a\",1], function($l,$r){$l > $r})", "$sort([1,\"a\",2], function($l,$r){$l < $r})",
    "$sort([3,1,null,2], function($l,$r){$l > $r})", "$sort([true,false], function($l,$r){$l > $r})", "$sort([[1],[0]], function($l,$r){$l > $r})",
    "$sort(items, function($l,$r){$l.price > $r.price}).name", "$sort(items, function($l,$r){$l.price < $r.price}).name",
    "$sort(items, function($l,$r){$l.name >= $r.name}).price", "$sort(items, function($l,$r){$l.price <= $r.qty}).name",
    "$sort(items, function($l,$r){$l.nothing > $r.nothing}).name", "$sort(items, function($l,$r){$l.name > $r.price}).name",
    "$sort(x, function($l,$r){$l.y > $r.y}).z", "$sort(x, function($l,$r){$l.z > $r.z}).y", "$sort([{\"k\":1},{\"k\":\"a\"}], function($l,$r){$l.k > $r.k})",
    "$sort([{\"k\":1},{}], function($l,$r){$l.k > $r.k})", "$sort([1,2,3], function($l,$r){$l > $l})", "$sort([1,2,3], function($l,$r){$r > $r})",
    "$sort([3,1,2], function($l,$r){$l.p > $r.p})", "$sort([3,1,2], function($l,$r){$l > 1})", "($t := 1; $sort([3,1,2], function($l,$r){$l > $r + $t}))",
    "$sort([3,1,2], function($l,$r){ $sort([$l, $r], function($p,$q){$p > $q})[0] = $r })", "$sort([2,3,1], function($l,$r){$l > $r})[0]",
    "$sort(items, function($l,$r){$l.price > $r.price})[0].name", "$sort([0, -0, 1], function($l,$r){$l > $r})", "$sort([1e300, 1, -1e300], function($l,$r){$l < $r})",
    "$sort([\"ä\",\"z\",\"a\"], function($l,$r){$l > $r})", "$sort([\"\\ud83d\\ude00\",\"\\uffff\"], function($l,$r){$l > $r})",
    // order-by with precomputed keys vs the reference merge sort
    "items^(price).name", "items^(>price).name", "items^(cat, >price).name", "items^(>cat, price).name", "items^(name).price", "items^(>name).price",
    "items^(qty).name", "items^(nothing).name", "items^(cat, nothing).name", "items^(price, qty).name", "items^(>qty, >price).name", "items^(cat)[0].name",
    "x^(y).z", "x^(>y).z", "x^(z).y", "x^(>z, y).y", "x^(y)[0]", "[3,1,2]^($)", "[3,1,2]^(>$)", "[\"b\",\"a\",\"c\"]^($)", "[3,\"a\",1]^($)", "[3,null,1]^($)",
    "[1,1,1]^($)", "[{\"k\":1,\"i\":1},{\"k\":1,\"i\":2},{\"k\":0,\"i\":3},{\"i\":4}]^(k).i", "[{\"k\":1,\"i\":1},{\"k\":1,\"i\":2},{\"k\":0,\"i\":3},{\"i\":4}]^(>k).i",
    "[{\"k\":\"b\",\"i\":1},{\"k\":\"B\",\"i\":2},{\"k\":\"a\",\"i\":3},{\"k\":\"\",\"i\":4}]^(k).i", "[{\"k\":[1]},{\"k\":[2]}]^(k)", "[{\"k\":true},{\"k\":false}]^(k)",
    "[{\"a\":1,\"b\":2},{\"a\":1,\"b\":1},{\"a\":0,\"b\":3}]^(a, b).b", "[{\"a\":1,\"b\":2},{\"a\":1,\"b\":1},{\"a\":0,\"b\":3}]^(>a, >b).b",
    "[{\"a\":1,\"b\":\"x\"},{\"a\":1,\"b\":2}]^(a, b)", "[0, -0, 1, -1]^($)", "[1e300, 1, -1e300]^(>$)", "($f := function($x){ $x * 2 }; [3,1,2]^($f($)))",
    "[3,1,2]^($ / 0)", "[3,1,2]^($ + \"a\")", "$count(items^(price))", "(items^(price))[-1].name",
    // tail calls of built-ins (no thunk when the arguments satisfy the signature) vs the thunk path
    "$map([\"a\",\"b\"], function($s){ $uppercase($s) })", "$map([\"a\",\"b\"], function($s){ $uppercase() })", "$map([1,2], function($x){ $string() })",
    "($f := function($x){ $sum($x) }; $f([1,2,3]))", "($f := function($x){ $sum($x) }; $f(5))", "($f := function($x){ $count($x) }; [$f([1,2]), $f(1), $f(nothing)])",
    "$map([[1,2],[3]], function($a){ $sum($a) })", "$map([1,\"a\"], function($v){ $sum($v) })", "$map(items, function($i){ $exists($i.cat) })",
    "$map(a, function($v){ $count($v) })", "$map(items, function($i){ $count($i.name) })", "$map(items, function($i){ $length($i.name) })",
    "$map(items, function($i){ $substring($i.name, 0, 1) })", "$map(items, function($i){ $round($i.price, 1) })", "$map(items, function($i){ $contains($i.name, \"a\") })",
    "$map(items, function($i){ $contains($i.price, \"a\") })", "($f := function($x){ $length($x) }; $f(12))", "($f := function($s){ $split($s, \",\") }; $f(\"a,b\"))",
    "($f := function($x){ $x > 0 ? $sum([$x, 1]) : $count([]) }; $map([1,-1], $f))", "($f := function($x){ $error(\"boom\") }; $f(1))",
    "($f := function($x){ $assert($x > 5, \"small\") }; $f(1))", "($f := function($x){ $not($x) }; [$f(true), $f(0), $f(nothing)])",
    "($f := function($x){ $boolean($x) }; [$f(\"\"), $f([]), $f([0, 1])])", "($f := function($x){ $max($x) }; $f([]))", "($f := function($x, $y){ $append($x, $y) }; $f([1], [2]))",
    "($f := function($x){ $reverse($x) }; $f(5))", "($f := function($x){ $join($x, \"-\") }; $f([\"a\",\"b\"]))", "($f := function($x){ $join($x, \"-\") }; $f(\"a\"))",
    // optional trailing parameters filled in on the stack (`$string(x)` for `<x-b?:s>`, `$substring(s, 1)`, `$round(x)`, ...)
    "$string(p)", "$string(p, true)", "$string(a)", "$string(nothing)", "$map(items, function($i){ $string($i.price) })", "$map(items, $string)",
    "$substring(s, 1)", "$substring(s, 1, 1)", "$substring(s)", "$substring(1, 2)", "$substring(s, \"a\")", "$round(q)", "$round(q, 1)", "$round(s)",
    "$pad(s, 6)", "$pad(s, 6, \"-\")", "$pad(s)", "$join(items.name)", "$join(items.name, \",\")", "$join(1)", "$split(s, \"t\")", "$split(s, \"t\", 1)",
    "$replace(s, \"t\", \"T\")", "$replace(s, \"t\", \"T\", 1)", "$match(s, /t/)", "$formatNumber(q, \"#.00\")", "$formatBase(p)", "$formatBase(p, 2)",
    "$sort(a)", "$sort(a, function($l,$r){$l < $r})", "$single(items, function($i){$i.price = 55})", "$reduce(a, function($x,$y){$x+$y})", "$reduce(a, function($x,$y){$x+$y}, 1)",
    "$each({\"a\":1}, function($v){$v})", "$sift({\"a\":1}, function($v){$v > 0})", "$error()", "$assert(true)", "$eval(\"1\")", "$eval(\"$x\", {\"x\": 2})",
    "$string(1, 2)", "$substring()", "$uppercase()", "$lookup($, \"a\")", "$lookup(\"a\")", "$keys()", "$number()", "$boolean()", "$exists()", "$type()",
    "b.c[0].d", "b.c[-1].d", "b.c.d[0]", "b.c[d > 1]", "b.c[0].d[]", "$.b.c.d", "b.e", "b.e[0]", "b.e[]", "[b.e][0]", "b.e + b.e",
    // sort as the first tuple step, group-by of an empty tuple path, NaN in index arrays,
    // `$eval` as a value, partials with undefined arguments, `&` chains, transform deletes
    "items^(price)#$i.name", "items^($number(price))#$i.{\"n\": name, \"i\": $i}", "($m := 2; items^(price * $m)#$i.name)",
    "items^(>$string(cat))@$x.{\"c\": cat, \"x\": $x.name}", "x^($$.p)#$i.y", "nothing.b@$x{\"n\": $count($)}", "nothing#$i{\"k\": $$.p}",
    "($v := \"k\"; nothing.b@$x{ $v: $count($) })", "items@$x{cat: $count($)}", "[1,2,3][[0/0]]", "[1,2,3][[1, 0/0]]", "a[[0/0]]",
    "($y := 2; $map([\"$y\"], $eval))", "($e := $eval; $e(\"p\"))", "\"p\" ~> $eval", "$map([\"$\"], $eval)",
    "($f := function($a, $b){ [$a, $b] }; $g := $f(p, ?); $g(nothing))", "($f := function($a, $b){ [$a, $b] }; $g := $f(nothing, ?); $g(1))",
    "p & s & nothing & q", "s & p & a", "$ ~> |items|{}, [1]|", "$ ~> |items.price|{}, [\"x\"]|", "$ ~> |items.price|{}, [1]|",
    // single-pass path kernel (plain names, at most one stage per step, at most one fallible stage)
    "p.q", "p.q.r", "p.q.r.x", "p[0].q.r", "p[1].q.r", "p.q[0].r", "p.q.r[0]", "p.q.r[1]", "p.q.r[-1]", "p.q[r > 1].r", "p.q[r = 1].r",
    "s.t", "s.t.u", "s.t.u[0]", "s[0].t", "s[0].t.u", "s.t[0].u", "s.t.u[1]", "[s.t.u]", "$count(s.t.u)", "(s.t.u)[0]", "$type(s.t.u)",
    "e.f", "e.f.g", "e.f[0]", "e.g", "e[0].f", "e[1].f", "e.f[0].h", "[e.f]", "$count(e.f)", "$string(e.f)",
    "n.m", "n.m.k", "n.m[0]", "n.m[0].k", "n[0].m", "m.k", "m[0].k", "m[2].k", "m[3].k", "m[-1].k", "m[k = 2].k", "m[k > 1].k", "m.k[0]",
    "m.k[1]", "m.k[-1]", "[m.k]", "$count(m.k)", "w.u.t", "w[v > 0].u.t", "w[v = 1].u.t", "w.u[t > 1].t", "w.u.t[$ > 1]", "w[0].u[0].t",
    "w[1].u.t", "w[-1].u.t", "w.u[0].t", "w.u.t[0]", "[w.u.t]", "$sum(w[v > 1].u.t)", "w[v].u.t", "w[v - 1].u.t", "w[u].v", "w[$exists(u)].v",
    "w[$not(v > 1)].u.t", "w[[0, 1]].u.t", "w[[0..1]].v", "w[true].v", "w[false].v", "w[nothing].v", "w[1 = 1].u", "w[\"a\"].v", "w[0.5].v",
    "q.q.q.q", "q.q.q.q.q.q", "q.q.q.q.q.q.q", "q.q.q.q.q.q.q.q", "q.q.q.q.q.q.q.q.q", "q.q[0].q.q[1].q.q.q.q", "q.q.q.q[q.q].q",
    "b.c.d", "b.c.d[0]", "b.c.d[0][0]", "[b.c.d]", "b.c[0].d[1]", "b.c[d].d", "b.c[d > 1].d[0]", "b.c[d > 1][0].d", "b.c.d[$ > 1]",
    "b.c[true].d", "b.c[false].d", "b.c[[0]].d", "b.e[0]", "b.e[1]", "b.e[-1]", "b.e.f", "b.e[0].f", "b[0].e", "b[1].e",
    "x[y].z", "x[z].y", "x.y[$ > 1]", "x.z[$ = \"q\"]", "x[y < 3].z", "x[y > \"a\"].z", "x[$contains(z, \"q\")].y", "x[$contains(y, \"q\")].z",
    "items.price[$ > 5]", "items[price > 5].name[0]", "items[price > 5].name[-1]", "items[0].price[0]", "items.name[0]", "items.cat[1]",
    "items[price + name > 1].name", "items[cat].price", "items[cat = \"x\"].price.x", "items[qty > 1].price",
    "($contains := function($a, $b){ $a = \"r\" ? 1 : true }; x[$contains(z, \"q\")].y)",
    "($exists := function($a){ $a.t = 2 ? 0 : true }; w.u[$exists($)].t)", "($exists := function($a){ $a = 1 ? [0] : true }; w[$exists(v)].u.t)",
    "($not := function($a){ 0 }; w[$not(v)].u.t)", "($boolean := function($a){ $a.v }; w[$boolean($)].u.t)",
    "$.p.q", "$$.p.q.r", "($v := w; $v.u.t)", "($v := w; $v[v > 0].u.t)", "x.y.%.z", "x@$i.y", "x#$i.y", "w.u.t[]", "w.u[].t",
    "w.u.(t)", "w.u.t.$string()", "w{\"k\": u.t}", "w.u.t^($)", "-w.u.t[0]", "w.u.t = 3", "w[0].u.t + 1",
    // `$eval` code resolves built-ins by name, so a binding can make a "boolean" predicate return a
    // number after some items were accepted: the kernel must take them back (index semantics)
    "$eval(\"x[$contains(z, 'q')].y\", {\"contains\": function($a, $b){ $a = 'r' ? 1 : true }})",
    "$eval(\"w.u[$exists($)].t\", {\"exists\": function($a){ $a.t = 3 ? 0 : true }})",
    "$eval(\"w[$exists(v)].u.t\", {\"exists\": function($a){ $a = 0 ? 1 : true }})",
    "$eval(\"w[$exists(v)].u.t\", {\"exists\": function($a){ $a = 0 ? [0, 2] : true }})",
    "$eval(\"w.u[$not(t)].t\", {\"not\": function($a){ $a = 3 ? 'x' : false }})",
    "$eval(\"w[$boolean(v)].v\", {\"boolean\": function($a){ $a = 5 ? -1 : true }})",
    // `$contains` answered inline for a string subject and a string / regex token
    "$contains(nothing, \"a\")", "$contains(s, nothing)", "$contains(s, p)", "$contains(p, \"1\")", "$contains(s, \"\")", "$contains($, \"s\")",
    "$contains(a, \"1\")", "$contains(n, \"x\")", "x[$contains(z, /q|r/)].y", "items[$contains(cat, /X/i)].name", "($t := \"st\"; $contains(s, $t))",
    "($t := /t/; $contains(s, $t))", "($t := 5; $contains(s, $t))", "$contains(s, function($x){ $x = \"str\" })", "$count(items[$contains(name, /^[ab]$/)])",
    "$map(x, function($e){ $contains($e.z, \"q\") })", "$map(items, function($i){ $contains($i.qty, \"1\") })", "$contains(\"\\ud83d\\ude00x\", \"x\")",
    "($contains := function($a, $b){ 42 }; $contains(s, \"t\"))", "$contains(b.e, \"5\")", "$contains(m, \"s\")", "items[$contains(name, \"\")].price",
    // aggregates over a filter or chain whose result is one array item (0, 1 or 2 items accepted)
    "$count(a[$exists($)])", "$count(a[$count($) > 1])", "$count(a[$count($) > 5])", "$count(a[$count($) >= 1])", "$count(a[true])",
    "$count(a[1 = 1])", "$count(a[$type($) = \"array\"])", "$exists(a[$count($) > 1])", "$exists(a[$count($) > 5])", "$count(b[$exists(c)])",
    "$count(y[$count($) = 2])", "$count(y[$count($) > 0])", "$count(y[$exists(k)])", "$count(z[$exists($)])", "$exists(z[$exists($)])",
    "$count(z[$count($) = 0])", "$count(o[$exists(k)])", "$count(o[$type($) = \"array\"])", "$count(items[$type(price) = \"array\"])",
    "$sum(a[$count($) > 1])", "$max(a[$count($) > 1])", "$min(a[$count($) > 1])", "$average(a[$count($) > 1])", "$sum(y[$count($) = 2])",
    "($e := [[1,2]]; $count($e[$exists($)]))", "($e := [[1,2],[3]]; $count($e[$exists($)]))", "($e := [[]]; $count($e[$exists($)]))",
    "($e := [[]]; $exists($e[$exists($)]))", "($e := [[[1,2],[3]]]; $count($e[true]))", "($e := [{\"k\":1}]; $count($e[true]))",
    "($e := [[{\"k\":1},{\"k\":2}]]; $count($e[$exists($)]))", "($e := [[1,2],3]; $count($e[$type($) = \"array\"]))",
    "($e := [[1,2],3]; $count($e[$type($) = \"number\"]))", "($e := a; $count($e[$exists($)]))", "($e := a; $exists($e[$count($) > 2]))",
    "($e := y; $count($e[$count($) = 2]))", "($e := [[1,2]]; $sum($e[$exists($)]))", "($e := [[1,2]]; $max($e[true]))", "($e := [[1,2]]; $average($e[true]))",
    "$count(a.k)", "$count(y.k)", "$sum(y.k)", "$count(o.k)", "$sum(o.k)", "$count(a)", "$sum(a)", "$count(y)", "$count(z)", "$exists(z)",
    "items{cat: $count(price)}", "items{cat: $sum(price)}", "items{cat: {\"n\": $count($), \"c\": $count(price)}}", "y{k: $count($)}",
    "$count(a[$exists($)][0])", "$count(a[$exists($)].k)", "$count([a[$exists($)]])", "$count(a[$exists($)][])",
];

fn run(e: &jsonata2rust::Expression, input: &str) -> String {
    match e.evaluate_json(input) {
        Ok(s) => s,
        Err(err) => format!("ERR {}", err.code),
    }
}

#[test]
fn specialised_paths_equal_generic_reference() {
    let engine = Engine::new();
    let mut checked = 0usize;
    for ex in EXPRS {
        let fast = engine.compile(ex);
        let slow = engine.compile_reference(ex);
        match (fast, slow) {
            (Ok(f), Ok(s)) => {
                for inp in INPUTS {
                    let (a, b) = (run(&f, inp), run(&s, inp));
                    assert_eq!(a, b, "expr `{ex}` input {inp}");
                    checked += 1;
                }
            }
            (Err(a), Err(b)) => assert_eq!(a.code, b.code, "{ex}"),
            _ => panic!("compile outcome differs for `{ex}`"),
        }
    }
    eprintln!("differential: {checked} expression x input pairs compared");
    assert!(checked > 2000, "{checked}");
}

/// A "boolean" built-in replaced at run time (`Bindings::set_function`) by a native that answers
/// `true` for some items and a number, string or null for others: a statically boolean predicate
/// then switches to index semantics part-way through a step. The path kernel streams the accepted
/// items on at once, so it must take them back and redo the filter; the reference compiles every
/// predicate as a general one.
#[test]
fn boolean_predicate_shadowed_at_run_time() {
    use jsonata2rust::{api::Ctx, error::Result, Bindings, NativeFn, Scratch, Value};
    fn flaky<'a>(_c: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(match a.first() {
            Some(Value::Number(n)) if *n == 3.0 => Value::Number(0.0),
            Some(Value::Number(n)) if *n == 0.0 => Value::Number(1.0),
            Some(Value::Number(n)) if *n == 7.5 => Value::Number(-1.0),
            Some(Value::String(_)) => Value::Null,
            Some(Value::Undefined) | None => Value::Undefined,
            Some(_) => Value::Bool(true),
        })
    }
    static FLAKY: NativeFn = NativeFn { name: "flaky", min_args: 0, max_args: u8::MAX, call: flaky };
    let exprs = [
        "w[$F(v)].u.t",
        "w.u[$F(t)].t",
        "w.u.t[$F($)]",
        "w[$F(v)].v",
        "w[0].u[$F(t)].t",
        "x[$F(y)].z",
        "x[$F(y)].y",
        "m[$F(k)].k",
        "items[$F(price)].name",
        "items[$F(qty)].price",
        "items.price[$F($)]",
        "b.c[$F(d)].d",
        "p.q[$F(r)].r",
    ];
    let engine = Engine::new();
    let mut sc = Scratch::new();
    let mut checked = 0usize;
    for (name, call) in
        [("exists", "$exists(#)"), ("not", "$not(#)"), ("boolean", "$boolean(#)"), ("contains", "$contains(#, \"x\")")]
    {
        let mut b = Bindings::new();
        b.set_function(name, &FLAKY);
        for ex in exprs {
            let (head, rest) = ex.split_once("$F(").unwrap();
            let (arg, tail) = rest.split_once(')').unwrap();
            let ex = format!("{head}{}{tail}", call.replace('#', arg));
            let fast = engine.compile(&ex).unwrap();
            let slow = engine.compile_reference(&ex).unwrap();
            for inp in INPUTS {
                let doc = engine.parse_json(inp).unwrap();
                let mut one = |e: &jsonata2rust::Expression| match e.evaluate_with(&doc, &b, &mut sc) {
                    Ok(v) => v.to_json_string().unwrap_or_else(|er| format!("WRITE-ERR {}", er.code)),
                    Err(er) => format!("ERR {}", er.code),
                };
                let (a, r) = (one(&fast), one(&slow));
                assert_eq!(a, r, "expr `{ex}` with ${name} bound, input {inp}");
                checked += 1;
            }
        }
    }
    assert!(checked > 1000, "{checked}");
}

#[test]
fn serde_input_equals_document_input() {
    let engine = Engine::new();
    let mut sc = jsonata2rust::Scratch::new();
    for ex in EXPRS {
        let Ok(e) = engine.compile(ex) else { continue };
        for inp in INPUTS {
            let doc = engine.parse_json(inp).unwrap();
            let js: serde_json::Value = serde_json::from_str(inp).unwrap();
            let mut a = Vec::new();
            let ra = match e.evaluate(&doc, &mut sc) {
                Ok(v) => match v.write_json(&mut a) {
                    Ok(()) => String::from_utf8(a).unwrap(),
                    Err(er) => format!("WRITE-ERR {}", er.code),
                },
                Err(er) => format!("ERR {}", er.code),
            };
            let mut b = Vec::new();
            let rb = match e.evaluate_serde(&js, &mut sc) {
                Ok(v) => match v.write_json(&mut b) {
                    Ok(()) => String::from_utf8(b).unwrap(),
                    Err(er) => format!("WRITE-ERR {}", er.code),
                },
                Err(er) => format!("ERR {}", er.code),
            };
            assert_eq!(ra, rb, "expr `{ex}` input {inp}");
        }
    }
}

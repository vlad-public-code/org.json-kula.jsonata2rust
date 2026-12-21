# Benchmark fixtures

Shared by the Rust comparison bench (`benches/comparison`), the JS port harness and the Java port
harness (`benches/ports`). Everything a harness needs is listed in `cases.json`.

## Provenance of the family fixture

| File | Copied from | Notes |
|---|---|---|
| `analytical.jsonata` | jsonata2js `test/performance/benchmark_expression.jsonata` | The JS port copied it byte for byte from the Java port's `src/test/resources/benchmark/benchmark_expression.jsonata`; that file has CRLF line endings, this copy has LF. Otherwise identical. |
| `inputs/analytical.json` | jsonata2js `test/performance/benchmark_input.json` | Identical to JSonata2Java `src\test\resources\benchmark\benchmark_input.json` apart from line endings. |

The fixture is an analytical expression of about 200 sub-expressions (variable bindings, nested paths,
predicates, `$sum/$count/$average/$max/$min/$distinct/$round/$join/$string`, arithmetic, `&`
concatenation and a conditional) over a small company dataset (4 departments, 19 employees,
products, orders). See `docs/design/performance.md` in the JS port for its history.

## Generated files (deterministic, `node generate.js`)

* `analytical_reduced.jsonata`: the fixture with `$average`, `$round`, `$join` and `$distinct`
  rewritten using `$sum/$count/$floor` etc., the part of the language all three Rust crates
  support (the `jsonata` crate has no `$average`, `$round`, `$join`, `$distinct`, no `$map`, sort,
  regex, transform or parent operator). It is a different expression with its own expected output.
* `inputs/orders.json` (200 orders x 3 products, the shape used by the JS port's `test/bench.js`),
  `inputs/items.json` (2,000 flat objects), `inputs/numbers.json` (10,000 integers).
* `cases.json`: id, group (`fixture` | `reduced` | `micro`), input, expression for 31 cases.

## Expected outputs

`expected/<case>.json` (`/` in the id is written `__`) is the compact JSON produced by the
**reference** JavaScript implementation (`jsonata` 2.2.2) for each case:

    node benches/ports/bench_js.js --lib ref --write-expected

Every harness compares its own output with these files before timing anything (deep equality,
numbers by value, key order ignored). The Rust test `tests/cross_port.rs` (feature `conformance-tests`) and
`scripts/cross_port_check.js` additionally compare the fixture output **byte for byte**.

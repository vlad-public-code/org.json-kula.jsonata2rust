# Port baselines

Runs the shared cases (`benches/fixtures/cases.json`) on the other implementations of the family and
emits JSON with the median ns per evaluation. Driven by `scripts/run_baselines.ps1`.

| File | Implementation | Notes |
|---|---|---|
| `bench_js.js --lib ref` | reference `jsonata` 2.2.2 (a jsonata-js checkout, `JSONATA_REF`) | `evaluate()` returns a Promise; every evaluation is awaited, that is the cost of the public API |
| `bench_js.js --lib j2js` | jsonata2js (a checkout, `JSONATA2JS`) | compiled to JS source; synchronous `evaluate` |
| `java/PortBench.java` | jsonata-jvm-compiler (a JSonata2Java checkout, `JSONATA_JAVA_REPO`; newest `target/*.jar`) | Jackson `JsonNode` in and out; classpath from `mvn -o dependency:build-classpath` |

Per case: compile (timed separately), same-answer check against `fixtures/expected`, then two figures,
each the median of 15 samples of about 50 ms after a warm-up (300 ms JS, 1 s Java so the JIT settles):

* `eval`: evaluation only, on an already parsed input object (`JsonNode` in Java);
* `e2e`: JSON bytes/text to JSON bytes/text (parse + evaluate + stringify).

Environment variables: `JSONATA_REF` (path to the reference `src/jsonata.js`), `JSONATA2JS` (path to the jsonata2js `src`),
`JSONATA_JAVA_REPO` (path to the JSonata2Java checkout; `scripts/run_baselines.ps1 -JavaRepo` overrides it). Unset, they
default to sibling checkouts laid out as `<dir>/rust/jsonata2rust`, `<dir>/js/jsonata`, `<dir>/js/jsonata2js` and
`<dir>/java/JSonata2Java`. The Java build output goes to `benches/ports/java/out/` (not committed).
Manual use:

    node benches/ports/bench_js.js --lib ref --only family --out ref.json
    node benches/ports/bench_js.js --lib ref --write-expected      # regenerate fixtures/expected from the reference

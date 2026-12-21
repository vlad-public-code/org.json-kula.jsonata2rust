'use strict';
// Runs benches/fixtures/cases.json on a JS JSONata implementation and prints JSON with the median
// ns per evaluation. Libraries:
//   --lib ref    the reference `jsonata` (path of its `src/jsonata.js` in JSONATA_REF; default: a jsonata
//                checkout at ../../js/jsonata relative to this repository)
//   --lib j2js   jsonata2js (path of its `src` in JSONATA2JS; default ../../js/jsonata2js/src relative to this repository)
// Per case: compile once (timed separately), then
//   eval  = evaluate() on the already parsed JS object            (comparable to "evaluation only")
//   e2e   = JSON.parse(text) + evaluate() + JSON.stringify(result) (comparable to "end to end")
// The answer is checked against fixtures/expected/<case>.json first (generated with the reference
// implementation via --write-expected); a mismatch is reported and the case is NOT timed.
// --emit-dir D writes each result as compact JSON (byte comparison, scripts/cross_port_check.js); --no-time skips timing.
// Usage: node bench_js.js --lib ref|j2js [--out file.json] [--only substr] [--sample-ms 50] [--samples 15]
//        node bench_js.js --lib ref --write-expected
const fs = require('fs'), path = require('path'), assert = require('assert');
const argv = process.argv.slice(2);
const opt = (n, d) => { const i = argv.indexOf('--' + n); return i < 0 ? d : (argv[i + 1] === undefined || argv[i + 1].startsWith('--') ? true : argv[i + 1]); };
const lib = opt('lib', 'ref'), only = opt('only', null), sampleMs = Number(opt('sample-ms', 50)), nSamples = Number(opt('samples', 15));
const fx = path.join(__dirname, '..', 'fixtures');
const repo = path.join(__dirname, '..', '..');
const cases = JSON.parse(fs.readFileSync(path.join(fx, 'cases.json'), 'utf8'));

let compile, version;
if (lib === 'ref') {
  const p = process.env.JSONATA_REF || path.resolve(repo, '..', '..', 'js', 'jsonata', 'src', 'jsonata.js');
  const jsonata = require(p);
  version = 'jsonata ' + require(path.join(path.dirname(p), '..', 'package.json')).version;
  compile = (e) => { const x = jsonata(e); return (input) => x.evaluate(input); }; // returns a Promise
} else if (lib === 'j2js') {
  const p = process.env.JSONATA2JS || path.resolve(repo, '..', '..', 'js', 'jsonata2js', 'src');
  const j2js = require(p);
  version = 'jsonata2js ' + require(path.join(p, '..', 'package.json')).version;
  compile = (e) => { const x = j2js.compile(e); return (input) => x.evaluate(input); };
} else throw new Error('--lib ref|j2js');

const nowNs = () => process.hrtime.bigint();
const median = (a) => { const s = [...a].sort((x, y) => x - y); const m = s.length >> 1; return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2; };

async function timeIt(fn) { // median ns per call over nSamples samples of ~sampleMs each
  let n = 1;
  // warm-up + calibrate
  const warmEnd = Date.now() + 300;
  while (Date.now() < warmEnd) await fn();
  for (;;) {
    const t0 = nowNs(); for (let i = 0; i < n; i++) await fn(); const dt = Number(nowNs() - t0) / 1e6;
    if (dt >= sampleMs / 2 || n > 1e7) { n = Math.max(1, Math.round(n * sampleMs / Math.max(dt, 0.001))); break; }
    n *= 4;
  }
  const per = [];
  for (let s = 0; s < nSamples; s++) {
    const t0 = nowNs(); for (let i = 0; i < n; i++) await fn(); per.push(Number(nowNs() - t0) / n);
  }
  return { median_ns: median(per), min_ns: Math.min(...per), iters_per_sample: n, samples: per.length };
}

(async () => {
  const out = { lib: version, node: process.version, date: new Date().toISOString(), results: [] };
  for (const c of cases) {
    if (typeof only === 'string' && !c.id.includes(only)) continue;
    const expr = c.expr_file ? fs.readFileSync(path.join(fx, c.expr_file), 'utf8') : c.expr;
    const text = fs.readFileSync(path.join(fx, 'inputs', c.input + '.json'), 'utf8');
    const input = JSON.parse(text);
    const expFile = path.join(fx, 'expected', c.id.replace('/', '__') + '.json');
    const rec = { case: c.id, group: c.group };
    try {
      const t0 = nowNs(); let ev; for (let i = 0; i < 20; i++) ev = compile(expr); rec.compile_ns = Number(nowNs() - t0) / 20;
      const res = await ev(input);
      const got = res === undefined ? undefined : JSON.stringify(res);
      if (opt('write-expected', false)) { fs.writeFileSync(expFile, got === undefined ? '' : got); rec.wrote = true; out.results.push(rec); continue; }
      const exp = fs.existsSync(expFile) ? fs.readFileSync(expFile, 'utf8') : null;
      if (exp === null) { rec.error = 'no expected file'; out.results.push(rec); continue; }
      try { assert.deepStrictEqual(got === undefined ? undefined : JSON.parse(got), exp === '' ? undefined : JSON.parse(exp)); rec.match = true; }
      catch (e) { rec.match = false; rec.error = 'output differs from expected'; out.results.push(rec); console.error('MISMATCH', c.id); continue; }
      if (typeof opt('emit-dir', null) === 'string') fs.writeFileSync(path.join(opt('emit-dir'), c.id.replace('/', '__') + '.json'), got === undefined ? '' : got);
      if (opt('no-time', false)) { out.results.push(rec); continue; }
      let sink = 0;
      Object.assign(rec, Object.fromEntries(Object.entries(await timeIt(async () => { const r = await ev(input); sink ^= r === undefined ? 0 : 1; })).map(([k, v]) => ['eval_' + k, v])));
      Object.assign(rec, Object.fromEntries(Object.entries(await timeIt(async () => { const r = await ev(JSON.parse(text)); const s = JSON.stringify(r); sink ^= s ? s.length : 0; })).map(([k, v]) => ['e2e_' + k, v])));
      rec.sink = sink;
    } catch (e) { rec.error = String(e && e.message || e); }
    out.results.push(rec);
    console.error(rec.case, rec.eval_median_ns ? (rec.eval_median_ns / 1000).toFixed(1) + ' us' : rec.error || '');
  }
  const o = opt('out', null);
  if (typeof o === 'string') fs.writeFileSync(o, JSON.stringify(out, null, 1)); else console.log(JSON.stringify(out, null, 1));
})();

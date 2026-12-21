// Merges the criterion slices of a sliced run into one Rust-only comparison table:
// jsonata2rust (Document / serde_json) vs jsonata-core vs jsonata 0.0.0.
// usage: node scripts/rust_comparison.js <out.md> <slice dir>... [--fallback <dir>]
// A later slice wins over an earlier one; --fallback supplies jsonata figures the slices skipped.
const fs = require('fs'), path = require('path');
const args = process.argv.slice(2);
const out = args.shift();
let fb = null;
const dirs = [];
for (let i = 0; i < args.length; i++) args[i] === '--fallback' ? (fb = args[++i]) : dirs.push(args[i]);

function load(dir, data, excl) {
  const c = path.join(dir, 'criterion');
  if (fs.existsSync(c)) for (const g of fs.readdirSync(c)) {
    const gid = g.replace('.', '/');
    for (const m of fs.readdirSync(path.join(c, g))) {
      const f = path.join(c, g, m, 'new', 'estimates.json');
      if (!fs.existsSync(f)) continue;
      (data[gid] ??= {})[m] = JSON.parse(fs.readFileSync(f)).median.point_estimate; // ns
    }
  }
  const mf = path.join(dir, 'comparison_meta.json');
  if (fs.existsSync(mf)) for (const e of JSON.parse(fs.readFileSync(mf)).excluded || [])
    excl[e.subject + '|' + e.case] = e.reason;
}
const data = {}, excl = {}, fdata = {}, fexcl = {};
dirs.forEach(d => load(d, data, excl));
if (fb) load(fb, fdata, fexcl);

const fmt = ns => ns == null ? null : ns < 1e3 ? ns.toFixed(0) + ' ns' : ns < 1e6 ? (ns / 1e3).toFixed(ns < 1e4 ? 2 : 1) + ' us'
  : ns < 1e9 ? (ns / 1e6).toFixed(ns < 1e7 ? 2 : 1) + ' ms' : (ns / 1e9).toFixed(2) + ' s';
const ratio = (a, b) => a == null || b == null ? '-' : (a / b >= 10 ? (a / b).toFixed(0) : (a / b).toFixed(1)) + 'x';
const cases = Object.keys(data);

function table(kind) {
  const m = { eval: ['jsonata2rust.eval.doc', 'jsonata2rust.eval.serde', 'jsonata-core.eval', 'jsonata.eval'],
              e2e: ['jsonata2rust.e2e.doc', 'jsonata2rust.e2e.serde', 'jsonata-core.e2e', 'jsonata.e2e'] }[kind];
  let s = '| case | jsonata2rust (Document) | jsonata2rust (serde_json) | jsonata-core | jsonata 0.0.0 | jsonata-core / ours | jsonata / ours |\n|---|---|---|---|---|---|---|\n';
  const logs = { core: [], js: [] };
  for (const c of cases) {
    const d = data[c];
    const ours = d[m[0]], serde = d[m[1]], core = d[m[2]];
    let js = d[m[3]], note = '';
    if (js == null && fdata[c]?.[m[3]] != null) { js = fdata[c][m[3]]; note = ' *'; }
    const ex = excl['jsonata|' + c] || fexcl['jsonata|' + c];
    const jsCell = js != null ? fmt(js) + note : ex ? 'excl.' : 'n/a';
    s += `| ${c} | ${fmt(ours) ?? '-'} | ${fmt(serde) ?? '-'} | ${fmt(core) ?? '-'} | ${jsCell} | ${ratio(core, ours)} | ${ratio(js, ours)} |\n`;
    if (ours && core) logs.core.push(Math.log(core / ours));
    if (ours && js) logs.js.push(Math.log(js / ours));
  }
  const gm = a => a.length ? Math.exp(a.reduce((x, y) => x + y, 0) / a.length).toFixed(1) + 'x over ' + a.length + ' cases' : '-';
  s += `\nGeometric mean of the slowdown relative to jsonata2rust (Document): jsonata-core ${gm(logs.core)}; jsonata 0.0.0 ${gm(logs.js)} (only cases it can run).\n`;
  return s;
}
let md = '### Rust implementations, evaluation only (median per evaluation, input already parsed)\n\n' + table('eval') +
  '\n### Rust implementations, end to end (JSON text to JSON text)\n\n' + table('e2e') +
  '\n`excl.` = the crate cannot run the case or gives another answer (reasons below); `n/a` = not measured. `*` = figure from the fallback run, not the sliced run.\n\n#### Exclusions of `jsonata` 0.0.0\n\n';
const reasons = {};
const short = r => r.split('\n')[0].replace(/\s*\{\s*$/, '');
for (const [k, v] of Object.entries({ ...fexcl, ...excl })) if (k.startsWith('jsonata|')) (reasons[short(v).replace(/@ \d+/, '@ N')] ??= []).push(k.slice(8));
for (const [r, cs] of Object.entries(reasons)) md += `* ${r}: ${cs.join(', ')}\n`;
fs.writeFileSync(out, md);
console.log(md);

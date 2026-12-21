'use strict';
// Builds the baseline tables from raw outputs.
//   node scripts/summarize_baselines.js <resultsDir> [criterionDir]
// Reads in <resultsDir>: js_reference.json, js_jsonata2js.json, java_port.json (any may be missing),
// comparison_meta.json and criterion/ (a copy of target/criterion; or pass criterionDir).
// Writes <resultsDir>/summary.md and summary.json. All numbers are medians per evaluation.
const fs = require('fs'), path = require('path');
const dir = path.resolve(process.argv[2] || '.');
const critDir = process.argv[3] ? path.resolve(process.argv[3]) : path.join(dir, 'criterion');
const read = (f) => { try { return JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8')); } catch (e) { return null; } };
const cases = JSON.parse(fs.readFileSync(path.join(__dirname, '..', 'benches', 'fixtures', 'cases.json'), 'utf8'));
const js = { ref: read('js_reference.json'), j2js: read('js_jsonata2js.json'), java: read('java_port.json') };
const meta = read('comparison_meta.json');

function crit(caseId, fn) { // median ns from criterion's estimates
  const p = path.join(critDir, caseId.replace('/', '.'), fn, 'new', 'estimates.json');
  try { return JSON.parse(fs.readFileSync(p, 'utf8')).median.point_estimate; } catch (e) { return null; }
}
function port(lib, caseId, key) {
  const r = js[lib] && js[lib].results.find((x) => x.case === caseId);
  return r && r[key] != null && !r.error ? r[key] : null;
}
const excl = (subject, caseId) => meta && meta.excluded.find((e) => e.subject === subject && e.case === caseId);
const fmt = (ns) => {
  if (ns == null) return '-';
  if (ns >= 1e6) return (ns / 1e6).toFixed(ns >= 1e8 ? 0 : 2) + ' ms';
  if (ns >= 1e3) return (ns / 1e3).toFixed(ns >= 1e5 ? 0 : 1) + ' us';
  return ns.toFixed(0) + ' ns';
};
const ratio = (a, b) => (a == null || b == null ? '-' : (a / b >= 10 ? (a / b).toFixed(0) : (a / b).toFixed(1)) + 'x');
const ours = meta && meta.ours_enabled;

const rows = cases.map((c) => {
  const r = { case: c.id, group: c.group };
  for (const [name, fn] of [['core', 'jsonata-core'], ['jsonata', 'jsonata']]) {
    r[name + '_eval'] = crit(c.id, fn + '.eval'); r[name + '_e2e'] = crit(c.id, fn + '.e2e');
    r[name + '_compile'] = crit(c.id, fn + '.compile');
    r[name + '_ingest'] = crit(c.id, fn + '.ingest'); r[name + '_serialise'] = crit(c.id, fn + '.serialise');
  }
  if (ours) {
    r.ours_eval_doc = crit(c.id, 'jsonata2rust.eval.doc'); r.ours_eval_serde = crit(c.id, 'jsonata2rust.eval.serde');
    r.ours_e2e_doc = crit(c.id, 'jsonata2rust.e2e.doc'); r.ours_e2e_serde = crit(c.id, 'jsonata2rust.e2e.serde');
  }
  r.js_ref_eval = port('ref', c.id, 'eval_median_ns'); r.js_ref_e2e = port('ref', c.id, 'e2e_median_ns');
  r.js_j2js_eval = port('j2js', c.id, 'eval_median_ns'); r.js_j2js_e2e = port('j2js', c.id, 'e2e_median_ns');
  r.java_eval = port('java', c.id, 'eval_median_ns'); r.java_e2e = port('java', c.id, 'e2e_median_ns');
  r.excluded = {};
  for (const s of ['jsonata', 'jsonata-core', 'jsonata2rust']) { const e = excl(s, c.id); if (e) r.excluded[s] = e.reason; }
  return r;
});

let md = '';
const table = (title, head, body) => { md += `\n### ${title}\n\n| ${head.join(' | ')} |\n|${head.map(() => '---').join('|')}|\n` + body.map((r) => '| ' + r.join(' | ') + ' |').join('\n') + '\n'; };

table('Evaluation only (median per evaluation; pre-parsed input where the implementation has one)',
  ['case', ...(ours ? ['jsonata2rust doc', 'jsonata2rust serde'] : []), 'jsonata-core', 'jsonata', 'Java port', 'jsonata2js', 'reference jsonata (JS)'],
  rows.map((r) => [r.case, ...(ours ? [fmt(r.ours_eval_doc), fmt(r.ours_eval_serde)] : []),
    r.excluded['jsonata-core'] ? 'excl.' : fmt(r.core_eval), r.excluded['jsonata'] ? 'excl.' : fmt(r.jsonata_eval),
    fmt(r.java_eval), fmt(r.js_j2js_eval), fmt(r.js_ref_eval)]));

table('End to end, JSON bytes to JSON bytes (median per evaluation)',
  ['case', ...(ours ? ['jsonata2rust doc', 'jsonata2rust serde'] : []), 'jsonata-core', 'jsonata', 'Java port', 'jsonata2js', 'reference jsonata (JS)'],
  rows.map((r) => [r.case, ...(ours ? [fmt(r.ours_e2e_doc), fmt(r.ours_e2e_serde)] : []),
    r.excluded['jsonata-core'] ? 'excl.' : fmt(r.core_e2e), r.excluded['jsonata'] ? 'excl.' : fmt(r.jsonata_e2e),
    fmt(r.java_e2e), fmt(r.js_j2js_e2e), fmt(r.js_ref_e2e)]));

table('Compile time (median) and ingest / serialise (Rust crates)',
  ['case', 'jsonata-core compile', 'jsonata compile', 'jsonata-core ingest', 'jsonata-core serialise'],
  rows.filter((r) => r.group !== 'micro' || true).map((r) => [r.case, fmt(r.core_compile), fmt(r.jsonata_compile), fmt(r.core_ingest), fmt(r.core_serialise)]));

table('Speed relative to jsonata-core, evaluation only (>1x = the other implementation is slower)',
  ['case', 'jsonata', 'Java port', 'jsonata2js', 'reference jsonata (JS)'],
  rows.map((r) => [r.case, ratio(r.jsonata_eval, r.core_eval), ratio(r.java_eval, r.core_eval), ratio(r.js_j2js_eval, r.core_eval), ratio(r.js_ref_eval, r.core_eval)]));

if (meta) {
  table('Heap probe (counting allocator): bytes live after compile / added by ingested input / peak during compile+ingest+evaluate+serialise',
    ['case', 'subject', 'compile retained', 'input retained', 'peak'],
    meta.memory.map((m) => [m.case, m.subject, fmt0(m.compile_retained), m.input_retained == null ? 'n/a' : fmt0(m.input_retained), fmt0(m.peak)]));
  md += '\n### Excluded cases (the implementation cannot run the case or gives a different answer)\n\n';
  md += meta.excluded.length ? meta.excluded.map((e) => `- ${e.subject} / ${e.case}: ${e.reason}`).join('\n') : '(none)';
  md += '\n';
}
function fmt0(b) { return b >= 1048576 ? (b / 1048576).toFixed(2) + ' MiB' : b >= 1024 ? (b / 1024).toFixed(1) + ' KiB' : b + ' B'; }

fs.writeFileSync(path.join(dir, 'summary.md'), md);
fs.writeFileSync(path.join(dir, 'summary.json'), JSON.stringify(rows, null, 1));
console.log(md);

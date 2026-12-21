// node analyze.js <runsDir> <old java_port.json> <old ratio final-500ms.json> <outDir>
const fs = require('fs');
const path = require('path');
const [runsDir, oldJavaF, oldOursF, outDir] = process.argv.slice(2);
const runs = [1, 2, 3].filter(r => fs.existsSync(path.join(runsDir, `java_port.run${r}.json`)) && fs.existsSync(path.join(runsDir, `ours.run${r}.json`)));
const med = a => { const s = [...a].sort((x, y) => x - y); const n = s.length; return n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2; };
const gm = a => Math.exp(a.reduce((s, x) => s + Math.log(x), 0) / a.length);
const fmt = ns => ns < 1000 ? `${ns.toFixed(0)} ns` : ns < 1e6 ? `${(ns / 1e3).toFixed(1)} us` : `${(ns / 1e6).toFixed(2)} ms`;
const J = runs.map(r => JSON.parse(fs.readFileSync(path.join(runsDir, `java_port.run${r}.json`))));
const O = runs.map(r => JSON.parse(fs.readFileSync(path.join(runsDir, `ours.run${r}.json`))));
const oldJ = JSON.parse(fs.readFileSync(oldJavaF)).results;
const oldO = JSON.parse(fs.readFileSync(oldOursF));
const cases = O[0].map(x => x.id);
const rows = [];
for (const id of cases) {
  const jr = J.map(j => j.results.find(x => x.case === id));
  const or = O.map(o => o.find(x => x.id === id));
  if (jr.some(x => !x) || or.some(x => !x)) { console.error('missing', id); continue; }
  const jMedRuns = jr.map(x => x.eval_median_ns), jMinRuns = jr.map(x => x.eval_min_ns);
  const oRuns = or.map(x => x.ours_s * 1e9), cRuns = or.map(x => x.jit_s * 1e9);
  const row = {
    id, match: jr.every(x => x.match),
    java: med(jMedRuns), javaMin: med(jMinRuns), ours: med(oRuns), jit: med(cRuns),
    jMedRuns, jMinRuns, oRuns, cRuns,
  };
  row.r = row.java / row.ours; row.rj = row.java / row.jit;
  row.rMin = row.javaMin / row.ours; row.rjMin = row.javaMin / row.jit;
  row.perRun = runs.map((_, k) => ({ r: jMedRuns[k] / oRuns[k], rj: jMedRuns[k] / cRuns[k] }));
  row.jSpread = Math.max(...jMedRuns) / Math.min(...jMedRuns);
  row.oSpread = Math.max(...oRuns) / Math.min(...oRuns);
  const oj = oldJ.find(x => x.case === id), oo = oldO.find(x => x.id === id);
  row.old = { java: oj.eval_median_ns, javaMin: oj.eval_min_ns, ours: oo.ours_s * 1e9, jit: oo.jit_s * 1e9 };
  row.oldR = row.old.java / row.old.ours; row.oldRj = row.old.java / row.old.jit;
  rows.push(row);
}
const G = {
  r: gm(rows.map(x => x.r)), rj: gm(rows.map(x => x.rj)), rMin: gm(rows.map(x => x.rMin)), rjMin: gm(rows.map(x => x.rjMin)),
  oldR: gm(rows.map(x => x.oldR)), oldRj: gm(rows.map(x => x.oldRj)),
  oldRMin: gm(rows.map(x => x.old.javaMin / x.old.ours)), oldRjMin: gm(rows.map(x => x.old.javaMin / x.old.jit)),
  perRun: runs.map((_, k) => ({ r: gm(rows.map(x => x.perRun[k].r)), rj: gm(rows.map(x => x.perRun[k].rj)) })),
  javaGmRuns: runs.map((_, k) => gm(rows.map(x => x.jMedRuns[k]))),
};
const wins = k => rows.filter(x => x[k] > 1).length;
const W = { r: wins('r'), rj: wins('rj'), rMin: wins('rMin'), rjMin: wins('rjMin'), oldR: wins('oldR'), oldRj: wins('oldRj') };
const d = (n, o) => `${o.toFixed(2)}x -> ${n.toFixed(2)}x`;
let md = `| case | Java 21 (jsonata-jvm-compiler) | jsonata2rust | jsonata2rust + Cranelift | Java / ours | Java / ours+Cranelift | 2026-12-19: Java / ours, ours+C | Java spread (max/min of 3 runs) |\n|---|---|---|---|---|---|---|---|\n`;
for (const x of rows) md += `| ${x.id} | ${fmt(x.java)} | ${fmt(x.ours)} | ${fmt(x.jit)} | ${x.r.toFixed(2)}x | ${x.rj.toFixed(2)}x | ${x.oldR.toFixed(2)}x, ${x.oldRj.toFixed(2)}x | ${x.jSpread.toFixed(2)} |\n`;
md += `| **geometric mean over ${rows.length} cases** | | | | **${G.r.toFixed(2)}x** | **${G.rj.toFixed(2)}x** | ${G.oldR.toFixed(2)}x, ${G.oldRj.toFixed(2)}x | |\n`;
const summary = { runs: runs.length, G, W, allMatch: rows.every(x => x.match), n: rows.length,
  javaLoses: rows.filter(x => x.r > 1).map(x => x.id), javaWins: rows.filter(x => x.r <= 1).map(x => `${x.id} ${x.r.toFixed(2)}x/${x.rj.toFixed(2)}x (${fmt(x.java)} vs ${fmt(x.ours)})`),
  javaWinsJit: rows.filter(x => x.rj <= 1).map(x => x.id),
  minWins: rows.filter(x => x.rMin <= 1).map(x => `${x.id} ${x.rMin.toFixed(2)}x`),
  bigMoves: rows.filter(x => x.r / x.oldR > 1.25 || x.r / x.oldR < 0.8).map(x => `${x.id}: ${d(x.r, x.oldR)} (Java ${fmt(x.old.java)}->${fmt(x.java)}, ours ${fmt(x.old.ours)}->${fmt(x.ours)})`),
  noisy: rows.filter(x => x.jSpread > 1.15 || x.oSpread > 1.15).map(x => `${x.id} java ${x.jSpread.toFixed(2)} ours ${x.oSpread.toFixed(2)}`),
  perCase: rows.map(x => ({ id: x.id, java_runs_ns: x.jMedRuns.map(v => +v.toFixed(1)), java_min_runs_ns: x.jMinRuns.map(v => +v.toFixed(1)), ours_runs_ns: x.oRuns.map(v => +v.toFixed(1)), jit_runs_ns: x.cRuns.map(v => +v.toFixed(1)), r: +x.r.toFixed(3), rj: +x.rj.toFixed(3), rMin: +x.rMin.toFixed(3), rjMin: +x.rjMin.toFixed(3) })),
};
fs.mkdirSync(outDir, { recursive: true });
fs.writeFileSync(path.join(outDir, 'vs-java.table.md'), md);
fs.writeFileSync(path.join(outDir, 'vs-java.summary.json'), JSON.stringify(summary, null, 2));
console.log(md);
const { perCase, ...rest } = summary;
console.log(JSON.stringify(rest, null, 2));

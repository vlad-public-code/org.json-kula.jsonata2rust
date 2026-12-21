'use strict';
// Cross-port check (SPEC 7): the shared fixture must produce BYTE-IDENTICAL compact JSON on every port.
// Reference bytes: benches/fixtures/expected/<case>.json (reference jsonata 2.2.2).
// Compares jsonata2js and the Java port (and jsonata2rust: run `cargo test --features conformance-tests --test cross_port`).
//   node scripts/cross_port_check.js [--only family]
// Paths of the other ports: JSONATA_REF, JSONATA2JS (see benches/ports/bench_js.js) and JSONATA_JAVA_REPO (the
// jsonata-jvm-compiler checkout; default ../../java/JSonata2Java relative to this repository).
const { execFileSync } = require('child_process'), fs = require('fs'), path = require('path'), os = require('os');
const root = path.join(__dirname, '..'), fx = path.join(root, 'benches', 'fixtures');
const only = process.argv.includes('--only') ? process.argv[process.argv.indexOf('--only') + 1] : 'family';
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'xport-'));
const javaRepo = process.env.JSONATA_JAVA_REPO || path.resolve(root, '..', '..', 'java', 'JSonata2Java');
const outs = {};
for (const lib of ['ref', 'j2js']) {
  const d = path.join(tmp, lib); fs.mkdirSync(d);
  execFileSync('node', [path.join(root, 'benches/ports/bench_js.js'), '--lib', lib, '--only', only, '--no-time', '--emit-dir', d, '--out', path.join(tmp, lib + '.json')], { stdio: 'ignore' });
  outs[lib] = d;
}
const build = path.join(root, 'benches/ports/java/out');
if (fs.existsSync(path.join(build, 'classpath.txt'))) {
  const jars = fs.readdirSync(path.join(javaRepo, 'target')).filter((f) => /^jsonata-jvm-compiler-.*\.jar$/.test(f) && !/sources|javadoc/.test(f));
  const cp = [path.join(javaRepo, 'target', jars[0]), fs.readFileSync(path.join(build, 'classpath.txt'), 'utf8').trim()].join(';');
  execFileSync('javac', ['-proc:none', '-d', build, '-cp', cp, path.join(root, 'benches/ports/java/PortBench.java')], { stdio: 'ignore' });
  const d = path.join(tmp, 'java'); fs.mkdirSync(d);
  execFileSync('java', ['-cp', build + ';' + cp, 'PortBench', fx, '--only', only, '--no-time', '--emit-dir', d, '--out', path.join(tmp, 'java.json')], { stdio: 'ignore' });
  outs.java = d;
}
let bad = 0;
for (const f of fs.readdirSync(path.join(fx, 'expected')).filter((f) => f.replace('__', '/').startsWith(only))) {
  const exp = fs.readFileSync(path.join(fx, 'expected', f));
  for (const [lib, d] of Object.entries(outs)) {
    const got = fs.existsSync(path.join(d, f)) ? fs.readFileSync(path.join(d, f)) : null;
    const same = got && Buffer.compare(exp, got) === 0;
    if (!same) bad++;
    console.log(`${same ? 'IDENTICAL' : 'DIFFERENT'}  ${lib.padEnd(5)} ${f}`);
  }
}
process.exit(bad ? 1 : 0);

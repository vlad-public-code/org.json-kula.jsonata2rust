<#
.SYNOPSIS
  Runs the baseline benchmarks (SPEC 8 / 8.1) on this machine and stores the raw outputs under
  benches/results/<date>/ .

.DESCRIPTION
  1. JS: reference `jsonata` and `jsonata2js` on benches/fixtures/cases.json  (benches/ports/bench_js.js)
  2. Java: jsonata-jvm-compiler port on the same cases                        (benches/ports/java/PortBench.java)
  3. Rust: criterion comparison of `jsonata` 0.0.0 and `jsonata-core` 2.2.14 (and jsonata2rust with -Ours)
  4. conformance scores of the two crates (tests/crates_conformance.rs)
  5. summary tables                                                         (scripts/summarize_baselines.js)

  Close other heavy programs first; the numbers are wall-clock medians.

.PARAMETER Date     Result folder name (default: today, yyyy-MM-dd)
.PARAMETER Skip     Any of: js, java, rust, conformance
.PARAMETER Ours     Also benchmark jsonata2rust (cargo feature `conformance-tests`; needs the evaluator)
.PARAMETER Cases    Comma separated substrings restricting the Rust benchmark cases
.PARAMETER JavaRepo Path of the jsonata-jvm-compiler (JSonata2Java) checkout (default: $env:JSONATA_JAVA_REPO, else
                    ..\..\java\JSonata2Java relative to this repository). The JS ports are located through
                    $env:JSONATA_REF and $env:JSONATA2JS, see benches/ports/README.md.
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\run_baselines.ps1
#>
param(
  [string]$Date = (Get-Date -Format 'yyyy-MM-dd'),
  [string[]]$Skip = @(),
  [switch]$Ours,
  [string]$Cases = '',
  [string]$JavaRepo = ''
)
$ErrorActionPreference = 'Continue'  # native tools write progress to stderr; do not turn that into errors
$root = Split-Path -Parent $PSScriptRoot
if (-not $JavaRepo) {
  $JavaRepo = if ($env:JSONATA_JAVA_REPO) { $env:JSONATA_JAVA_REPO } else { Join-Path $root '..\..\java\JSonata2Java' }
}
Set-Location $root
$out = Join-Path $root "benches\results\$Date"
New-Item -ItemType Directory -Force $out | Out-Null

# --- machine / toolchain header -----------------------------------------------------------------
$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
$ram = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)
$os = (Get-CimInstance Win32_OperatingSystem).Caption + ' ' + (Get-CimInstance Win32_OperatingSystem).Version
@(
  "date: $Date",
  "cpu: $cpu",
  "ram_gb: $ram",
  "os: $os",
  "rustc: $(rustc -V)",
  "cargo: $(cargo -V)",
  "node: $(node -v)",
  "java: $((java -version 2>&1 | Select-Object -First 1))"
) | Set-Content (Join-Path $out 'machine.txt')
Get-Content (Join-Path $out 'machine.txt')

# --- JS ports -----------------------------------------------------------------------------------
if ($Skip -notcontains 'js') {
  node benches\ports\bench_js.js --lib ref  --out (Join-Path $out 'js_reference.json') 2> (Join-Path $out 'js_reference.log')
  node benches\ports\bench_js.js --lib j2js --out (Join-Path $out 'js_jsonata2js.json') 2> (Join-Path $out 'js_jsonata2js.log')
}

# --- Java port ----------------------------------------------------------------------------------
if ($Skip -notcontains 'java') {
  $build = Join-Path $root 'benches\ports\java\out'
  New-Item -ItemType Directory -Force $build | Out-Null
  $cpFile = Join-Path $build 'classpath.txt'
  if (-not (Test-Path $cpFile)) {
    Push-Location $JavaRepo
    mvn -q -o dependency:build-classpath "-Dmdep.outputFile=$cpFile" "-Dmdep.includeScope=runtime"
    Pop-Location
  }
  $jar = Get-ChildItem (Join-Path $JavaRepo 'target') -Filter 'jsonata-jvm-compiler-*.jar' | Where-Object { $_.Name -notmatch 'sources|javadoc' } | Sort-Object LastWriteTime -Descending | Select-Object -First 1
  $cp = $jar.FullName + ';' + (Get-Content $cpFile -Raw).Trim()
  javac -proc:none -d $build -cp $cp benches\ports\java\PortBench.java
  java "-Dportbench.libversion=$($jar.Name)" -Xms512m -Xmx2g -cp "$build;$cp" PortBench (Join-Path $root 'benches\fixtures') --out (Join-Path $out 'java_port.json') 2> (Join-Path $out 'java_port.log')
}

# --- Rust comparison ----------------------------------------------------------------------------
if ($Skip -notcontains 'rust') {
  if (Test-Path target\criterion) { Remove-Item -Recurse -Force target\criterion }
  $env:J2R_META_OUT = (Join-Path $out 'comparison_meta.json')
  if ($Cases) { $env:J2R_BENCH_CASES = $Cases }
  $feat = @(); if ($Ours) { $feat = @('--features', 'conformance-tests') }
  cargo bench --bench comparison @feat 2>&1 | Tee-Object (Join-Path $out 'comparison.log')
  Remove-Item Env:\J2R_META_OUT; Remove-Item Env:\J2R_BENCH_CASES -ErrorAction SilentlyContinue
  # keep only the estimates (raw criterion output) alongside the summary
  $dst = Join-Path $out 'criterion'
  if (Test-Path $dst) { Remove-Item -Recurse -Force $dst }
  Get-ChildItem target\criterion -Recurse -Filter 'estimates.json' | Where-Object { $_.FullName -match '\\new\\' } | ForEach-Object {
    $rel = $_.FullName.Substring((Resolve-Path target\criterion).Path.Length)
    $to = Join-Path $dst $rel
    New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
    Copy-Item $_.FullName $to
  }
}

# --- Conformance context ------------------------------------------------------------------------
if ($Skip -notcontains 'conformance') {
  cargo test --release --test crates_conformance -- --adapter all --list-failures 2>&1 | Tee-Object (Join-Path $out 'conformance_crates.txt')
  Copy-Item target\conformance\*.json $out -ErrorAction SilentlyContinue
}

node scripts\summarize_baselines.js $out | Out-Null
Write-Host "Results in $out (summary.md, summary.json)"

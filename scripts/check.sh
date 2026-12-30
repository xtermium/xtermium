#!/bin/sh
# Every check there is, in stages. Nothing here runs on GitHub: a pull request is checked by who opens it.
#   sh scripts/check.sh               static and functional: before any pull request
#   sh scripts/check.sh all           every stage (an hour or more, most of it fuzzing and mutants)
#   sh scripts/check.sh <stage>...    some of: static functional coverage mutants security fuzz performance release
# Coverage, Miri and fuzzing need Linux: on Windows and macOS they run in Docker (checks/Dockerfile). A stage
# that can't run says so and why; it never counts as passed. FUZZ_SECONDS is each fuzz target's time (60).
# Tools: cargo install --locked cargo-machete cargo-audit cargo-deny cargo-mutants
cd "$(dirname "$0")/.." || exit 2
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target/work}"
report=""
failed=0

# run <name> <command>...: runs it, shows its output when it fails, and notes how it went.
run() {
  name=$1
  shift
  printf '%s ... ' "$name"
  log=$(mktemp)
  if "$@" >"$log" 2>&1; then
    echo ok
    report="$report\n  ok       $name"
  else
    echo FAILED
    tail -n 60 "$log"
    report="$report\n  FAILED   $name"
    failed=1
  fi
  rm -f "$log"
}
skip() {
  echo "$1 ... skipped: $2"
  report="$report\n  skipped  $1: $2"
}
in_dir() { (cd "$1" && shift && "$@"); }
# The number kept under <name> in checks/baselines.txt.
kept() { sed -n "s/^$1 //p" checks/baselines.txt | tr -d '\r'; }

# Main isn't formatted as rustfmt would (CONTRIBUTING.md: don't reformat what you didn't touch), so what
# counts is that a change adds no more places. Lower the number in checks/baselines.txt as it falls.
formatted() {
  # (Not checks/, whose files name some of the app's own: rustfmt would count, and change, those too.)
  now=$( (cargo fmt --check; cd rdp && cargo fmt --check) 2>/dev/null | grep -c '^Diff in')
  echo "$now places rustfmt would change, $(kept fmt) before"
  [ "$now" -le "$(kept fmt)" ]
}

static() {
  run "rustfmt: no more places than before" formatted
  run "svelte-check" npm run check
  run "clippy: app" cargo clippy --all-targets --locked -- -D clippy::correctness -D clippy::suspicious
  run "clippy: RDP helper" in_dir rdp cargo clippy --all-targets --locked -- -D clippy::correctness -D clippy::suspicious
  run "clippy: checks" in_dir checks cargo clippy --all-targets --locked -- -D warnings
  run "cargo machete: unused dependencies" cargo machete --skip-target-dir .
}

functional() {
  run "UI tests" npm test
  run "tests: app" cargo test --locked
  run "tests: RDP helper" in_dir rdp cargo test --locked
  run "property tests" in_dir checks cargo test --locked
  # Its own folder: the flag would have everything else built again.
  run "loom: every order of the shared memory's turns" in_dir checks env RUSTFLAGS="--cfg loom" CARGO_TARGET_DIR="$CARGO_TARGET_DIR/loom" cargo test --locked --release --test turn
}

# linux <command>: in checks/Dockerfile's image, or right here on Linux with the tools installed.
linux() {
  if [ "$(uname -s)" = Linux ] && [ -z "${CHECK_DOCKER:-}" ]; then
    sh -c "$1"
    return
  fi
  here=$(pwd -W 2>/dev/null || pwd)
  docker build -q -t xtermium-checks checks/ && MSYS_NO_PATHCONV=1 docker run --rm -v "$here:/repo" \
    -v xtermium-checks-target:/target -v xtermium-checks-registry:/usr/local/cargo/registry \
    -e CARGO_TARGET_DIR=/target -e "FUZZ_SECONDS=${FUZZ_SECONDS:-60}" xtermium-checks sh -c "$1"
}
has_linux() { [ "$(uname -s)" = Linux ] || docker info >/dev/null 2>&1; }

# Of the app's own tests: how many of its lines they run. Some fail in a container (no keychain, no
# display: docs/QA.md), which counts for nothing here.
covered() {
  [ -d dist ] || npm run build || return 1
  linux '
    helper=binaries/xtermium-rdp-$(rustc -vV | sed -n "s/host: //p")
    mkdir -p binaries; [ -s "$helper" ] || { : > "$helper"; trap "rm -f $helper" EXIT INT TERM; }
    cargo llvm-cov --locked --summary-only --ignore-run-fail --ignore-filename-regex "(patches|registry)" --json --output-path /tmp/cov.json || exit 1
    sed "s/.*\"totals\"//; s/.*\"lines\":{[^}]*\"percent\":\([0-9]*\).*/lines covered: \1/" /tmp/cov.json' | tee "$CARGO_TARGET_DIR/coverage.txt"
  now=$(sed -n 's/^lines covered: //p' "$CARGO_TARGET_DIR/coverage.txt")
  [ -n "$now" ] || return 1
  echo "$now% of the app's lines, $(kept coverage)% before"
  [ "$now" -ge "$(kept coverage)" ]
}

coverage() {
  if has_linux; then run "coverage: no lower than before" covered; else skip "coverage" "needs Docker"; fi
}

# Changes the encryption in small ways: a change no test notices fails. In a tree of its own, of what is
# committed: a run cut short would else leave its last change in the working one.
mutated() {
  git diff --quiet HEAD -- src/vault.rs || { echo "src/vault.rs has changes: commit them first"; return 1; }
  tree="$CARGO_TARGET_DIR/mutants-tree"
  git worktree remove --force "$tree" 2>/dev/null
  git worktree add --detach "$tree" HEAD && cp -r binaries dist "$tree/" || return 1
  # (Excluded, as they change nothing: a file with nothing but its head is refused a line later, and the two
  # halves of a byte have no bit in common.)
  (cd "$tree" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR/mutants" cargo mutants --in-place --no-shuffle -f src/vault.rs \
    --exclude-re 'replace < with <= in (export_)?open|replace . with \^ in unhex' --output "$CARGO_TARGET_DIR" -- --bin xtermium vault)
  went=$?
  git worktree remove --force "$tree"
  return $went
}
mutants() { run "mutants: vault.rs" mutated; }

security() {
  run "cargo audit: app" cargo audit
  run "cargo audit: RDP helper" in_dir rdp cargo audit
  run "npm audit" npm audit --omit=dev
  run "cargo deny: app" cargo deny --config deny.toml check
  run "cargo deny: RDP helper" cargo deny --manifest-path rdp/Cargo.toml --config deny.toml check
  if has_linux; then
    # (Not what needs a network; what derives keys leaves itself out. Half an hour is many times what it takes.)
    run "Miri: undefined behaviour" linux 'cd checks && PROPTEST_CASES=16 MIRIFLAGS=-Zmiri-disable-isolation \
      timeout 1800 cargo +nightly miri test --lib --test properties -- --skip talks_to --skip tries_every'
  else
    skip "Miri" "needs Docker"
  fi
}

fuzz() {
  has_linux || { skip "fuzzing" "needs Docker"; return; }
  for t in picture messages telnet; do
    # What it finds is left in checks/fuzz/artifacts; what it learned, in the corpus, for the next run.
    run "fuzz: $t" linux "cd checks && mkdir -p fuzz/corpus/$t && cargo +nightly fuzz run $t -- -max_total_time=\$FUZZ_SECONDS -rss_limit_mb=4096"
  done
}

# Against the last run on this computer; the first has nothing to compare with. Nothing else should be busy.
timed() {
  log=$(mktemp)
  (cd checks && cargo bench --locked --bench speed) 2>&1 | tee "$log"
  slower=$(grep -c 'Performance has regressed' "$log")
  timed_all=$(grep -c 'time:' "$log")
  rm -f "$log"
  [ "$timed_all" -gt 0 ] && [ "$slower" -eq 0 ]
}
performance() { run "criterion: nothing slower than the last run" timed; }

release() {
  run "build" npm run tauri build -- --debug --no-bundle
  case "$(uname -s)" in
    MINGW* | MSYS*) run "end to end: the app itself" node scripts/e2e.mjs "$CARGO_TARGET_DIR/debug/xtermium.exe" ;;
    *) skip "end to end" "drives WebView2, so Windows only" ;;
  esac
  skip "the other systems' builds" "nightly.yml builds all three every night; one now: gh workflow run nightly.yml"
}

[ $# -gt 0 ] || set -- static functional
[ "$1" != all ] || set -- static functional coverage mutants security fuzz performance release
for stage in "$@"; do
  case "$stage" in
    static | functional | coverage | mutants | security | fuzz | performance | release) echo "== $stage"; "$stage" ;;
    *) echo "no stage $stage"; exit 2 ;;
  esac
done
printf "\n$report\n" | sed '/^$/d'
exit $failed

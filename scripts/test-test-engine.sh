#!/usr/bin/env bash
# Tests scripts/test-engine.sh with a stand-in for cargo, so nothing is built.
#
#   bash scripts/test-test-engine.sh
#
# Needs bash and python3. CI runs it (.github/workflows/check.yml).
set -uo pipefail
script=${SCRIPT:-$(cd "$(dirname "$0")" && pwd)/test-engine.sh}
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/target/debug/deps"

# Three crates and twelve test programs (two batches). What matches $BREAK fails. With $SLOW it
# sleeps that many seconds before it answers.
cat >"$tmp/bin/cargo" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = metadata ]; then
  exec python3 -c '
import json
crates = [("a", {}), ("b", {"test-support": []}), ("c", {})]
packages = [{"name": n, "features": f, "targets": []} for n, f in crates]
programs = [{"name": "t%02d" % i, "kind": ["test"]} for i in range(12)]
print(json.dumps({"packages": packages + [{"name": "engine", "features": {}, "targets": programs}]}))'
fi
echo "$*" >>"$CALLS"
[ -z "${SLOW:-}" ] || sleep "$SLOW"
if [[ -n "$BREAK" && "$*" == *"$BREAK"* ]]; then
  echo 'test some::thing ... FAILED'
  echo 'test result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out'
  exit 101
fi
echo 'test result: ok. 5 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out'
EOF
chmod +x "$tmp/bin/cargo"
# A log that can't be written, as on a full disk: every file mktemp names is in a missing folder.
mkdir "$tmp/no-log" "$tmp/no-temp"
printf '#!/bin/sh\necho "%s/missing/log"\n' "$tmp" >"$tmp/no-log/mktemp"
printf '#!/bin/sh\nexit 1\n' >"$tmp/no-temp/mktemp"
chmod +x "$tmp/no-log/mktemp" "$tmp/no-temp/mktemp"

# What the system says is left: 12 GB of memory and swap, or 390 MB. A `df` that answers with the
# numbers of $DF_LEFT in turn, the last one again and again: in MB for `-Pm`, in KB otherwise.
printf 'MemTotal: 16000000 kB\nMemAvailable: 8388608 kB\nSwapFree: 4194304 kB\n' >"$tmp/plenty"
printf 'MemTotal: 16000000 kB\nMemAvailable: 300000 kB\nSwapFree: 100000 kB\n' >"$tmp/little"
mkdir "$tmp/df" "$tmp/late"
cat >"$tmp/df/df" <<'EOF2'
#!/usr/bin/env bash
n=$(cat "$DF_COUNT" 2>/dev/null) || n=0
echo $((n + 1)) >"$DF_COUNT"
read -r -a left <<<"$DF_LEFT"
[ "$n" -lt "${#left[@]}" ] || n=$((${#left[@]} - 1))
mb=${left[n]}
[ "$1" = -Pm ] || mb=$((mb * 1024))
printf 'Filesystem 1048576-blocks Used Available Capacity Mounted on\n/dev/made-up 100000 1 %s 1%% /\n' "$mb"
EOF2
# A `timeout` that has another name for its first half second, as while the shell is still
# starting it: the watch's first signal finds no `timeout`.
cat >"$tmp/late/timeout" <<'EOF2'
#!/usr/bin/env bash
echo waiting >"/proc/$$/comm" 2>/dev/null
sleep 0.5
exec "$REAL_TIMEOUT" "$@"
EOF2
chmod +x "$tmp/df/df" "$tmp/late/timeout"
export REAL_TIMEOUT DF_COUNT=$tmp/df-count
REAL_TIMEOUT=$(command -v timeout)

passed=0 failed=0
# check NAME STATUS RUNS TEXT BREAK PATHS ARGUMENTS...: the script ends with STATUS after RUNS cargo
# runs (`-`: any number), and TEXT is in its summary or in the cargo commands. $SAID, when set, is
# in what the script printed, and $ABSENT is neither there nor in the summary.
check() {
  local name=$1 want=$2 runs=$3 text=$4 break=$5 paths=$6 status=0 ran
  shift 6
  : >"$tmp/calls"; : >"$tmp/summary"; rm -f "$tmp/df-count"
  PATH=${paths:+$tmp/$paths:}$tmp/bin:$PATH BREAK=$break CALLS=$tmp/calls CARGO_TARGET_DIR=$tmp/target \
    GITHUB_STEP_SUMMARY=$tmp/summary bash "$script" "$@" >"$tmp/out" 2>&1 || status=$?
  ran=$(grep -c '' "$tmp/calls")
  if [ "$status" = "$want" ] && { [ "$runs" = - ] || [ "$ran" = "$runs" ]; } &&
    { [ -z "$text" ] || cat "$tmp/summary" "$tmp/calls" | grep -qF -- "$text"; } &&
    { [ -z "${SAID:-}" ] || grep -qF -- "$SAID" "$tmp/out"; } &&
    { [ -z "${ABSENT:-}" ] || ! cat "$tmp/summary" "$tmp/out" | grep -qF -- "$ABSENT"; }; then
    passed=$((passed + 1)); echo "ok   $name"
  else
    failed=$((failed + 1))
    echo "FAIL $name: status $status, $ran runs; wanted $want, $runs and \"$text\"${SAID:+, said \"$SAID\"}${ABSENT:+, without \"$ABSENT\"}"
  fi
}
# also NAME COMMAND...: COMMAND holds for what the last check's script printed ($tmp/out).
also() {
  local name=$1
  shift
  if "$@" <"$tmp/out" >/dev/null 2>&1; then
    passed=$((passed + 1)); echo "ok   $name"
  else
    failed=$((failed + 1)); echo "FAIL $name"
  fi
}

check 'all crates pass' 0 3 '| 15 | 0 | 3 |' '' '' crates
check 'a crate gets its test-support feature' 0 3 '-p b --features=test-support' '' '' crates
check 'a failed crate is named and the next ones run' 1 3 'cargo test -p a (status 101)' '-p a' '' crates
check 'a failed batch is named and the next one runs' 1 4 '--test=t09 (status 101)' '--test=t00' '' engine 1/1
check 'a failure counts without a log' 1 3 'cargo test -p a (status 101)' '-p a' no-log crates
check 'a log that cannot be written is a failure' 1 3 'the counts are incomplete' '' no-log crates
check 'no temporary file: nothing runs' 1 0 '' '' no-temp crates
# Without a temporary file's name the script must not remove a file named after an empty one.
(cd "$tmp" && mkdir -p scripts && cp "$script" scripts/test-engine.sh && : >.new &&
  PATH=$tmp/no-temp:$tmp/bin:$PATH CALLS=$tmp/calls BREAK='' bash scripts/test-engine.sh crates >/dev/null 2>&1
  [ -e .new ]) && { passed=$((passed + 1)); echo "ok   no temporary file: nothing else is removed"; } ||
  { failed=$((failed + 1)); echo "FAIL no temporary file: nothing else is removed"; }
# The watch. TEST_ENGINE_MEMINFO sets what the system says of memory, DF_LEFT what `df` says.
least='The least that was left'
TEST_ENGINE_MEMINFO=$tmp/plenty DF_LEFT=9000 SAID="$least: 12288 MB of memory and swap, 9000 MB of disk" \
  check 'what was left is said after each run and in the summary' 0 3 \
  "$least: 12288 MB of memory and swap, 9000 MB of disk." '' df crates
TEST_ENGINE_MEMINFO=$tmp/plenty DF_LEFT='9000 7000 8000' SLOW=1 TEST_ENGINE_WATCH_SECONDS=0.2 \
  check 'the least of all readings counts' 0 3 "$least: 12288 MB of memory and swap, 7000 MB of disk." '' df crates
TEST_ENGINE_MEMINFO=$tmp/little SLOW=60 SAID='Stopped: 390 MB of memory and swap left' \
  check 'a run is stopped when memory runs out, and the next ones run' 1 3 \
  'cargo test -p c was stopped: 390 MB of memory and swap left' '' '' crates
also 'a stopped run names the processes with the most memory' \
  awk 'seen { ok = /^[0-9]+ [0-9]+ ./; exit } /^Stopped:/ { seen = 1 } END { exit !ok }'
TEST_ENGINE_MEMINFO=$tmp/little SLOW=60 check 'a stopped run has no result' 1 3 '| 0 | 0 | 0 |' '' '' crates
TEST_ENGINE_MEMINFO=$tmp/plenty DF_LEFT=500 SLOW=60 \
  check 'a run is stopped when the disk runs out' 1 3 'cargo test -p a was stopped: 500 MB of disk left' '' df crates
TEST_ENGINE_MEMINFO=$tmp/little DF_LEFT=500 SLOW=60 check 'both reasons are named' 1 3 \
  'was stopped: 390 MB of memory and swap left, 500 MB of disk left' '' df crates
TEST_ENGINE_MEMINFO=$tmp/plenty TEST_ENGINE_FLOOR_MB=20000 SLOW=60 check 'a higher limit stops earlier' 1 3 \
  'was stopped: 12288 MB of memory and swap left' '' '' crates
TEST_ENGINE_MEMINFO=$tmp/little TEST_ENGINE_FLOOR_MB=200 check 'a lower limit stops later' 0 3 '| 15 | 0 | 3 |' '' '' crates
TEST_ENGINE_MEMINFO=$tmp/little TEST_ENGINE_FLOOR_MB=0 ABSENT=$least \
  check 'a limit of 0 turns the watch off' 0 3 '| 15 | 0 | 3 |' '' '' crates
TEST_ENGINE_MEMINFO=$tmp/missing ABSENT=$least \
  check 'no watch where the system does not say what is left' 0 3 '| 15 | 0 | 3 |' '' '' crates
TEST_ENGINE_MEMINFO=$tmp/little SLOW=60 check 'a run that starts late is stopped too' 1 - '| 0 | 0 | 0 |' '' late crates
TEST_ENGINE_MEMINFO=$tmp/little SLOW=60 check 'a stop counts when its reason cannot be written' 1 3 \
  'cargo test -p a was stopped: too little memory or disk left' '' no-log crates

echo "test-test-engine.sh: $passed passed, $failed failed"
[ "$failed" = 0 ]

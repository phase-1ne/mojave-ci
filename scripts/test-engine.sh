#!/usr/bin/env bash
# The tests of every crate in the workspace, split over CI's jobs (.github/workflows/engine-tests.yml).
#
#   scripts/test-engine.sh crates       every crate except `engine`
#   scripts/test-engine.sh engine 2/4   the second of four parts of crates/engine/tests; the first
#                                       part has the crate's unit and documentation tests too
#
# Each test program of `engine` holds the whole engine, and all of them at once fill a GitHub
# runner's disk. So they are built and run ten at a time, and DELETED from the target folder after
# each ten. A failure doesn't stop what comes after it: the script ends with status 1 once all has run.
# The counts go to the job's summary (GITHUB_STEP_SUMMARY), or to the screen without one.
#
# A runner that runs out of memory or disk is lost, and its log with it. So on Linux a watch looks
# every five seconds at what is left. Under 1 GB of memory and swap together, or of disk, it lists
# the processes with the most memory and ends that `cargo test`, which then counts as failed. The
# least that was left goes to the summary. TEST_ENGINE_FLOOR_MB sets another limit, and 0 turns the
# watch off.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

usage() { echo "usage: $0 crates | engine <part>/<parts>" >&2; exit 2; }
part=0 parts=0
case "${1-} ${2-}" in
  'crates ') what='Every crate except engine' ;;
  'engine '[1-9]/[1-9])
    part=${2%/*} parts=${2#*/} what="engine, part $2"
    [ "$part" -le "$parts" ] || usage ;;
  *) usage ;;
esac

deps=${CARGO_TARGET_DIR:-target}/debug/deps
main=$$
log='' watched='' watcher=''
trap '[ -z "$watcher" ] || kill "$watcher" 2>/dev/null; rm -f "$log" ${watched:+"$watched" "$watched.new"}' EXIT
log=$(mktemp) || exit 1
watched=$(mktemp) || exit 1
failed=()  # in the shell, so that a full disk can't hide a failure

# What is left, in MB: memory and swap together, then the target folder's disk. Nothing where the
# system doesn't say (no /proc/meminfo: macOS).
floor=${TEST_ENGINE_FLOOR_MB:-1024}
meminfo=${TEST_ENGINE_MEMINFO:-/proc/meminfo}
least_memory='' least_disk=''
left() {
  local memory disk folder=$deps
  until [ -d "$folder" ]; do folder=$(dirname "$folder"); done
  memory=$(awk '/^(MemAvailable|SwapFree):/ { kb += $2; n++ } END { if (n == 2) print int(kb / 1024) }' "$meminfo" 2>/dev/null)
  disk=$(df -Pm "$folder" 2>/dev/null | awk 'NR == 2 { print $4 }')
  [ -n "$memory" ] && [ -n "$disk" ] && echo "$memory $disk"
}

# Runs beside one `cargo test`, from the reading that `run` took: writes the least that was left
# to $watched. When that is under the limit it ends the run and ends itself with status 99.
# `timeout` passes the signal on to cargo and to the test programs. `run` ends the watch with TERM.
watch() {
  local memory=$1 disk=$2 least_m=$1 least_d=$2 now why nap='' asked=''
  trap '[ -z "$nap" ] || kill "$nap" 2>/dev/null; exit 0' TERM
  while :; do
    [ "$least_m" -le "$memory" ] || least_m=$memory
    [ "$least_d" -le "$disk" ] || least_d=$disk
    why=''
    [ "$memory" -ge "$floor" ] || why="$memory MB of memory and swap left"
    [ "$disk" -ge "$floor" ] || why="${why:+$why, }$disk MB of disk left"
    # Whole or not at all: `run` must not read half a line.
    echo "$least_m $least_d $why" 2>/dev/null >"$watched.new" && mv -f "$watched.new" "$watched" 2>/dev/null
    if [ -n "$why" ]; then
      echo "Stopped: $why. The processes with the most memory (MB, seconds, command):"
      ps -eo rss=,etimes=,args= --sort=-rss | head -n 5 | awk '{ $1 = int($1 / 1024); print substr($0, 1, 300) }'
      # `timeout` may not have started yet. Once the signal has reached it, the run counts as
      # stopped, whatever `run` asks of the watch meanwhile.
      trap 'asked=1' TERM
      until pkill -TERM -P "$main" -x timeout; do
        [ -z "$asked" ] || exit 0
        sleep 0.2
      done
      exit 99
    fi
    sleep "${TEST_ENGINE_WATCH_SECONDS:-5}" </dev/null >/dev/null 2>&1 &
    nap=$!
    wait "$nap"
    nap=''
    now=$(left) && read -r memory disk <<<"$now"
  done
}

# One `cargo test`: what it prints goes to the screen and to the log. An hour is over twice the
# slowest ten's time, so that a test that hangs doesn't take the later ones' turn. What doesn't end
# on the first signal is killed 30 seconds later.
run() {
  local first memory='' disk='' why='' stopped=''
  echo "::group::cargo test $*"
  : 2>/dev/null >"$watched"
  if [ "$floor" != 0 ] && first=$(left); then
    echo "$first " 2>/dev/null >"$watched"
    watch $first &  # unquoted: the two numbers
    watcher=$!
  fi
  timeout -k 30s 60m cargo test --locked --no-fail-fast "$@" 2>&1 | tee -a "$log"
  local status=("${PIPESTATUS[@]}")
  if [ -n "$watcher" ]; then
    kill "$watcher" 2>/dev/null
    wait "$watcher" 2>/dev/null
    [ $? != 99 ] || stopped=1
    watcher=''
  fi
  echo "::endgroup::"
  read -r memory disk why 2>/dev/null <"$watched"
  if [ -n "$memory" ]; then
    echo "The least that was left: $memory MB of memory and swap, $disk MB of disk"
    [ -n "$least_memory" ] && [ "$least_memory" -le "$memory" ] || least_memory=$memory
    [ -n "$least_disk" ] && [ "$least_disk" -le "$disk" ] || least_disk=$disk
  fi
  if [ -n "$stopped" ]; then
    failed+=("cargo test $* was stopped: ${why:-too little memory or disk left}")
  elif [ "${status[0]}" != 0 ]; then
    failed+=("cargo test $* (status ${status[0]})")
  fi
  [ "${status[1]}" = 0 ] || failed+=("cargo test $*: its log couldn't be written, so the counts are incomplete")
}

# The names cargo itself knows: the other crates, or the engine's test programs. A crate with a
# `test-support` feature gets it, as in a run of the whole workspace: some tests exist only with it.
names() {
  cargo metadata --locked --no-deps --format-version 1 | python3 -c '
import json, sys
packages = json.load(sys.stdin)["packages"]
if sys.argv[1] == "crates":
    names = [p["name"] + " --features=test-support" * ("test-support" in p["features"])
             for p in packages if p["name"] != "engine"]
else:
    names = [t["name"] for p in packages if p["name"] == "engine" for t in p["targets"] if "test" in t["kind"]]
print(*sorted(names), sep="\n")' "$1"
}
list=$(names "$1") && [ -n "$list" ] || { echo "cargo named nothing to test" >&2; exit 1; }
mapfile -t list <<<"$list"

if [ "$1" = crates ]; then
  for crate in "${list[@]}"; do
    run -p $crate  # unquoted: the name, then its feature if it has one
    find "$deps" -maxdepth 1 -type f -perm -u+x ! -name '*.so' -delete
  done
else
  if [ "$part" = 1 ]; then
    run -p engine --lib
    run -p engine --doc
  fi
  mine=()
  for i in "${!list[@]}"; do
    [ $((i % parts + 1)) != "$part" ] || mine+=("${list[i]}")
  done
  for ((i = 0; i < ${#mine[@]}; i += 10)); do
    ten=("${mine[@]:i:10}")
    run -p engine "${ten[@]/#/--test=}"
    for name in "${ten[@]}"; do rm -f "$deps/$name"-*; done
  done
fi

{
  echo "### $what"
  echo
  awk '/^test result: / { passed += $4; failed += $6; ignored += $8 }
    END { printf "| Passed | Failed | Ignored |\n| ---: | ---: | ---: |\n| %d | %d | %d |\n", passed, failed, ignored }' "$log"
  [ -z "$least_memory" ] ||
    printf '\nThe least that was left: %s MB of memory and swap, %s MB of disk.\n' "$least_memory" "$least_disk"
  if [ ${#failed[@]} -gt 0 ]; then
    printf '\nThese ended with an error:\n\n```text\n'
    printf '%s\n' "${failed[@]}"
    grep -E '^test .* \.\.\. FAILED' "$log" | head -n 100
    printf '```\n'
  fi
} >>"${GITHUB_STEP_SUMMARY:-/dev/stdout}"
[ ${#failed[@]} = 0 ]

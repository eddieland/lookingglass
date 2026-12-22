#!/bin/sh
# Builds the package in throwaway checkouts and checks the stamp `lookingglass version` reports: build.rs and
# src/stamp.rs together, through cargo, which no `cargo test` can do. `make rust-stamp` runs it, here and in CI.
#
# Each case is a real `cargo build` of a copy of this tree's sources. The dependencies are compiled once, into
# target/stamp-test, and the copies live in a temporary directory that is removed on the way out.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT TERM

export CARGO_TARGET_DIR="${LG_STAMP_TARGET_DIR:-$root/target/stamp-test}"
unset LG_BUILD_NUMBER LG_BUILD_COMMIT LG_BUILD_DATE
# Git must read only the throwaway repositories, whatever the caller's environment and configuration say.
unset GIT_DIR GIT_WORK_TREE
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

bin="$CARGO_TARGET_DIR/debug/lookingglass"
log="$work/cargo.log"
failed=0

# copy_sources <dir>: what the binary is built from, without `.git`. The copies share one target directory, where
# cargo cannot tell two of them apart, so build.rs is touched to make cargo run it again for each new copy.
copy_sources() {
  mkdir -p "$1"
  (cd "$root" && tar -cf - Cargo.toml Cargo.lock build.rs rust-toolchain.toml src service) | (cd "$1" && tar -xf -)
  touch "$1/build.rs"
}

# g <dir> <git arguments>: git in that checkout, as a fixed author.
g() {
  dir=$1
  shift
  git -C "$dir" -c user.name=stamp-test -c user.email=stamp-test@example.invalid -c commit.gpgsign=false "$@"
}

# build <dir>: `cargo build` there. The output goes to the log; the exit code is cargo's.
build() {
  (cd "$1" && CARGO_TERM_COLOR=never cargo build --locked) >"$log" 2>&1
}

fail() {
  echo "FAIL  $1" >&2
  failed=1
}

# says <what> <dir> <words>: a build in <dir> succeeds, and `version` ends with exactly these words after the
# package version.
says() {
  if ! build "$2"; then
    fail "$1: the build failed"
    sed 's/^/      /' "$log" >&2
    return
  fi
  got=$("$bin" version)
  case $got in
    "lookingglass "*" $3") echo "ok    $1: $3" ;;
    *) fail "$1: got '$got', want '... $3'" ;;
  esac
}

# refuses <what> <dir> <variable>: the build in <dir> fails and blames that variable.
refuses() {
  if build "$2"; then
    fail "$1: the build succeeded, and says '$("$bin" version)'"
  elif grep -q "build.rs: $3 must be " "$log"; then
    echo "ok    $1: the build fails on $3"
  else
    fail "$1: the build failed without blaming $3"
    sed 's/^/      /' "$log" >&2
  fi
}

short() {
  g "$1" rev-parse HEAD | cut -c1-7
}

today() {
  g "$1" log -1 --format=%cs
}

# ---- A full checkout: the number is the commit count, and it follows HEAD ----

repo="$work/repo"
copy_sources "$repo"
g "$repo" init -q -b main
g "$repo" add -A
g "$repo" commit -q -m one
says "the first commit" "$repo" "build 1 ($(short "$repo") $(today "$repo"))"

g "$repo" commit -q --allow-empty -m two
says "a second commit, with a loose ref" "$repo" "build 2 ($(short "$repo") $(today "$repo"))"

# After pack-refs the branch has no file of its own until the next commit makes one.
g "$repo" pack-refs --all
says "after pack-refs, nothing new" "$repo" "build 2 ($(short "$repo") $(today "$repo"))"
g "$repo" commit -q --allow-empty -m three
says "a commit after pack-refs" "$repo" "build 3 ($(short "$repo") $(today "$repo"))"
g "$repo" commit -q --allow-empty -m four
says "and the one after" "$repo" "build 4 ($(short "$repo") $(today "$repo"))"

g "$repo" reset -q --hard HEAD~1
says "a reset to the commit before" "$repo" "build 3 ($(short "$repo") $(today "$repo"))"

g "$repo" checkout -q -b other
g "$repo" commit -q --allow-empty -m five
says "a commit on another branch" "$repo" "build 4 ($(short "$repo") $(today "$repo"))"
g "$repo" checkout -q main
says "back on the first branch" "$repo" "build 3 ($(short "$repo") $(today "$repo"))"

# Without a reflog there is only the branch's own file to watch, which pack-refs removes.
nolog="$work/nolog"
git clone -q "file://$repo" "$nolog"
g "$nolog" config core.logAllRefUpdates false
rm -rf "$nolog/.git/logs"
g "$nolog" pack-refs --all
says "no reflog, packed refs" "$nolog" "build 3 ($(short "$nolog") $(today "$nolog"))"
g "$nolog" commit -q --allow-empty -m six
says "no reflog, a commit after pack-refs" "$nolog" "build 4 ($(short "$nolog") $(today "$nolog"))"
g "$nolog" commit -q --allow-empty -m seven
says "no reflog, and the one after" "$nolog" "build 5 ($(short "$nolog") $(today "$nolog"))"

# ---- Modified sources: marked, and never a build number ----

echo '// a change' >>"$repo/src/lib.rs"
says "a modified source file" "$repo" "build 0 ($(short "$repo")-dirty $(today "$repo"))"
if "$bin" version --json | grep -q '"build":0,.*"dirty":true'; then
  echo 'ok    the document says "build":0 and "dirty":true'
else
  fail "the document of a dirty build: $("$bin" version --json)"
fi
export LG_BUILD_NUMBER=42
says "a number given for modified sources" "$repo" "build 0 ($(short "$repo")-dirty $(today "$repo"))"
unset LG_BUILD_NUMBER
g "$repo" checkout -q -- src/lib.rs
says "the change undone" "$repo" "build 3 ($(short "$repo") $(today "$repo"))"

echo '// a new file' >"$repo/src/unused.rs"
says "a new source file" "$repo" "build 0 ($(short "$repo")-dirty $(today "$repo"))"
rm "$repo/src/unused.rs"
echo 'not a source' >"$repo/NOTES"
says "a new file the binary is not built from" "$repo" "build 3 ($(short "$repo") $(today "$repo"))"

# ---- A shallow clone cannot count ----

git clone -q --depth 1 "file://$repo" "$work/shallow"
says "a shallow clone" "$work/shallow" "build 0 ($(short "$work/shallow") $(today "$work/shallow"))"

# ---- No git: nothing is known unless it is given ----

plain="$work/plain"
copy_sources "$plain"
says "a source tree with no .git" "$plain" "build 0 (unknown commit)"

copy_sources "$repo/nested"
says "a source tree inside another repository" "$repo/nested" "build 0 (unknown commit)"

broken="$work/broken"
copy_sources "$broken"
echo 'gitdir: /nonexistent/stamp-test' >"$broken/.git"
says "a .git that git cannot read" "$broken" "build 0 (unknown commit)"
if grep -q 'warning: .*there is a .git here' "$log"; then
  echo "ok    and the build warns about it"
else
  fail "a .git that git cannot read: no warning from the build"
fi

export LG_BUILD_NUMBER=0042 LG_BUILD_COMMIT=abcdef1 LG_BUILD_DATE=2026-12-18
says "all three values given" "$plain" "build 42 (abcdef1 2026-12-18)"
unset LG_BUILD_COMMIT LG_BUILD_DATE
LG_BUILD_NUMBER=7
says "only the number given" "$plain" "build 7 (unknown commit)"

# ---- A malformed value fails the build ----

for number in x1 +5 99999999999999999999999; do
  LG_BUILD_NUMBER=$number
  refuses "LG_BUILD_NUMBER=$number" "$plain" LG_BUILD_NUMBER
done
unset LG_BUILD_NUMBER
export LG_BUILD_COMMIT=ABCDEF1
refuses "LG_BUILD_COMMIT=$LG_BUILD_COMMIT" "$plain" LG_BUILD_COMMIT
unset LG_BUILD_COMMIT
export LG_BUILD_DATE=9999-99-99
refuses "LG_BUILD_DATE=$LG_BUILD_DATE" "$plain" LG_BUILD_DATE
unset LG_BUILD_DATE
says "and with the variables gone" "$plain" "build 0 (unknown commit)"

if [ "$failed" -ne 0 ]; then
  echo "stamp-test: FAILED" >&2
  exit 1
fi
echo "stamp-test: every case as expected"

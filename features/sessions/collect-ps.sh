#!/bin/sh
# The one look at the process table: collect-ps.sh OUTFILE
#
# It asks for the skeleton only (pid, parent, uid, start, elapsed, CPU, memory, tty, name) and never for `args`,
# `command` or the environment. Each column has its own -o: procps reads `-o a=,b=` as one column headed ",b=".
# `comm` is last because a name may hold spaces. `uid`, not `user`: ps cuts a long account name short.
# TZ=UTC0: `lstart` then reads the way the session registry records a start time, and does not move with the
# box's time zone or summer time. LG_SESSIONS_PS replaces ps in the tests.
#
# On Linux `comm` is the kernel's short name. On macOS it is argv[0], which is a path as a rule but is whatever
# text a program that renames itself puts there (a login, a host, an option). So the name is cut down here, in
# the pipe, before anything is written: the part after the last "/", kept only when it is one word of at most
# 32 characters from A-Z a-z 0-9 . _ + -, and "other" when it is not. The sanitiser's list of names is the
# second check, not the only one.
set -eu
[ $# -eq 1 ] || {
  echo "usage: collect-ps.sh <outfile>" >&2
  exit 2
}
rm -f "$1.rc"
{
  LC_ALL=C TZ=UTC0 "${LG_SESSIONS_PS:-ps}" -A -o pid= -o ppid= -o uid= -o lstart= -o etime= -o pcpu= -o rss= \
    -o tty= -o comm= || echo "$?" >"$1.rc"
} | LC_ALL=C awk '
  # 12 fields (lstart is five of them), then the name to the end of the line.
  NF >= 13 {
    name = $0
    for (i = 1; i <= 12; i++) sub(/^[ \t]*[^ \t]+/, "", name)
    sub(/^[ \t]+/, "", name)
    sub(/[ \t]+$/, "", name)
    sub(/^.*\//, "", name)
    if (name ~ /^Google Chrome/) name = "chrome"
    else if (length(name) > 32 || name !~ /^[A-Za-z0-9._+-]+$/) name = "other"
    print $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, name
  }' >"$1"
# The status of ps itself, which the pipe would hide.
if [ -s "$1.rc" ]; then
  read -r rc <"$1.rc" || rc=1
  rm -f "$1.rc"
  case $rc in '' | *[!0-9]*) rc=1 ;; esac
  exit "$rc"
fi

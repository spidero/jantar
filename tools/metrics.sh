#!/bin/sh
# Sample the resource use of the running jantar-shell into a CSV, for watching it
# while developing (follows restarts: the pid is looked up again when it changes).
#
#   tools/metrics.sh [INTERVAL_S] [FILE]    default: 5 s, $XDG_STATE_HOME/jantar/metrics.csv
#   tools/metrics.sh --summary [FILE]       min / max / last per pid (= per run)
#
# Columns: time, pid, rss_kb, anon_kb, file_kb, shmem_kb, threads, fds, cpu_ms (cumulative
# user+system), cpu_pct (since the previous sample of the same pid).
set -eu

state=${XDG_STATE_HOME:-$HOME/.local/state}/jantar
mkdir -p "$state"

if [ "${1:-}" = "--summary" ]; then
    file=${2:-$state/metrics.csv}
    awk -F, 'NR > 1 {
        p = $2
        if (!(p in n)) { order[++k] = p; first[p] = $1; minr[p] = $3; maxr[p] = $3; maxc[p] = $10; mint[p] = $7; maxt[p] = $7 }
        n[p]++; last[p] = $1; lr[p] = $3; la[p] = $4; lt[p] = $7; lf[p] = $8; lc[p] = $9
        if ($3 < minr[p]) minr[p] = $3; if ($3 > maxr[p]) maxr[p] = $3
        if ($10 > maxc[p]) maxc[p] = $10; sumc[p] += $10
        if ($7 < mint[p]) mint[p] = $7; if ($7 > maxt[p]) maxt[p] = $7
    } END {
        for (i = 1; i <= k; i++) {
            p = order[i]
            printf "pid %s  %s .. %s  (%d samples)\n", p, first[p], last[p], n[p]
            printf "  RSS MB  min %.1f  max %.1f  last %.1f (anon %.1f)\n", minr[p]/1024, maxr[p]/1024, lr[p]/1024, la[p]/1024
            printf "  CPU %%   avg %.2f  max %.1f  total %d ms\n", sumc[p]/n[p], maxc[p], lc[p]
            printf "  threads %d..%d  fds %d\n", mint[p], maxt[p], lf[p]
        }
    }' "$file"
    exit 0
fi

interval=${1:-5}
file=${2:-$state/metrics.csv}
[ -s "$file" ] || echo "time,pid,rss_kb,anon_kb,file_kb,shmem_kb,threads,fds,cpu_ms,cpu_pct" >"$file"
hz=$(getconf CLK_TCK)
prev_pid=; prev_ticks=0; prev_t=0

while :; do
    pid=$(pgrep -x -u "$(id -u)" jantar-shell | head -n 1 || true)
    if [ -n "$pid" ] && [ -r "/proc/$pid/stat" ]; then
        # Fields after the command name (which may contain spaces): utime = 14, stime = 15.
        ticks=$(sed 's/.*) //' "/proc/$pid/stat" | awk '{print $12 + $13}') || ticks=
        now=$(date +%s.%N)
        mem=$(awk '/^VmRSS/{r=$2} /^RssAnon/{a=$2} /^RssFile/{f=$2} /^RssShmem/{s=$2} /^Threads/{t=$2}
                   END {print r "," a "," f "," s "," t}' "/proc/$pid/status" 2>/dev/null) || mem=
        fds=$(ls "/proc/$pid/fd" 2>/dev/null | wc -l)
        if [ -n "$ticks" ] && [ -n "$mem" ]; then
            pct=$(awk -v p="$prev_pid" -v q="$pid" -v a="$prev_ticks" -v b="$ticks" -v s="$prev_t" -v e="$now" -v hz="$hz" \
                'BEGIN { if (p == q && e > s) printf "%.2f", (b - a) * 100 / hz / (e - s); else printf "0" }')
            echo "$(date '+%F %T'),$pid,$mem,$fds,$((ticks * 1000 / hz)),$pct" >>"$file"
            prev_pid=$pid; prev_ticks=$ticks; prev_t=$now
        fi
    fi
    sleep "$interval"
done

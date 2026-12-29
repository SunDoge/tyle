#!/usr/bin/env bash
set -euo pipefail
probe=${1:?pass template probe binary}
out=${2:?pass a new results directory}
mkdir "$out"
unset PLICO_WARM_MOUNT

measure_group() {
    local -a modes=("$@")
    local warm round i mode stem
    for warm in 0 1; do
        for round in 0 1 2; do
            for i in "${!modes[@]}"; do
                mode=${modes[(i + round) % ${#modes[@]}]}
                stem=$out/$mode-$round
                echo "$stem warm=$warm" >&2
                if ((warm)); then
                    stem=$stem-warm
                    PLICO_WARM_MOUNT=1 PLICO_FRAME_FILE="$stem.jsonl" \
                        timeout 12 "$probe" "$mode" 1000 25 > "$stem.csv" 2> "$stem.log"
                else
                    PLICO_FRAME_FILE="$stem.jsonl" \
                        timeout 25 "$probe" "$mode" 1000 450 > "$stem.csv" 2> "$stem.log"
                fi
            done
        done
    done
}

if [[ ${3:-} == --immediate ]]; then
    measure_group rust live template-full immediate dense
    measure_group rust-memo live-memo template immediate-memo dense-memo
elif [[ ${3:-} == --component ]]; then
    "$probe" compare-load 1000 > "$out/load.csv"
    for suffix in "-full" "" "-windowed"; do
        measure_group "template$suffix" "auto$suffix"
    done
else
    measure_group rust live template-full live-memo template template-windowed
fi
python3 "$(dirname "$0")/template_stats.py" "$out" "${3:-}"

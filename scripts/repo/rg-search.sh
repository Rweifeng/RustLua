#!/usr/bin/env bash
# rg-search.sh —— bash 侧全仓 ripgrep 检索入口（与 scripts/repo/rg-search.ps1 同口径）
#
# 固定从仓库根执行，尊重 .gitignore，默认带 -n；其余参数原样透传给 rg。
# 用法：
#   scripts/repo/rg-search.sh "push_dynamic_ui"
#   scripts/repo/rg-search.sh "M92-11" -l
#   scripts/repo/rg-search.sh "spine.set_data" -g '*.rs'
#   scripts/repo/rg-search.sh -c "M92-11"
#   scripts/repo/rg-search.sh -u "ignored_token"   # 连被忽略的文件一起搜
#   scripts/repo/rg-search.sh -SelfTest             # 与 rg-search.ps1 同口径的三例自测

set -uo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root" || exit 2

if command -v rg >/dev/null 2>&1; then
    rg_bin="$(command -v rg)"
elif [ -x "$HOME/bin/rg.exe" ]; then
    rg_bin="$HOME/bin/rg.exe"
else
    echo "rg-search: rg (ripgrep) not found; install it into PATH or ~/bin/rg.exe" >&2
    exit 2
fi

if [ "${1:-}" = "-SelfTest" ] || [ "${1:-}" = "--self-test" ]; then
    probe="check_docs_ok"
    absent="__rg_search_absent_$(date +%s%N)_$$"
    cases=0

    out=$("$rg_bin" -n -F "$probe" "$repo_root" 2>/dev/null)
    code=$?
    if [ "$code" -ne 0 ] || [ -z "$out" ]; then
        echo "rg-search: selftest 1 failed: full-repo fixed hit (exit=$code)" >&2
        exit 1
    fi
    cases=$((cases + 1))

    "$rg_bin" -n -F "$absent" "$repo_root" >/dev/null 2>&1
    code=$?
    if [ "$code" -ne 1 ]; then
        echo "rg-search: selftest 2 failed: absent token should exit 1, got $code" >&2
        exit 1
    fi
    cases=$((cases + 1))

    out=$("$rg_bin" -l -F "$probe" "$repo_root" 2>/dev/null)
    code=$?
    if [ "$code" -ne 0 ] || [[ "$out" != *check-docs.ps1* ]]; then
        echo "rg-search: selftest 3 failed: -l should list check-docs.ps1 (exit=$code)" >&2
        exit 1
    fi
    cases=$((cases + 1))

    echo "rg_search_selftest_ok cases=$cases root=$repo_root"
    exit 0
fi

if [ "$#" -eq 0 ]; then
    echo "rg-search: missing PATTERN; see header of scripts/repo/rg-search.sh for usage" >&2
    exit 2
fi

args=()
has_output_mode=0
for a in "$@"; do
    case "$a" in
        -l|--files-with-matches|-l*|--files-with-matches=*|-c|--count|-c*|--count=*)
            has_output_mode=1 ;;
    esac
done
if [ "$has_output_mode" -eq 0 ]; then
    args+=(-n)
fi

start_ms=$(date +%s%3N 2>/dev/null || echo 0)
"$rg_bin" "${args[@]}" "$@"
code=$?
end_ms=$(date +%s%3N 2>/dev/null || echo 0)
if [ "$start_ms" != "0" ] && [ "$end_ms" != "0" ]; then
    echo "rg_search_done exit=$code elapsed_ms=$((end_ms - start_ms)) root=$repo_root" >&2
fi
exit "$code"

#!/usr/bin/env bash
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
#
# Create or update the repository rulesets in utils/rust-native/rulesets/
# (one JSON file per ruleset, matched to GitHub by its "name").
#
# Usage: apply-rulesets.sh [--dry-run] [ruleset ...]
# A ruleset is a file name without .json (main, rust-native); the default is
# all of them. With rust-native it also turns on the repository settings that
# ruleset relies on: "Allow merge commits" (its only merge method) and "Allow
# auto-merge" (used by rn-upstream-sync). Needs `gh` logged in as a
# repository admin. The repository is
# $RN_REPO (owner/name), or the one `gh` resolves from the current directory.
set -euo pipefail

dry_run=false
if [ "${1:-}" = --dry-run ]; then
    dry_run=true
    shift
fi
repo=${RN_REPO:-$(gh repo view --json nameWithOwner --jq .nameWithOwner)}
dir=$(cd "$(dirname "$0")/rulesets" && pwd)
files=()
if [ $# -eq 0 ]; then
    files=("$dir"/*.json)
else
    for name in "$@"; do
        [ -f "$dir/$name.json" ] || { echo "apply-rulesets: no ruleset $dir/$name.json" >&2; exit 1; }
        files+=("$dir/$name.json")
    done
fi

for file in "${files[@]}"; do
    [ "$(basename "$file")" = rust-native.json ] || continue
    for setting in allow_merge_commit allow_auto_merge; do
        if [ "$(gh api "repos/$repo" --jq ".$setting")" != true ]; then
            echo "turn on repository setting $setting"
            $dry_run || gh api --method PATCH "repos/$repo" -F "$setting=true" >/dev/null
        fi
    done
done

for file in "${files[@]}"; do
    name=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["name"])' "$file")
    id=$(gh api "repos/$repo/rulesets" --paginate \
        --jq ".[] | select(.name == \"$name\") | .id" | head -n 1)
    if [ -n "$id" ]; then
        echo "update ruleset $id: $name"
        $dry_run || gh api --method PUT "repos/$repo/rulesets/$id" --input "$file" >/dev/null
    else
        echo "create ruleset: $name"
        $dry_run || gh api --method POST "repos/$repo/rulesets" --input "$file" >/dev/null
    fi
done

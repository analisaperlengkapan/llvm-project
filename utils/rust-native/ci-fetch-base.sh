#!/usr/bin/env bash
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
#
# For CI on a shallow clone: fetch an upstream branch and deepen both it and
# HEAD until they share a merge base, then print that base. LLVM gets several
# hundred commits a week, so a fixed --depth stops working once the mirror is
# a few weeks ahead of rust-native; fetching the whole history (over 500,000
# commits) on every run is too slow.
#
#   utils/rust-native/ci-fetch-base.sh <remote> <branch> <local-ref>
#
# Example: ci-fetch-base.sh origin main refs/remotes/origin/main
set -euo pipefail

[ $# -eq 3 ] || { echo "usage: $0 <remote> <branch> <local-ref>" >&2; exit 2; }
remote=$1 branch=$2 ref=$3
step=${RN_DEEPEN_STEP:-1000}
rounds=${RN_DEEPEN_ROUNDS:-30}
head=$(git rev-parse HEAD)
head_remote=${RN_HEAD_REMOTE:-origin}

git fetch --quiet --no-tags --depth="$step" "$remote" "+refs/heads/$branch:$ref"
git fetch --quiet --no-tags --depth="$step" "$head_remote" "$head"
for ((round = 1; ; round++)); do
    if base=$(git merge-base HEAD "$ref"); then
        echo "ci-fetch-base: merge base of HEAD and $remote/$branch is ${base:0:12}" >&2
        echo "$base"
        exit 0
    fi
    if [ "$round" -gt "$rounds" ]; then
        echo "ci-fetch-base: no merge base within $(((rounds + 1) * step)) commits" >&2
        exit 1
    fi
    echo "ci-fetch-base: no merge base yet; deepening by $step (round $round)" >&2
    git fetch --quiet --no-tags --deepen="$step" "$remote" "+refs/heads/$branch:$ref"
    git fetch --quiet --no-tags --deepen="$step" "$head_remote" "$head"
done

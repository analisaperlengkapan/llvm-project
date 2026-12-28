#!/usr/bin/env bash
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
#
# Wait until a pull request is merged: by auto-merge, by a human, or, with
# --merge, by this script once every required check has passed. --merge does
# not need the repository's "Allow auto-merge" setting.
#
# Usage: wait-for-merge.sh [--merge] <pull request> [timeout in minutes, default 90]
# Required checks: $RN_REQUIRED_CHECKS (default "gate oracle-gates fuzz"), the
# job names of rn-ci, rn-oracle-gates and rn-fuzz that the rust-native ruleset
# requires (utils/rust-native/rulesets/rust-native.json).
#
# It polls every $RN_POLL_SECONDS seconds (default 30).
#
# Exit status: 0 merged; 1 closed, or a required check failed (it will not
# merge on its own); 2 timed out, with checks still running or a merge that
# GitHub refused (if auto-merge is on, it may still merge later).
set -euo pipefail

merge=false
if [ "${1:-}" = --merge ]; then
    merge=true
    shift
fi
pr=$1
timeout_minutes=${2:-90}
read -r -a checks <<<"${RN_REQUIRED_CHECKS:-gate oracle-gates fuzz}"
deadline=$((SECONDS + timeout_minutes * 60))

while :; do
    # The state, then one "name=conclusion" line per check run on the head
    # commit (an empty conclusion means it has not finished).
    if ! output=$(gh pr view "$pr" --json state,statusCheckRollup --jq \
        '.state, (.statusCheckRollup[] | select(.__typename == "CheckRun") | "\(.name)=\(.conclusion // "")")'); then
        echo "wait-for-merge: gh failed; retrying"
        sleep ${RN_POLL_SECONDS:-30}
        continue
    fi
    mapfile -t lines <<<"$output"
    state=${lines[0]}
    case $state in
        MERGED) echo "wait-for-merge: #$pr merged"; exit 0 ;;
        CLOSED) echo "wait-for-merge: #$pr was closed without a merge"; exit 1 ;;
    esac
    summary=()
    green=true
    for check in "${checks[@]}"; do
        result=pending
        for run in "${lines[@]:1}"; do
            [ "${run%=*}" = "$check" ] || continue
            case ${run##*=} in
                SUCCESS) result=success; break ;;
                FAILURE | CANCELLED | TIMED_OUT | STARTUP_FAILURE) result=failed ;;
            esac
        done
        summary+=("$check=$result")
        if [ "$result" = failed ]; then
            echo "wait-for-merge: required check $check failed on #$pr"
            exit 1
        fi
        [ "$result" = success ] || green=false
    done
    if $merge && $green; then
        # Auto-merge may get there first. A refused merge is retried until
        # the deadline, for example while GitHub still computes mergeability.
        # After a merge, poll again at once to confirm it: a second merge of
        # the same pull request fails, so this cannot spin.
        gh pr merge "$pr" --merge && continue
        echo "wait-for-merge: merging #$pr failed; retrying"
    fi
    if [ "$SECONDS" -ge "$deadline" ]; then
        echo "wait-for-merge: #$pr not merged after $timeout_minutes minutes (${summary[*]})"
        exit 2
    fi
    echo "wait-for-merge: #$pr $state (${summary[*]})"
    sleep ${RN_POLL_SECONDS:-30}
done

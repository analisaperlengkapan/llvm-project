#!/usr/bin/env bash
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
#
# Merge the upstream mirror (`main`) into `rust-native` and re-apply pruning.
#
#   utils/rust-native/sync-upstream.sh [--dry-run] [UPSTREAM_REF]
#
# Pruned paths: every file that the upstream commit has under a path in
# prune-list.txt is removed again. Files that only exist on rust-native (our
# own .github/workflows/rn-*.yml, for example) are never touched. Any other
# conflict stops the script with the merge left in progress, so a human
# resolves it (usually README.md, which carries the branch banner).
# See docs/rust-native/UPSTREAM-SYNC.md.
set -euo pipefail

die() { echo "sync-upstream: $*" >&2; exit 1; }

dry_run=0
if [ "${1:-}" = "--dry-run" ]; then dry_run=1; shift; fi
upstream_ref=${1:-main}

root=$(git rev-parse --show-toplevel)
cd "$root"
prune_list=utils/rust-native/prune-list.txt
mapfile -t prune < <(grep -v '^[[:space:]]*#' "$prune_list" | sed '/^[[:space:]]*$/d')

target=$(git rev-parse --verify "$upstream_ref^{commit}") || die "unknown ref $upstream_ref"
base=$(git merge-base HEAD "$target") || die "no merge base with $upstream_ref (shallow clone?)"
if [ "$base" = "$target" ]; then
    echo "sync-upstream: already up to date with $upstream_ref (${target:0:12})"
    exit 0
fi
echo "sync-upstream: merging $upstream_ref ${target:0:12} ($(git rev-list --count "$base..$target") new upstream commits)"

is_pruned() {
    local path=$1 p
    for p in "${prune[@]}"; do
        case "$path" in "$p" | "$p"/*) return 0 ;; esac
    done
    return 1
}

if [ "$dry_run" = 1 ]; then
    # Merge in memory only (git >= 2.38); the worktree and index are untouched.
    mapfile -t conflicts < <(git merge-tree --write-tree --name-only --no-messages HEAD "$target" | tail -n +2 | sed '/^$/d')
    unexpected=()
    for path in "${conflicts[@]}"; do
        is_pruned "$path" || unexpected+=("$path")
    done
    echo "sync-upstream: dry run: ${#conflicts[@]} conflicting paths, ${#unexpected[@]} outside pruned paths"
    if [ "${#unexpected[@]}" -gt 0 ]; then
        printf '  conflict: %s\n' "${unexpected[@]}"
        exit 1
    fi
    exit 0
fi

branch=$(git symbolic-ref --quiet --short HEAD || true)
[ "$branch" = rust-native ] || [ "${RN_SYNC_ANY_BRANCH:-0}" = 1 ] ||
    die "run on rust-native (or set RN_SYNC_ANY_BRANCH=1), current: ${branch:-detached}"
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "working tree has changes; commit or stash first"

git merge --no-ff --no-commit "$target" >/dev/null 2>&1 || true

# Remove the upstream files that the merge brought back under the pruned paths
# (added upstream, or modify/delete conflicts). Only the intersection of the
# index and upstream's tree is passed to `git rm`: its pathspec matching is
# quadratic, and all upstream files under the pruned paths number ~100k.
mapfile -d '' -t brought < <(LC_ALL=C comm -z -12 \
    <(git ls-files -z -- "${prune[@]}" | LC_ALL=C sort -zu) \
    <(git ls-tree -r -z --name-only "$target" -- "${prune[@]}" | LC_ALL=C sort -zu))
if [ "${#brought[@]}" -gt 0 ]; then
    printf '%s\0' "${brought[@]}" |
        GIT_LITERAL_PATHSPECS=1 git rm -q --cached --ignore-unmatch --pathspec-from-file=- --pathspec-file-nul >/dev/null
    printf '%s\0' "${brought[@]}" | xargs -0 -r rm -f --
fi
echo "sync-upstream: removed ${#brought[@]} upstream files under pruned paths"
# The merge checkout recreates directories for upstream files it touched;
# drop the ones left empty (only empty directories, never our own files).
for path in "${prune[@]}"; do
    [ -d "$path" ] && find "$path" -depth -type d -empty -delete
done

mapfile -t remaining < <(git diff --name-only --diff-filter=U)
if [ "${#remaining[@]}" -gt 0 ]; then
    printf '  unresolved: %s\n' "${remaining[@]}" >&2
    die "conflicts outside pruned paths; resolve them, run audit_tree.py, then commit (or git merge --abort)"
fi

python3 utils/rust-native/audit_tree.py --base "$target" ||
    die "tree audit failed; the merge is staged but not committed"

git commit -q -m "rust-native: merge upstream ${target:0:12}" \
    -m "Merged $upstream_ref and re-applied utils/rust-native/prune-list.txt."
echo "sync-upstream: committed $(git rev-parse --short HEAD). Next: cargo xtask oracle, lit --check, diff, upstream-delta --write"

#!/usr/bin/env bash
# Sends the rendered winget manifest in ./winget to microsoft/winget-pkgs with
# the WINGET_TOKEN account. Usage: winget_submit.sh VERSION [BRANCH]
#
# A version has one listing pull request. When one is open (or BRANCH names
# its head branch), the three files are written onto that branch, so a re-cut
# release refreshes the checksums of the open listing. Only when none is open
# is a new pull request opened with wingetcreate.
set -euo pipefail
version="$1"
branch="${2:-}"
identifier="TokenController.tc"
export GH_TOKEN="$WINGET_TOKEN"
login="$(gh api user --jq .login)"

if [ -z "$branch" ]; then
  # The oldest open listing pull request of this version from this account.
  number="$(gh api -X GET search/issues \
    -f q="repo:microsoft/winget-pkgs is:pr is:open author:$login in:title \"$identifier version $version\"" \
    -f sort=created -f order=asc --jq '.items[0].number // empty')" || number=""
  if [ -n "$number" ]; then
    branch="$(gh api "repos/microsoft/winget-pkgs/pulls/$number" --jq .head.ref)"
    echo "Open listing pull request #$number, branch $branch"
  fi
fi

if [ -n "$branch" ]; then
  # Contents API: touches only manifests, so the token needs no workflow scope.
  folder="manifests/t/TokenController/tc/$version"
  for file in winget/*; do
    name="$(basename "$file")"
    sha="$(gh api "repos/$login/winget-pkgs/contents/$folder/$name?ref=$branch" --jq .sha 2>/dev/null)" || sha=""
    args=(-f message="Update $name" -f branch="$branch" -f content="$(base64 -w0 "$file")")
    if [ -n "$sha" ]; then args+=(-f sha="$sha"); fi
    gh api -X PUT "repos/$login/winget-pkgs/contents/$folder/$name" "${args[@]}" --jq .commit.sha
  done
  echo "Updated the open winget listing: $login/winget-pkgs:$branch" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
  exit 0
fi

# No open listing: sync the fork first, since wingetcreate stops with "The
# forked repository could not be synced" when it is behind.
gh api -X POST "repos/$login/winget-pkgs/merge-upstream" -f branch=master \
  || echo "Fork not synced, wingetcreate will say why."
curl -sSfL -o wingetcreate.exe https://aka.ms/wingetcreate/latest
./wingetcreate.exe submit --token "$WINGET_TOKEN" winget

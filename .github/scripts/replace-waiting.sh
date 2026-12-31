#!/usr/bin/env bash
# A deploy can wait for days until someone confirms it. Only the newest one should: cancel the
# older runs of this workflow whose job `deploy` hasn't begun, whatever they wait for. If a
# newer run exists, this one deploys nothing.
#
# Needs GH_TOKEN with `actions: write`, and what GitHub sets for each step.
set -euo pipefail

file=${GITHUB_WORKFLOW_REF%%@*}
runs="repos/$GITHUB_REPOSITORY/actions/workflows/${file##*/}/runs?branch=main"

newest=$(gh api "$runs&per_page=1" --jq '.workflow_runs[0].run_number')
[[ "$newest" =~ ^[0-9]+$ ]]
if ((newest > GITHUB_RUN_NUMBER)); then
  echo "::notice::Run number $newest is newer, so this one deploys nothing."
  echo "newest=false" >>"$GITHUB_OUTPUT"
  exit
fi

older=$(gh api "$runs&per_page=100" \
  --jq ".workflow_runs[] | select(.run_number < $GITHUB_RUN_NUMBER and .status != \"completed\") | .id")
for id in $older; do
  # What has begun to deploy finishes, and this run comes after it.
  begun=$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$id/jobs?per_page=100" \
    --jq 'any(.jobs[]; .name == "deploy" and (.status == "in_progress" or .status == "completed"))')
  if [[ "$begun" == true ]]; then
    echo "Run $id is already deploying."
    continue
  fi
  echo "Run $id hasn't begun to deploy. This one replaces it."
  # It may have gone on or ended just now. The deploy job checks again.
  gh api -X POST "repos/$GITHUB_REPOSITORY/actions/runs/$id/cancel" --silent ||
    echo "::warning::Run $id couldn't be cancelled."
done
echo "newest=true" >>"$GITHUB_OUTPUT"

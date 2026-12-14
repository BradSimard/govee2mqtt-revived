#!/bin/sh
# Opens an issue listing what is new in govee2mqtt-extended and in upstream
# govee2mqtt since the last such issue, so that someone can decide what is worth
# taking. Changes no code.
#
# Needs `gh`, with GH_REPO set and a token that may create issues.
#   SINCE=<full commit>  list Extended's commits from this one instead
#   DRY_RUN=true         print the issue instead of creating it
set -eu

other=florianhorner/govee2mqtt-extended
upstream=wez/govee2mqtt
label=extended-watch
# Where the comparisons made by hand stopped
first=ffddf36b329bcbd7157a280bf0fea9b63f95795d
first_time=2026-12-14T00:00:00Z

# Each issue records where it stopped. The last marker wins: titles and commit
# subjects are listed above the markers and are not ours.
last_body=$(gh issue list --state all --label "$label" --limit 1 --json body \
    --jq '.[0].body // ""')
marker() {
    printf '%s\n' "$last_body" | tr -d '\r' |
        sed -n "s/^<!-- $1: \([0-9A-Za-z:-]*\) -->\$/\1/p" | tail -n 1
}

since=${SINCE:-$(marker extended-head)}
since=${since:-$first}
case $since in
*[!0-9a-f]*)
    echo "Not a commit: $since" >&2
    exit 1
    ;;
esac

from=$(marker watched-until)
from=${from:-$first_time}
case $from in
*[!0-9TZ:-]*)
    echo "Not a time: $from" >&2
    exit 1
    ;;
esac
now=$(date -u +%Y-%m-%dT%H:%M:%SZ)

head=$(gh api "repos/$other/commits/main" --jq .sha)
commit_line='"\(.sha[0:7])  \(.commit.committer.date[0:10])  \(.commit.message | split("\n")[0])"'

extended_commits=
if [ "$head" != "$since" ]; then
    extended_commits=$(gh api "repos/$other/compare/$since...$head" \
        --jq ".commits[] | $commit_line")
fi
upstream_commits=$(gh api "repos/$upstream/commits?since=$from&per_page=100" \
    --jq ".[] | $commit_line")

# Issues and pull requests opened or touched since the last check, newest first.
# One page: a week does not fill it.
touched() {
    gh api "repos/$1/issues?state=all&since=$from&sort=updated&direction=desc&per_page=100" \
        --jq ".[] | \"\(if .created_at >= \"$from\" then \"new    \" else \"updated\" end)  #\(.number)  \(if .pull_request then \"PR   \" else \"issue\" end)  \(.state)  \(.title)\""
}
extended_items=$(touched "$other")
upstream_items=$(touched "$upstream")

if [ -z "$extended_commits$upstream_commits$extended_items$upstream_items" ]; then
    echo "Nothing new in $other or $upstream"
    exit 0
fi

# A list stays inside a code block, so that nothing in it notifies a person or
# links to an issue
section() {
    echo
    echo "### $1"
    echo
    if [ -n "$2" ]; then
        echo '```text'
        printf '%s\n' "$2"
        echo '```'
    else
        echo "Nothing new."
    fi
}

title="New in govee2mqtt-extended and wez: $(date -u +%Y-%m-%d)"
body=$(mktemp)
{
    echo "What is new since $from."
    echo "Nothing has been changed here: someone needs to decide what is worth taking."
    section "[Extended](https://github.com/$other): commits on main" "$extended_commits"
    if [ -n "$extended_commits" ]; then
        echo
        echo "[See the changes](https://github.com/$other/compare/$since...$head)"
    fi
    section "Extended: pull requests and issues" "$extended_items"
    section "[wez](https://github.com/$upstream): commits on main" "$upstream_commits"
    section "wez: pull requests and issues" "$upstream_items"
    echo
    echo "<!-- extended-head: $head -->"
    echo "<!-- watched-until: $now -->"
} >"$body"

if [ "${DRY_RUN:-}" = true ]; then
    echo "$title"
    echo
    cat "$body"
else
    gh label create "$label" --color 1d76db \
        --description "Weekly list of changes in govee2mqtt-extended and wez" --force
    gh issue create --title "$title" --label "$label" --body-file "$body"
fi
rm -f "$body"

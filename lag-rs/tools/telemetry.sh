#!/usr/bin/env bash
# The anonymous telemetry (crates/lag-service/src/stats.rs): empty files in the GitHub release `telemetry`, which Lag
# downloads once per event. GitHub counts the downloads, and that is all there is to see.
#   bash lag-rs/tools/telemetry.sh            # the numbers
#   bash lag-rs/tools/telemetry.sh create     # once, before the first version that sends anything: PUBLISHES the release
set -euo pipefail
repo=shkbb/Lag
source="$(dirname "$0")/../crates/lag-service/src/stats.rs"
signals="$(sed -n 's/(TERMINAL,/("terminal",/; /pub const SIGNALS/,/^];/s/^ *("\([a-z0-9-]*\)".*/\1/p' "$source")"
[ "$(wc -l <<<"$signals")" = 7 ]
case "${1:-show}" in
create)
    dir="$(mktemp -d)"
    trap 'rm -rf "$dir"' EXIT
    # GitHub takes no file of zero bytes
    for signal in $signals; do echo > "$dir/$signal.txt"; done
    gh release create telemetry "$dir"/*.txt --repo "$repo" --prerelease --latest=false --title "Anonymous telemetry" \
        --notes "Empty files for Lag's anonymous telemetry: Lag downloads each of them once per event and GitHub counts the downloads. Nothing to install here. What is sent and how to disable it: https://github.com/$repo/blob/main/PRIVACY.md"
    ;;
show)
    gh api "repos/$repo/releases/tags/telemetry" --jq '.assets[] | "\(.download_count)\t\(.name)"' | sort -k2
    ;;
*) sed -n '2,6p' "$0" >&2; exit 2 ;;
esac

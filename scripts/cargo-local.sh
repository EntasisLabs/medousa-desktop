#!/bin/sh
# Fetch a local Medousa commit without changing the canonical URL in Cargo.lock.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
repo=${MEDOUSA_REPO:-"$root/../Medousa"}
rev=$(sed -n 's/^medousa-sdk = .*rev = "\([^"]*\)".*$/\1/p' "$root/Cargo.toml")
cd "$root"
if [ -n "$rev" ] && git -C "$repo" cat-file -e "$rev^{commit}" 2>/dev/null; then
    repo=$(CDPATH= cd -- "$repo" && pwd)
    index=${GIT_CONFIG_COUNT:-0}
    exec env CARGO_NET_GIT_FETCH_WITH_CLI=true GIT_CONFIG_COUNT="$((index + 1))" \
        "GIT_CONFIG_KEY_$index=url.file://$repo.insteadOf" \
        "GIT_CONFIG_VALUE_$index=https://github.com/EntasisLabs/Medousa.git" cargo "$@"
fi
exec cargo "$@"

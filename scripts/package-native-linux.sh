#!/usr/bin/env bash
# Local, relocatable Linux archive; system WebKitGTK and Vulkan are not vendored.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
[[ $(uname -s) == Linux ]] || { echo 'Linux packaging requires a Linux host' >&2; exit 1; }
case $(uname -m) in
    x86_64|aarch64) arch=$(uname -m) ;;
    *) echo 'Unsupported Linux package architecture' >&2; exit 1 ;;
esac
version=$(sed -n 's/^version = "\([0-9.]*\)"$/\1/p' Cargo.toml | head -1)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
name="Medousa-$version-linux-$arch"
target=${CARGO_TARGET_DIR:-target}
# Verification may select dev to exercise the same packaging with a faster build.
profile=${MEDOUSA_PACKAGE_PROFILE:-release}
case $profile in release) output=release ;; dev) output=debug ;; *) exit 2 ;; esac
dist=${1:-$target/dist-linux}
mkdir -p -- "$dist"
dist=$(realpath -- "$dist")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cargo build --locked --profile "$profile" --target-dir "$target" --bin medousa-native
install -Dm755 -- "$target/$output/medousa-native" "$work/$name/medousa-native"
install -Dm644 -- assets/medousa-icon-1024.png "$work/$name/medousa.png"
install -m644 -- LICENSE LICENSE-MIT LICENSE-APACHE "$work/$name/"
tar -C "$work" -czf "$work/$name.tar.gz" -- "$name"
tar -tzf "$work/$name.tar.gz" >/dev/null
mv -- "$work/$name.tar.gz" "$dist/"
(cd -- "$dist"; sha256sum "$name.tar.gz" > "$name.tar.gz.sha256"; sha256sum -c "$name.tar.gz.sha256")
printf '%s\n' "$dist/$name.tar.gz"

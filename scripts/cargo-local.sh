#!/bin/sh
# Run Cargo from the native desktop checkout.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
exec cargo "$@"

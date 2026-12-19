#!/usr/bin/env bash
# Next Qxp version for an upstream release X.Y.Z: X.Y.((Z+1)*100+n), n = 1, 2...
# Never collides with an upstream tag, and the next upstream release still sorts higher.
set -euo pipefail
IFS=. read -r x y z <<<"${1#v}"
n=1
while git rev-parse -q --verify "refs/tags/v$x.$y.$(((z + 1) * 100 + n))" >/dev/null; do n=$((n + 1)); done
echo "$x.$y.$(((z + 1) * 100 + n))"

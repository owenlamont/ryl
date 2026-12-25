#!/usr/bin/env bash
# Usage: smoke_test_wheels.sh uv|alpine PYTHON_VERSION...
set -euo pipefail
: "${2:?no Python versions given}"
runner="$1"
shift

smoke() {
  case "$runner" in
    uv)
      # Without --no-project, uv run replaces the wheel with a build of the checkout.
      uv python install "$1" \
        && uv venv --clear -p "$1" .venv \
        && uv pip install -p .venv --no-index --find-links dist ryl \
        && uv run --no-project -p .venv ryl --version
      ;;
    alpine)
      docker run --rm -v "$PWD/dist:/dist" "python:$1-alpine" \
        sh -euxc "python --version; python -m pip install --no-index --find-links /dist ryl; ryl --version"
      ;;
    *)
      echo "unknown runner: $runner" >&2
      return 2
      ;;
  esac
}

failed=0
for version in "$@"; do
  for attempt in 1 2 3; do
    echo "Python ${version}, attempt ${attempt} of 3"
    if smoke "$version"; then continue 2; fi
    if [ "$attempt" -lt 3 ]; then sleep 10; fi
  done
  echo "::error::Smoke test failed for Python ${version}"
  failed=1
done
exit "$failed"

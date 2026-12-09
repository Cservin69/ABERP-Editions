#!/usr/bin/env bash
# The ADR-0129 CAM runner suite (python/aberp-cam). Pure-Python tests for the
# request contract, the Fanuc program checker and the hole/depth logic; they
# need pytest only, no FreeCAD and no OCCT.
#
# test_freecad_golden.py runs the real FreeCAD build when one is installed
# (ABERP_FREECAD_CMD, else the default macOS path, else `freecadcmd` on PATH)
# and SKIPS otherwise, so on a runner without FreeCAD this gate covers the
# pure modules only. The golden run is the one that proves the pinned build
# still posts the reviewed program; run this gate on the Defense host.
#
# Python: ABERP_TEST_PYTHON, else the package's .venv, else python3.
set -euo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
PKG="python/aberp-cam"
if [ -n "${ABERP_TEST_PYTHON:-}" ]; then PY="$ABERP_TEST_PYTHON"
elif [ -x "$PKG/.venv/bin/python" ]; then PY="$ROOT/$PKG/.venv/bin/python"
else PY="python3"; fi
echo "python-cam-tests gate ($PY)"
cd "$PKG"
if ! "$PY" -m pytest --version >/dev/null 2>&1; then
  echo "  ✗ pytest is not installed for $PY" >&2
  echo "    $PY -m pip install -e '$PKG[dev]'" >&2
  exit 1
fi
"$PY" -m pytest -rs

#!/usr/bin/env bash
# Install outside the checkout. Compare the packaged executable to the tested CLI.
set -euo pipefail
if [[ $# != 2 || ! -f "$1" || ! -x "$2" ]]; then
  echo "usage: check-wheel.sh WHEEL TESTED_CLI" >&2
  exit 2
fi
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
unset PAGEON_BIN
# pip accepts a compatible filename even if the embedded WHEEL metadata disagrees.
"$(uv python find 3.13)" -I - "$1" "${TARGET:-}" <<'PY'
from email.parser import BytesParser
from itertools import product
from pathlib import Path
import platform
import sys
import zipfile

wheel, target = Path(sys.argv[1]), sys.argv[2]
tag = "-".join(wheel.stem.split("-")[-3:])
python, abi, system = tag.split("-")
if (python, abi) != ("cp311.cp314.cp315", "abi3.abi3t.cp314t"):
    sys.exit(f"expected a wheel for every supported CPython, got {tag}")
if target:
    expected = {
        "x86_64-unknown-linux-gnu": ("Linux", "x86_64", "manylinux_2_35_x86_64"),
        "aarch64-unknown-linux-gnu": ("Linux", "aarch64", "manylinux_2_35_aarch64"),
        "aarch64-apple-darwin": ("Darwin", "arm64", "macosx_13_0_arm64"),
    }
    actual = (platform.system(), platform.machine(), system)
    if expected.get(target) != actual:
        sys.exit(f"wrong host or wheel for {target}: {actual}")
with zipfile.ZipFile(wheel) as archive:
    metadata, = (name for name in archive.namelist() if name.endswith(".dist-info/WHEEL"))
    declared = BytesParser().parsebytes(archive.read(metadata)).get_all("Tag")
    if set(declared) != {"-".join(t) for t in product(*(p.split(".") for p in tag.split("-")))}:
        sys.exit(f"wheel tags disagree: filename {tag}, metadata {declared}")
print(f"Verified {tag}")
PY
printf '<button>Installed</button>' > "$root/index.html"
mkdir "$root/empty" "$root/decoy"
printf '#!/bin/sh\nexit 42\n' > "$root/decoy/pageon"
chmod +x "$root/decoy/pageon"

# The floor and a newer interpreter for `abi3`, then one for each free-threaded build.
for version in 3.11 3.13 3.14t 3.15t; do
  envdir="$root/$version"
  "$(uv python find "$version")" -m venv "$envdir"
  python="$envdir/bin/python"
  "$python" -I -m pip install --no-index "$1"
  cmp "$2" "$envdir/bin/pageon"
  for path in empty decoy; do
    (
      cd "$root"
      # Minimal Linux images may have no CA bundle. Offline startup must still work.
      if [[ "$path" == empty && "$(uname -s)" == Linux ]]; then
        : > "$root/empty.crt"
        export SSL_CERT_FILE="$root/empty.crt" SSL_CERT_DIR="$root/empty"
      fi
      PATH="$root/$path" "$python" -I -W error - <<'PY'
from pathlib import Path
import subprocess
import sys
import sysconfig

from pageon import Browser, __version__

cli = Path(sysconfig.get_path("scripts")) / "pageon"
if sysconfig.get_config_var("Py_GIL_DISABLED"):
    assert not sys._is_gil_enabled(), "importing pageon switched the GIL back on"
assert subprocess.check_output([cli, "--version"], text=True).strip() == f"pageon {__version__}"
with Browser(allow_files=True) as browser:
    tab = browser.open("./index.html")
    assert 'button e1 "Installed"' in tab.observe()
PY
    )
  done
done

"""The zip that Cosmic Co-op 0.9's own updater takes, with the Windows setup program in it.

    python tools/old_updater_zip.py <version> <setup program> [out folder]

That updater looks in the newest release for Galaxy2Coop-v<version>.zip, puts the
Galaxy2Coop/Galaxy2Coop.exe in it in the place of its own program and starts it. The zip goes
beside the setup programs in the release.
"""
import re
import sys
import zipfile
from pathlib import Path

if len(sys.argv) not in (3, 4) or not re.fullmatch(r"\d+\.\d+\.\d+", sys.argv[1]):
    sys.exit(__doc__)
version, setup = sys.argv[1], Path(sys.argv[2])
if tuple(map(int, version.split("."))) <= (0, 9, 7):
    sys.exit(f"{version} is not above 0.9.7: the updater would not take it")
out = Path(sys.argv[3] if len(sys.argv) == 4 else ".") / f"Galaxy2Coop-v{version}.zip"
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    z.write(setup, "Galaxy2Coop/Galaxy2Coop.exe")
print(out, out.stat().st_size, "bytes")

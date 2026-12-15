#!/usr/bin/env bash
# End-to-end test of the updater's restart path: an installed copy finds v9.9.9 on a local server,
# installs it over itself (the running exe is renamed to .old), relaunches, and the new copy cleans up.
# Run from the repo root after building build_mem2 (Git Bash). No window ever shows on screen.
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/build/bin_mem2"
W="$ROOT/build/coop_test/update_e2e"
WW="$(cd "$ROOT" && pwd -W)/build/coop_test/update_e2e"   # the same folder as Windows writes it
PORT=8765
VER=9.9.9

rm -rf "$W" && mkdir -p "$W/install" "$W/payload/Galaxy2Coop" "$W/saves"
for d in "$W/install" "$W/payload/Galaxy2Coop"; do
  cp "$SRC/Galaxy2Coop.exe" "$SRC/dxcompiler.dll" "$d/" && cp -r "$SRC/data" "$d/data" || { echo "FAIL: nothing to copy, build build_mem2 first"; exit 1; }
done
echo "payload of v$VER" > "$W/payload/Galaxy2Coop/UPDATED.txt"
printf 'window_mode=windowed\npause_unfocused=off\n' > "$W/settings.ini"

python - "$W" "$VER" <<'P' || exit 1
import hashlib, os, sys, zipfile
w, ver = sys.argv[1], sys.argv[2]
z = os.path.join(w, f"Galaxy2Coop-v{ver}.zip")
with zipfile.ZipFile(z, "w", zipfile.ZIP_DEFLATED) as f:
    for d, _, names in os.walk(os.path.join(w, "payload")):
        for n in names:
            p = os.path.join(d, n)
            f.write(p, os.path.relpath(p, os.path.join(w, "payload")))
open(os.path.join(w, "zip.info"), "w").write(f"{os.path.getsize(z)} {hashlib.sha256(open(z,'rb').read()).hexdigest()}")
P

cat > "$W/server.py" <<'P'
import http.server, json, os, sys
w, port, ver = sys.argv[1], int(sys.argv[2]), sys.argv[3]
size, sha = open(os.path.join(w, "zip.info")).read().split()
name = f"Galaxy2Coop-v{ver}.zip"
served = False
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        global served
        open(os.path.join(w, "server.log"), "a").write(f"GET {self.path}\n")
        if self.path == "/latest":
            tag = "v0.0.1" if served else "v" + ver
            body = json.dumps({"tag_name": tag, "assets": [{"name": name, "size": int(size), "digest": "sha256:" + sha,
                               "browser_download_url": f"http://127.0.0.1:{port}/{name}"}]}).encode()
        elif self.path == "/" + name:
            body = open(os.path.join(w, name), "rb").read()
            served = True
        else:
            self.send_error(404); return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
http.server.ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
P

# Lists the processes running from under the install folder and stops (by id) any with a visible window on screen.
cat > "$W/check.ps1" <<'P'
param($Install)
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class W {
  delegate bool Cb(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Cb f, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out int[] r);
  [StructLayout(LayoutKind.Sequential)] struct R { public int l, t, r, b; }
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  public static List<string> Left(HashSet<uint> pids) {
    var o = new List<string>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); R r;
      if (pids.Contains(p) && IsWindowVisible(h) && GetWindowRect(h, out r) && r.l > -1000) o.Add(p + " x=" + r.l); return true; }, IntPtr.Zero);
    return o;
  }
}
"@
$ids = New-Object 'System.Collections.Generic.HashSet[uint32]'
Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($Install, 'OrdinalIgnoreCase') } | ForEach-Object { [void]$ids.Add([uint32]$_.ProcessId) }
foreach ($b in [W]::Left($ids)) { "ONSCREEN $b"; Stop-Process -Id ([int]($b -split ' ')[0]) -Force }
"RUNNING $($ids.Count)"
P

PYPID=""
cleanup() { [ -n "$PYPID" ] && taskkill //F //PID "$PYPID" >/dev/null 2>&1; }
trap cleanup EXIT
python "$W/server.py" "$WW" $PORT $VER &
PYPID="$(cat /proc/$!/winpid 2>/dev/null || echo $!)"
sleep 1

# Everything the game process sees: off-screen, isolated, nothing public. The relaunched copy inherits it.
export G2C_UPDATE_URL="http://127.0.0.1:$PORT/latest" G2C_TEST_UPDATE=1 G2C_SETTINGS="$WW/settings.ini" \
  G2C_WINDOW_POS=-8000,60 G2C_WINDOW_SIZE=640x360 G2C_NO_CRASH_BOX=1 G2C_NO_UPNP=1 G2C_SAVES_DIR="$WW/saves"
INSTALL_W="$(cygpath -w "$W/install")"
G2C_MUTE=1 "$W/install/Galaxy2Coop.exe" > "$W/out1.log" 2>&1 &

killinstall() {
  powershell -NoProfile -Command "Get-CimInstance Win32_Process | Where-Object { \$_.ExecutablePath -and \$_.ExecutablePath.StartsWith('$INSTALL_W', 'OrdinalIgnoreCase') } | ForEach-Object { Stop-Process -Id \$_.ProcessId -Force }" >/dev/null 2>&1
}
FAIL=0
fail() { echo "FAIL: $*"; FAIL=1; }
sleep 3
done_=0
for i in $(seq 1 30); do
  out="$(powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$W/check.ps1")" -Install "$INSTALL_W" 2>&1)"
  echo "$out" | grep -q ONSCREEN && { fail "a window was on screen: $(echo "$out" | grep ONSCREEN | tr '\n' ' ')"; }
  if echo "$out" | grep -q '^RUNNING 0'; then done_=1; break; fi
  sleep 3
done
[ $done_ = 1 ] || { fail "still running after 90 s"; killinstall; }
sleep 1

echo "--- out1.log"; cat "$W/out1.log"
echo "--- server.log"; cat "$W/server.log" 2>/dev/null
for s in "installed, restart to finish" "in use, kept as" "relaunching"; do
  grep -q "$s" "$W/out1.log" || fail "out1.log lacks \"$s\""
done
[ "$(grep -c '^GET /latest' "$W/server.log" 2>/dev/null)" -ge 2 ] || fail "no second /latest from the relaunched copy"
[ -f "$W/install/UPDATED.txt" ] || fail "UPDATED.txt missing"
ls "$W/install"/*.old >/dev/null 2>&1 && fail "*.old left: $(ls "$W/install"/*.old)"
[ -e "$W/install/update_tmp" ] && fail "update_tmp left"
[ $FAIL = 0 ] && echo "PASS" || { echo "FAILED"; exit 1; }

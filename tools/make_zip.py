"""The release zip, Galaxy2Coop-v<version>.zip, from a built bin/: what players need, nothing of the game itself or of the owner's.

    python tools/make_zip.py <version> [outdir]

Build the release first (cmake -DG2C_RELEASE=ON -DG2C_VERSION=<version>): the exe has to say "v<version> Beta".
The zip's folder is Galaxy2Coop/, which is what the in-game updater (src/updater.cpp) expects.
G2C_ZIP_BIN names another folder than <repo>/bin (a second build tree, for testing the updater).
"""
import hashlib
import os
import sys
import zipfile

if len(sys.argv) < 2:
    sys.exit(__doc__)
version = sys.argv[1]
repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
bin_ = os.environ.get('G2C_ZIP_BIN') or os.path.join(repo, 'bin')
outdir = sys.argv[2] if len(sys.argv) > 2 else os.getcwd()
out = os.path.join(outdir, 'Galaxy2Coop-v%s.zip' % version)

exe = open(os.path.join(bin_, 'Galaxy2Coop.exe'), 'rb').read()
assert ('v%s Beta' % version).encode() in exe, 'Galaxy2Coop.exe is not a release build of v%s (cmake -DG2C_RELEASE=ON -DG2C_VERSION=%s)' % (version, version)

howto = open(os.path.join(repo, 'tools', 'release', 'HOW TO PLAY.txt'), encoding='utf-8').read()
files = ['Galaxy2Coop.exe', 'dxcompiler.dll', 'dxcompiler-LICENSE-LLVM.txt', 'dxcompiler-LICENSE-MIT.txt',
         'data/coop_sync_actors.txt', 'data/coop_sync_bosses.txt', 'data/sb4e01_symbols.txt']
for sub in ('data/flags', 'data/loading', 'mods/ObjectData', 'mods/icons', 'mods/voices'):
    for root, _, names in os.walk(os.path.join(bin_, sub)):
        for n in sorted(names):
            files.append(os.path.relpath(os.path.join(root, n), bin_).replace('\\', '/'))
os.makedirs(outdir, exist_ok=True)
with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for f in files:
        z.write(os.path.join(bin_, f), 'Galaxy2Coop/' + f)
    z.writestr('Galaxy2Coop/HOW TO PLAY.txt', howto.replace('\n', '\r\n'))
    z.write(os.path.join(repo, 'tools', 'release', 'Diagnose.bat'), 'Galaxy2Coop/Diagnose.bat')
    # the modding guide and the tools it names (they need Python, numpy and Pillow)
    z.write(os.path.join(repo, 'MODDING.md'), 'Galaxy2Coop/MODDING.md')
    z.write(os.path.join(repo, 'docs', 'MODDING_RIGGING.md'), 'Galaxy2Coop/docs/MODDING_RIGGING.md')  # (MODDING.md links it there)
    for t in ('model2arc.py', 'icon2tga.py', 'blender_rig.py'):
        z.write(os.path.join(repo, 'tools', t), 'Galaxy2Coop/tools/' + t)
    # Room Server kit: the relay exe + source, the bat and the guide.
    rs = os.path.join(repo, 'tools', 'coop_relay')
    for src, dst in (('build/Release/coop_relay.exe', 'coop_relay.exe'), ('coop_relay.cpp', 'coop_relay.cpp'),
                     ('Start Room Server.bat', 'Start Room Server.bat'), ('HOST YOUR OWN ROOM SERVER.txt', 'HOST YOUR OWN ROOM SERVER.txt')):
        z.write(os.path.join(rs, src), 'Galaxy2Coop/Room Server/' + dst)
    # (no setup_server.sh: a root-install script got the zip flagged by Windows Defender; the guide links it on GitHub)
print(len(files) + 11, 'files', os.path.getsize(out), 'bytes')
print('sha256', hashlib.sha256(open(out, 'rb').read()).hexdigest())

"""Writes the app's third-party notices (Licenses, on the launcher's Game Files screen) from pinned sources.

Run by make-notices.sh; see there for the inputs. Output: <out>/index.tsv (one component per line:
kind, name, version, license, notice file; kind is app, native, rust or android) and the notice files it names. Same inputs, same bytes.
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys

ANDROID_TARGET = "aarch64-linux-android"
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense)", re.IGNORECASE)

# Khronos headers SDL builds against on Android; their license comments go in one notice.
KHRONOS_HEADERS = ("KHR/khrplatform.h", "EGL/egl.h", "GLES2/gl2.h", "vulkan/vulkan_core.h")

# Maven groups (or group:artifact) in the release runtime classpath, all published under
# Apache-2.0 (their POMs say so). One not listed here fails the script, so a new library's
# license gets looked at before it ships.
APACHE_GROUPS = (
    "androidx.",
    "com.google.guava",
    "org.jetbrains",
    "org.jspecify",
)

# What a crate carries of others': C libraries a -sys crate builds (sb4-disc's WIA and RVZ
# readers), and fonts. Their own license files, below the crate's root, go in its notice too.
BUNDLED = {
    "bzip2-sys": ("bzip2-1.0.8/LICENSE",),
    "epaint_default_fonts": (
        "fonts/Hack-Regular.txt",
        "fonts/OFL.txt",
        "fonts/UFL.txt",
        "fonts/emoji-icon-font-mit-license.txt",
    ),
    "liblzma-sys": ("xz/COPYING", "xz/COPYING.0BSD"),
}


def read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


def script_var(path, name):
    match = re.search(rf"^{name}=(\S+)$", read(path), re.MULTILINE)
    if not match:
        sys.exit(f"{path}: no {name}=")
    return match.group(1)


def normalize(text):
    return text.replace("\r\n", "\n").replace("\r", "\n").strip("\n") + "\n"


class Notices:
    def __init__(self, out):
        self.out = out
        self.rows = []
        self.files = {}

    def add(self, kind, name, version, license_name, text, file_name):
        """One component; identical texts share the first file written for them."""
        text = normalize(text)
        digest = hashlib.sha256(text.encode()).hexdigest()
        if digest not in self.files:
            taken = {name for name, _ in self.files.values()}
            stem, ext = os.path.splitext(file_name)
            n = 2
            while file_name in taken:
                file_name = f"{stem}-{n}{ext}"
                n += 1
            self.files[digest] = (file_name, text)
        self.rows.append((kind, name, version, license_name, self.files[digest][0]))

    def write(self):
        os.makedirs(self.out, exist_ok=True)
        keep = {"index.tsv"} | {name for name, _ in self.files.values()}
        for name in os.listdir(self.out):
            if name not in keep:
                os.remove(os.path.join(self.out, name))
        for name, text in self.files.values():
            with open(os.path.join(self.out, name), "w", encoding="utf-8", newline="\n") as f:
                f.write(text)
        with open(os.path.join(self.out, "index.tsv"), "w", encoding="utf-8", newline="\n") as f:
            for row in self.rows:
                if any("\t" in field or "\n" in field for field in row):
                    sys.exit(f"tab or newline in {row}")
                f.write("\t".join(row) + "\n")


def comment_around(path, marker=None):
    """The /* ... */ comment holding [marker], or the file's first comment."""
    text = read(path)
    at = text.index(marker) if marker else text.index("/*")
    start = text.rindex("/*", 0, at + 2)
    return text[start : text.index("*/", at) + 2]


def sdl_notices(notices, android, apache):
    """SDL and the code from others built into libSDL3.so for Android, from its pinned source."""
    version = script_var(os.path.join(android, "fetch-sdl.sh"), "VERSION")
    src = os.path.join(android, "app", "libs", "sdl-src")

    def path(*parts):
        return os.path.join(src, *parts)

    notices.add("native", "SDL", version, "Zlib", read(path("LICENSE.txt")), "sdl-LICENSE.txt")
    hidapi = "\n".join(
        f"--- {name} ---\n\n{read(path('src', 'hidapi', name)).strip()}\n"
        for name in ("LICENSE.txt", "LICENSE-bsd.txt", "LICENSE-orig.txt")
    )
    notices.add("native", "HIDAPI (in SDL)", version, "BSD-3-Clause OR HIDAPI", hidapi, "sdl-hidapi.txt")
    yuv2rgb = read(path("src", "video", "yuv2rgb", "LICENSE"))
    notices.add("native", "yuv2rgb (in SDL)", version, "BSD-3-Clause", yuv2rgb, "sdl-yuv2rgb.txt")
    fdlibm = comment_around(path("src", "libm", "math_private.h"))
    notices.add("native", "fdlibm (in SDL)", version, "SunPro", fdlibm, "sdl-fdlibm.txt")
    stb = comment_around(path("src", "video", "stb_image.h"), "This software is available under 2 licenses")
    notices.add("native", "stb_image (in SDL)", version, "MIT OR Unlicense", stb, "sdl-stb_image.txt")
    miniz = comment_around(path("src", "video", "miniz.h"), "This is free and unencumbered software")
    notices.add("native", "miniz (in SDL)", version, "Unlicense", miniz, "sdl-miniz.txt")
    khronos = "\n\n".join(
        f"--- {header} ---\n\n{comment_around(path('src', 'video', 'khronos', *header.split('/')))}"
        for header in KHRONOS_HEADERS
    )
    notices.add(
        "native",
        "Khronos EGL, OpenGL ES and Vulkan headers (in SDL)",
        version,
        "Apache-2.0 AND MIT",
        f"{khronos}\n\n--- Apache-2.0 ---\n\n{apache.strip()}\n",
        "sdl-khronos.txt",
    )


def shipped_crates(front):
    """Crates linked into libfaceship_front.so: normal dependencies for Android, no proc-macros."""
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", ANDROID_TARGET],
            cwd=front,
            check=True,
            capture_output=True,
            encoding="utf-8",
        ).stdout
    )
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    seen = set()
    todo = [meta["resolve"]["root"]]
    while todo:
        node = nodes[todo.pop()]
        for dep in node["deps"]:
            if not any(kind["kind"] is None for kind in dep["dep_kinds"]):
                continue
            package = packages[dep["pkg"]]
            if any("proc-macro" in target["kind"] for target in package["targets"]):
                continue
            if dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    crates = [packages[i] for i in seen if packages[i]["source"] is not None]
    return sorted(crates, key=lambda p: (p["name"], p["version"]))


def crate_text(package):
    root = os.path.dirname(package["manifest_path"])
    names = sorted(n for n in os.listdir(root) if LICENSE_FILE.match(n) and os.path.isfile(os.path.join(root, n)))
    if package.get("license_file"):
        names = sorted(set(names) | {package["license_file"]})
    bundled = BUNDLED.get(package["name"], ())
    for name in bundled:
        if not os.path.isfile(os.path.join(root, name)):
            sys.exit(f"{package['name']} {package['version']}: {name} is gone (update BUNDLED)")
    if not names and not bundled:
        return None
    parts = []
    if not names:
        parts.append(f"The crate's own code ships no license file. Its Cargo.toml says {package.get('license')}.\n")
    names += bundled
    for name in names:
        parts.append(f"--- {name} ---\n\n{read(os.path.join(root, name)).strip()}\n")
    return "\n".join(parts)


def apache_text(package, apache):
    """For a crate published without a license file that may be used under Apache-2.0: that text,
    which names nobody and so is the whole of it."""
    license_name = package.get("license") or ""
    if "Apache-2.0" not in re.split(r" OR |/|[()]", license_name):
        return None
    return (
        f"The {package['name']} crate ships no license file. Its Cargo.toml says {license_name}; it is used here\n"
        f"under the Apache License 2.0, below. Its source: {package.get('repository') or 'crates.io'}\n\n{apache.strip()}\n"
    )


def gradle_artifacts(android):
    gradle = os.path.join(android, "gradlew.bat" if os.name == "nt" else "gradlew")
    tree = subprocess.run(
        [gradle, "-q", ":app:dependencies", "--configuration", "releaseRuntimeClasspath"],
        cwd=android,
        check=True,
        capture_output=True,
        encoding="utf-8",
    ).stdout
    found = set()
    for line in tree.splitlines():
        match = re.search(r"--- ([\w.\-]+):([\w.\-]+)(?::([^\s:]+))?(?: -> (\S+))?", line)
        # (c) marks a version constraint, not a library on the classpath.
        if not match or line.endswith("(c)"):
            continue
        group, artifact, declared, resolved = match.groups()
        version = resolved or declared
        # BOMs only pin versions; nothing of theirs is in the APK.
        if version is None or artifact.endswith("-bom"):
            continue
        found.add((group, artifact, version))
    return sorted(found)


# Before the licence of the app itself.
ABOUT = """FaceShip
Copyright (C) 2026 the FaceShip contributors

This program is free software: you can redistribute it and/or modify it under the terms of the GNU
General Public License as published by the Free Software Foundation, either version 3 of the License,
or (at your option) any later version. It comes without any warranty. The licence follows.

Its source is at https://github.com/tangerineturtle1/Faceship, each release's under the tag with its
number (v1.1.4 is that of 1.1.4).

"""


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--android", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--texts", required=True, help="committed license texts (Apache-2.0, crates without a file of their own)")
    args = parser.parse_args()
    android = args.android
    notices = Notices(args.out)

    notices.add(
        "app",
        "FaceShip", "", "GPL-3.0-or-later", ABOUT + read(os.path.join(android, "..", "LICENSE")), "faceship-GPL-3.0.txt"
    )
    sdl_notices(notices, android, read(os.path.join(args.texts, "apache-2.0.txt")))
    adrenotools = os.path.join(android, "adrenotools", "libadrenotools")
    commit = script_var(os.path.join(android, "build-adrenotools.sh"), "COMMIT")[:12]
    notices.add("native", "libadrenotools", commit, "BSD-2-Clause", read(os.path.join(adrenotools, "LICENSE")), "libadrenotools-LICENSE.txt")
    notices.add(
        "native",
        "liblinkernsbypass",
        "",
        "BSD-2-Clause",
        read(os.path.join(adrenotools, "lib", "linkernsbypass", "LICENSE")),
        "liblinkernsbypass-LICENSE.txt",
    )
    notices.add(
        "native",
        "libarchive",
        script_var(os.path.join(android, "build-libarchive.sh"), "VERSION"),
        "BSD-2-Clause",
        read(os.path.join(android, "libarchive", "out", "android", "COPYING")),
        "libarchive-COPYING.txt",
    )

    apache = read(os.path.join(args.texts, "apache-2.0.txt"))
    missing = []
    for crate in shipped_crates(os.path.join(android, "front")):
        text = crate_text(crate)
        # A crate published without a license file gets one written by hand in license-texts.
        stand_in = os.path.join(args.texts, f"rust-{crate['name']}.txt")
        if text is None and os.path.isfile(stand_in):
            text = read(stand_in)
        if text is None:
            text = apache_text(crate, apache)
        if text is None:
            missing.append(f"{crate['name']} {crate['version']}")
            continue
        notices.add("rust", crate["name"], crate["version"], crate.get("license") or "", text, f"rust-{crate['name']}.txt")
    if missing:
        sys.exit("crates with no license file: " + ", ".join(missing))

    for group, artifact, version in gradle_artifacts(android):
        if not f"{group}:{artifact}".startswith(APACHE_GROUPS):
            sys.exit(f"{group}:{artifact}:{version}: license not checked (add its group to APACHE_GROUPS once it is)")
        notices.add("android", f"{group}:{artifact}", version, "Apache-2.0", apache, "apache-2.0.txt")

    notices.write()


if __name__ == "__main__":
    main()

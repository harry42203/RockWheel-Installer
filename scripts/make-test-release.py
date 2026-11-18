#!/usr/bin/env python3
"""A release folder for a test build of the app (the test-release-source
feature), laid out as GitHub serves a release, so that the app's online path
runs as it does against GitHub: the latest-release answer, the download into
the cache, the checksums, the bootloader table, the install, the check and the
eject.

    python3 -I scripts/make-test-release.py <rockbox.zip> <out folder>
        [--tag v1.4.2] [--base http://127.0.0.1:8765]
        [--bootloader <bootloader-ipodvideo.ipod>] [--games <rockbox-games.zip>]

then serve it, and start the test build:

    python3 -m http.server 8765 --bind 127.0.0.1 --directory <out folder>

<out folder>/releases/latest is the API's answer for the latest release, and
<out folder>/releases/download/<tag>/ holds rockbox.zip, the bootloader,
SHA256SUMS and, with --games, rockbox-games.zip with SHA256SUMS-games.

- rockbox.zip must be RockWheel for the iPod Video: its
  .rockbox/rockbox-info.txt says "Target: ipodvideo". Its own Version line is
  what the app and the iPod show afterwards, whatever the tag.
- The bootloader defaults to vendor/bootloader/bootloader-ipodvideo.ipod, and
  must be one of core/src/bootloaders.rs's table, as the app requires. An
  update never writes it; a first install would.
- The tag must look like a release (vN.N.N), or the app offers nothing. A test
  build also offers it to a development build (an ipod-native one).
- --base is only written into the answer's download addresses, which the app
  doesn't use: it builds them from its own RW_TEST_RELEASES.

The folder is made anew: an existing <out folder> must be empty or one this
script made (it has releases/latest).
"""
import argparse
import datetime
import hashlib
import json
import os
import re
import shutil
import sys
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(HERE)
BOOT_NAME = "bootloader-ipodvideo.ipod"


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def known_bootloaders():
    text = open(os.path.join(REPO, "core", "src", "bootloaders.rs"), encoding="utf-8").read()
    return set(re.findall(r'file_sha256:\s*"([0-9a-f]{64})"', text))


def rockbox_info(zip_path):
    with zipfile.ZipFile(zip_path) as z:
        try:
            raw = z.read(".rockbox/rockbox-info.txt")
        except KeyError:
            sys.exit(f"{zip_path}: no .rockbox/rockbox-info.txt: not a Rockbox build")
    info = {}
    for line in raw.decode("utf-8", "replace").splitlines():
        k, _, v = line.partition(":")
        info[k.strip().lower()] = v.strip()
    return info


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("zip")
    ap.add_argument("out")
    ap.add_argument("--tag", default="v1.4.2")
    ap.add_argument("--base", default="http://127.0.0.1:8765")
    ap.add_argument("--bootloader", default=os.path.join(REPO, "vendor", "bootloader", BOOT_NAME))
    ap.add_argument("--games")
    a = ap.parse_args()

    if not re.fullmatch(r"v?\d{1,6}\.\d{1,6}(\.\d{1,6})?", a.tag):
        sys.exit(f"--tag {a.tag}: a release tag looks like v1.4.2")
    info = rockbox_info(a.zip)
    if info.get("target") != "ipodvideo":
        sys.exit(f"{a.zip}: Target is {info.get('target')!r}, not ipodvideo")
    boot_sha = sha256(a.bootloader)
    if boot_sha not in known_bootloaders():
        sys.exit(f"{a.bootloader}: SHA-256 {boot_sha} isn't in core/src/bootloaders.rs: the app would refuse it")

    out = os.path.abspath(a.out)
    if os.path.exists(out):
        if os.listdir(out) and not os.path.isfile(os.path.join(out, "releases", "latest")):
            sys.exit(f"{out} isn't empty and wasn't made by this script")
        shutil.rmtree(out)
    files = os.path.join(out, "releases", "download", a.tag)
    os.makedirs(files)

    shutil.copyfile(a.zip, os.path.join(files, "rockbox.zip"))
    shutil.copyfile(a.bootloader, os.path.join(files, BOOT_NAME))
    names = ["rockbox.zip", BOOT_NAME]
    with open(os.path.join(files, "SHA256SUMS"), "w") as f:
        for n in names:
            f.write(f"{sha256(os.path.join(files, n))}  {n}\n")
    assets = names + ["SHA256SUMS"]
    if a.games:
        shutil.copyfile(a.games, os.path.join(files, "rockbox-games.zip"))
        with open(os.path.join(files, "SHA256SUMS-games"), "w") as f:
            f.write(f"{sha256(os.path.join(files, 'rockbox-games.zip'))}  rockbox-games.zip\n")
        assets += ["rockbox-games.zip", "SHA256SUMS-games"]

    base = a.base.rstrip("/")
    now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
    answer = {
        "tag_name": a.tag,
        "name": f"Test release {a.tag} ({info.get('version', '?')})",
        "published_at": now.isoformat().replace("+00:00", "Z"),
        "html_url": None,
        "body": f"Made by make-test-release.py from {os.path.basename(a.zip)} for a test build of the app.",
        "draft": False,
        "prerelease": False,
        "assets": [
            {
                "name": n,
                "size": os.path.getsize(os.path.join(files, n)),
                "browser_download_url": f"{base}/releases/download/{a.tag}/{n}",
            }
            for n in assets
        ],
    }
    with open(os.path.join(out, "releases", "latest"), "w", encoding="utf-8") as f:
        json.dump(answer, f, indent=1)
        f.write("\n")

    print(f"{out}: release {a.tag}")
    print(f"  rockbox.zip: Version {info.get('version', '?')}, SHA-256 {sha256(os.path.join(files, 'rockbox.zip'))}")
    print(f"  {BOOT_NAME}: SHA-256 {boot_sha}")
    if a.games:
        print(f"  rockbox-games.zip: SHA-256 {sha256(os.path.join(files, 'rockbox-games.zip'))}")
    print(f"serve it with: python3 -m http.server 8765 --bind 127.0.0.1 --directory {out}")


if __name__ == "__main__":
    main()

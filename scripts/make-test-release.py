#!/usr/bin/env python3
"""A release folder for a test build of the app (the test-release-source
feature), laid out as GitHub serves a release, so that the app's online path
runs as it does against GitHub: the latest-release answer, the download into
the cache, the checksums, the bootloader table, the install, the check and the
eject.

    python3 -I scripts/make-test-release.py <rockbox.zip> <out folder>
        [--also <rockbox.zip>] [--tag v1.4.2] [--base http://127.0.0.1:8765]
        [--bootloader <file>] [--also-bootloader <file>]
        [--games <rockbox-games.zip>] [--also-games <rockbox-games.zip>]

then serve it, and start the test build:

    python3 -m http.server 8765 --bind 127.0.0.1 --directory <out folder>

<out folder>/releases/latest is the API's answer for the latest release, and
<out folder>/releases/download/<tag>/ holds the firmware, the bootloaders and
SHA256SUMS and, with games, the games with SHA256SUMS-games, under the names
a release has for each iPod:

    iPod Video (Target: ipodvideo)   rockbox.zip            bootloader-ipodvideo.ipod  rockbox-games.zip
    iPod photo (Target: ipodcolor)   rockbox-ipodcolor.zip  bootloader-ipodcolor.ipod  rockbox-games-ipodcolor.zip

- Each firmware zip's .rockbox/rockbox-info.txt "Target:" line says which iPod
  it is for. The first zip is one model's; --also gives the other's, for a
  release with both. Its own Version line is what the app and the iPod show
  afterwards, whatever the tag.
- A model's bootloader defaults to vendor/bootloader/<its name>
  (--bootloader for the first zip's model, --also-bootloader for the
  other's), and must be one core/src/bootloaders.rs's table writes on that
  model, as the app requires. An update never writes it; a first install
  would. --games and --also-games go with the first zip's and --also's model.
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

# target: (firmware zip, bootloader, games zip, bootloaders.rs's model)
MODELS = {
    "ipodvideo": ("rockbox.zip", "bootloader-ipodvideo.ipod", "rockbox-games.zip", "Video"),
    "ipodcolor": ("rockbox-ipodcolor.zip", "bootloader-ipodcolor.ipod", "rockbox-games-ipodcolor.zip", "Photo"),
}


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def known_bootloaders(model):
    """The table's files to write on a model (role Writes), by SHA-256"""
    text = open(os.path.join(REPO, "core", "src", "bootloaders.rs"), encoding="utf-8").read()
    table = text.split("pub const KNOWN", 1)[1].split("];", 1)[0]
    found = set()
    for entry in table.split("Known {")[1:]:
        m = re.search(r"model:\s*Model::(\w+)", entry)
        f = re.search(r'file_sha256:\s*"([0-9a-f]{64})"', entry)
        r = re.search(r"role:\s*Role::(\w+)", entry)
        if m and f and r and m.group(1) == model and r.group(1) == "Writes":
            found.add(f.group(1))
    return found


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


def model_files(zip_path, bootloader, games):
    """(target, info, [(source, name in the release)], [games]) for one zip"""
    info = rockbox_info(zip_path)
    target = info.get("target")
    if target not in MODELS:
        sys.exit(f"{zip_path}: Target is {target!r}, neither ipodvideo nor ipodcolor")
    fw_name, boot_name, games_name, model = MODELS[target]
    boot = bootloader or os.path.join(REPO, "vendor", "bootloader", boot_name)
    if not os.path.isfile(boot):
        sys.exit(f"{boot}: no bootloader for {target}")
    boot_sha = sha256(boot)
    if boot_sha not in known_bootloaders(model):
        sys.exit(f"{boot}: SHA-256 {boot_sha} isn't one core/src/bootloaders.rs writes on the {model}: the app would refuse it")
    return target, info, [(zip_path, fw_name), (boot, boot_name)], ([(games, games_name)] if games else [])


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("zip")
    ap.add_argument("out")
    ap.add_argument("--also")
    ap.add_argument("--tag", default="v1.4.2")
    ap.add_argument("--base", default="http://127.0.0.1:8765")
    ap.add_argument("--bootloader")
    ap.add_argument("--also-bootloader")
    ap.add_argument("--games")
    ap.add_argument("--also-games")
    a = ap.parse_args()

    if not re.fullmatch(r"v?\d{1,6}\.\d{1,6}(\.\d{1,6})?", a.tag):
        sys.exit(f"--tag {a.tag}: a release tag looks like v1.4.2")
    builds = [model_files(a.zip, a.bootloader, a.games)]
    if a.also:
        builds.append(model_files(a.also, a.also_bootloader, a.also_games))
        if builds[0][0] == builds[1][0]:
            sys.exit(f"{a.zip} and {a.also} are both for {builds[0][0]}")
    elif a.also_bootloader or a.also_games:
        sys.exit("--also-bootloader and --also-games go with --also")

    out = os.path.abspath(a.out)
    if os.path.exists(out):
        if os.listdir(out) and not os.path.isfile(os.path.join(out, "releases", "latest")):
            sys.exit(f"{out} isn't empty and wasn't made by this script")
        shutil.rmtree(out)
    files = os.path.join(out, "releases", "download", a.tag)
    os.makedirs(files)

    def put(pairs, sums_name):
        for src, name in pairs:
            shutil.copyfile(src, os.path.join(files, name))
        with open(os.path.join(files, sums_name), "w") as f:
            for _, name in pairs:
                f.write(f"{sha256(os.path.join(files, name))}  {name}\n")
        return [name for _, name in pairs] + [sums_name]

    assets = put([p for b in builds for p in b[2]], "SHA256SUMS")
    games = [p for b in builds for p in b[3]]
    if games:
        assets += put(games, "SHA256SUMS-games")

    base = a.base.rstrip("/")
    now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
    versions = ", ".join(f"{b[0]} {b[1].get('version', '?')}" for b in builds)
    sources = ", ".join(os.path.basename(z) for z in [a.zip] + ([a.also] if a.also else []))
    answer = {
        "tag_name": a.tag,
        "name": f"Test release {a.tag} ({versions})",
        "published_at": now.isoformat().replace("+00:00", "Z"),
        "html_url": None,
        "body": f"Made by make-test-release.py from {sources} for a test build of the app.",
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
    for target, info, main_files, extra in builds:
        print(f"  {target}: Version {info.get('version', '?')}")
        for _, name in main_files + extra:
            print(f"    {name}: SHA-256 {sha256(os.path.join(files, name))}")
    print(f"serve it with: python3 -m http.server 8765 --bind 127.0.0.1 --directory {out}")


if __name__ == "__main__":
    main()

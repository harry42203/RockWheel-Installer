#!/usr/bin/env python3
"""The window's languages in the bundles, from its catalogs (app/ui/i18n.js's
LANGS) and app/i18n-bundle.json:

- app/macos/<lproj>.lproj/InfoPlist.strings for each catalog: the words
  macOS shows when it asks for Music (NSAppleEventsUsageDescription) and
  for removable volumes (NSRemovableVolumesUsageDescription), from the
  catalog's "system" texts; a folder this script made for a language that
  is gone is removed;
- tauri.conf.json's bundle.macOS.files (those files), and the Windows
  setup's nsis.languages (English first, the default where none matches,
  then each catalog's NSIS language once) with customLanguageFiles (each of
  them with a file in app/nsis/).

app/tests/i18n.rs checks that all of these follow the catalogs.
   python3 -I scripts/make-infoplist-strings.py"""
import json
import os
import re
import shutil

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
APP = os.path.join(ROOT, "app")
I18N = os.path.join(APP, "ui", "i18n")
OUT = os.path.join(APP, "macos")
CONF = os.path.join(APP, "tauri.conf.json")
KEYS = {"NSAppleEventsUsageDescription": "plist_apple_events", "NSRemovableVolumesUsageDescription": "plist_removable_volumes"}
MARK = "/* RockWheel: made by scripts/make-infoplist-strings.py"


def tags():
    js = open(os.path.join(APP, "ui", "i18n.js"), encoding="utf-8").read()
    block = js[js.index("const LANGS = ["):]
    block = block[: block.index("];")]
    return re.findall(r'^\s*\["([^"]+)"', block, re.M)


def catalog(tag):
    text = open(os.path.join(I18N, f"{tag}.js"), encoding="utf-8").read()
    start = text.index(f'I18N.add("{tag}", ') + len(f'I18N.add("{tag}", ')
    return json.loads(text[start:text.rindex("}") + 1])


def quote(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def main():
    bundle = json.load(open(os.path.join(APP, "i18n-bundle.json"), encoding="utf-8"))
    files, made = {}, set()
    for tag in tags():
        lproj = bundle["lproj"].get(tag, tag)
        system = catalog(tag)["system"]
        lines = [f"{MARK} from app/ui/i18n/{tag}.js */"]
        lines += [f"{quote(k)} = {quote(system[v])};" for k, v in KEYS.items()]
        d = os.path.join(OUT, f"{lproj}.lproj")
        os.makedirs(d, exist_ok=True)
        with open(os.path.join(d, "InfoPlist.strings"), "w", encoding="utf-8") as f:
            f.write("\n".join(lines) + "\n")
        files[f"Resources/{lproj}.lproj/InfoPlist.strings"] = f"macos/{lproj}.lproj/InfoPlist.strings"
        made.add(f"{lproj}.lproj")
    for d in sorted(os.listdir(OUT)):
        p = os.path.join(OUT, d, "InfoPlist.strings")
        if d.endswith(".lproj") and d not in made and os.path.isfile(p) and open(p, encoding="utf-8").read().startswith(MARK):
            shutil.rmtree(os.path.join(OUT, d))
            print("removed", d)

    # the first is the setup's default, for a system none of them matches
    languages = ["English"]
    for tag in tags():
        name = bundle["nsis"][tag]
        if name and name not in languages:
            languages.append(name)
    custom = {n: f"nsis/{n}.nsh" for n in languages if os.path.isfile(os.path.join(APP, "nsis", f"{n}.nsh"))}

    conf = open(CONF, encoding="utf-8").read()
    files_text = ",\n".join(f'        "{k}": "{v}"' for k, v in files.items())
    conf, n1 = re.subn(r'("files": \{\n)(.*?)(\n      \})', lambda m: m.group(1) + files_text + m.group(3), conf, count=1, flags=re.S)
    conf, n2 = re.subn(r'"languages": \[[^\]]*\]', '"languages": ' + json.dumps(languages, ensure_ascii=False), conf, count=1)
    custom_text = "{ " + ", ".join(f'"{k}": "{v}"' for k, v in custom.items()) + " }"
    conf, n3 = re.subn(r'"customLanguageFiles": \{[^}]*\}', lambda m: '"customLanguageFiles": ' + custom_text, conf, count=1)
    if (n1, n2, n3) != (1, 1, 1):
        raise SystemExit("tauri.conf.json: the macOS files, the NSIS languages or customLanguageFiles weren't found")
    json.loads(conf)
    with open(CONF, "w", encoding="utf-8") as f:
        f.write(conf)
    print(f"{len(files)} InfoPlist.strings; NSIS: {len(languages)} languages, {len(custom)} of our own files")


if __name__ == "__main__":
    main()

"""Builds the zip handed to players: dist/Sims4Friends-<version>.zip.

Contains sims4friends.exe, LICENSE, the licenses of the libraries in the program
(THIRD-PARTY.txt) and everything in tools/package/, in a folder Sims4Friends:

    python tools/package.py

Builds the program itself: rustc writes the paths of the source files into it,
and with them the name of the user. They are replaced here, and a program that
still names this PC is not packed.
"""
import json
import os
import re
import subprocess
import sys
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def version():
    with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as handle:
        match = re.search(r'^version\s*=\s*"([^"]+)"', handle.read(), re.M)
    if not match:
        sys.exit("no version in Cargo.toml")
    return match.group(1)


def build():
    """Builds into a target folder of its own, so that a normal build does not
    have to start over. Returns the path of the program."""
    home = os.path.expanduser("~")
    cargo = os.environ.get("CARGO_HOME") or os.path.join(home, ".cargo")
    # The last match wins: the most specific path comes last. These flags
    # replace the ones in .cargo/config.toml, so crt-static is repeated.
    flags = ["-Ctarget-feature=+crt-static"]
    flags += ["--remap-path-prefix=%s=%s" % pair for pair in ((home, "home"), (cargo, "cargo"), (ROOT, "src"))]
    flags.append("-Clink-arg=/PDBALTPATH:%_PDB%")
    target = os.path.join(ROOT, "target", "player-zip")
    env = dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), CARGO_TARGET_DIR=target)
    subprocess.run(["cargo", "build", "--release", "-p", "sims4friends"], cwd=ROOT, env=env, check=True)
    return os.path.join(target, "release", "sims4friends.exe")


def check(exe):
    """Stops if the program still contains paths of this PC."""
    with open(exe, "rb") as handle:
        data = handle.read().lower()
    for path in (os.path.expanduser("~"), ROOT):
        for text in (path, path.replace("\\", "/")):
            for coding in ("utf-8", "utf-16-le"):
                if text.lower().encode(coding) in data:
                    sys.exit("the program contains a path of this PC: %s" % text)


LICENSE_FILE = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense|ofl|ufl|.*-licen[sc]e)\b.*|hack-regular\.txt", re.I)


def third_party():
    """The text of THIRD-PARTY.txt: every library in the program with its license."""
    out = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform",
                          "x86_64-pc-windows-msvc"], cwd=ROOT, stdout=subprocess.PIPE, check=True).stdout
    data = json.loads(out.decode("utf-8"))
    packages = {p["id"]: p for p in data["packages"]}
    needs = {n["id"]: [d["pkg"] for d in n["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
             for n in data["resolve"]["nodes"]}
    todo = [i for i, p in packages.items() if p["name"] == "sims4friends"]
    used = set()
    while todo:
        package = todo.pop()
        if package not in used:
            used.add(package)
            todo += needs[package]
    libraries = sorted((packages[i] for i in used if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))

    lines = ["Sims4Friends contains these libraries. License texts follow below the list.", ""]
    texts, without = {}, []
    for p in libraries:
        name = "%s %s" % (p["name"], p["version"])
        lines.append("%s - %s - %s" % (name, p["license"], p["repository"] or ", ".join(p["authors"])))
        found = False
        base = os.path.dirname(p["manifest_path"])
        for folder in (base, os.path.join(base, "fonts")):
            for file in sorted(os.listdir(folder)) if os.path.isdir(folder) else ():
                path = os.path.join(folder, file)
                if os.path.isfile(path) and LICENSE_FILE.fullmatch(file):
                    with open(path, encoding="utf-8", errors="replace") as handle:
                        texts.setdefault("\n".join(handle.read().split("\n")).strip(), []).append(name)
                    found = found or folder == base
        if not found:
            without.append(p)
    # Some packages come without the text of their license: use the text another one brings.
    for p in without:
        name = "%s %s" % (p["name"], p["version"])
        for license, start in (("Apache-2.0", "apache license"), ("BSL-1.0", "boost software license")):
            if license in p["license"]:
                text = next((t for t in texts if t.lower().startswith(start)), None)
                if text is None:
                    sys.exit("no license text for %s" % name)
                texts[text].append(name)
                break
        else:
            if p["license"] != "CC0-1.0":  # asks for nothing
                sys.exit("no license text for %s (%s)" % (name, p["license"]))
    for text, names in texts.items():
        lines += ["", "=" * 78, "For: " + ", ".join(sorted(set(names))), "=" * 78, "", text]
    return "\n".join(lines) + "\n"


def main():
    exe = build()
    check(exe)
    extra = os.path.join(ROOT, "tools", "package")
    os.makedirs(os.path.join(ROOT, "dist"), exist_ok=True)
    target = os.path.join(ROOT, "dist", "Sims4Friends-%s.zip" % version())
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as out:
        out.write(exe, "Sims4Friends/sims4friends.exe")
        out.write(os.path.join(ROOT, "LICENSE"), "Sims4Friends/LICENSE.txt")
        out.writestr("Sims4Friends/THIRD-PARTY.txt", third_party())
        for name in sorted(os.listdir(extra)):
            out.write(os.path.join(extra, name), "Sims4Friends/" + name)
    print(target)
    with open(os.path.join(ROOT, "crates", "sims4friends", "release-keys.txt"), encoding="utf-8") as handle:
        if not [line for line in handle if line.strip() and not line.startswith("#")]:
            print("No key in release-keys.txt: this version never looks for updates (python tools/signing.py new)")


if __name__ == "__main__":
    main()

"""Signs a release, so that the launchers out there accept it as an update.

Once, to make the key (asks for a new password):

    python tools/signing.py new

For every release, after python tools/package.py:

    python tools/signing.py sign

That writes dist/update.json (version, checksums, the sections of
CHANGELOG.md and CHANGELOG.de.md) and dist/update.sig. Both belong to the GitHub release, next to the zip.

The key lies outside the repository: %USERPROFILE%/.sims4friends/release-key.pem,
or where SIMS4FRIENDS_KEY says. It is encrypted with the password. Whoever has
both can hand programs to all players; without them no launcher out there ever
accepts an update again. So keep a copy of both somewhere else.
"""
import getpass
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from package import ROOT, version  # noqa: E402

KEYS = os.path.join(ROOT, "crates", "sims4friends", "release-keys.txt")
DIST = os.path.join(ROOT, "dist")


def key_path():
    return os.environ.get("SIMS4FRIENDS_KEY") or os.path.join(os.path.expanduser("~"), ".sims4friends", "release-key.pem")


def openssl(*args, password=None):
    """Runs OpenSSL 3, the one of Git for Windows if there is no other."""
    program = shutil.which("openssl")
    git = shutil.which("git")
    if program is None and git:
        folder = subprocess.run([git, "--exec-path"], stdout=subprocess.PIPE, check=True).stdout.decode().strip()
        program = os.path.join(folder, "..", "..", "bin", "openssl.exe")
    if program is None or not os.path.isfile(program):
        sys.exit("openssl was not found (it comes with Git for Windows)")
    done = subprocess.run([program] + list(args), input=None if password is None else (password + "\n").encode("utf-8"),
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if done.returncode:
        sys.exit("openssl: %s" % done.stderr.decode("utf-8", "replace").strip())
    return done.stdout


def public_key(path, password):
    """The last 32 bytes of the public key's file are the key itself."""
    return openssl("pkey", "-in", path, "-passin", "stdin", "-pubout", "-outform", "DER", password=password)[-32:].hex()


def known_keys():
    with open(KEYS, encoding="utf-8") as handle:
        return [line.strip().lower() for line in handle if line.strip() and not line.startswith("#")]


def new_key():
    path = key_path()
    if os.path.exists(path):
        sys.exit("there is a key already: %s" % path)
    password = getpass.getpass("New password for the key (at least 12 characters): ")
    if len(password) < 12:
        sys.exit("too short")
    if getpass.getpass("Once more: ") != password:
        sys.exit("these were different")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    openssl("genpkey", "-algorithm", "ed25519", "-aes-256-cbc", "-pass", "stdin", "-out", path, password=password)
    public = public_key(path, password)
    with open(KEYS, "a", encoding="utf-8", newline="\n") as handle:
        handle.write(public + "\n")
    print("The key: %s" % path)
    print("Its public part is now in crates/sims4friends/release-keys.txt: %s" % public)
    print("Copy the file to another place and keep the password there too.")
    print("Only programs built from now on know it: python tools/package.py")


def news(number, file):
    """The section of a changelog as plain text, one line per paragraph."""
    with open(os.path.join(ROOT, file), encoding="utf-8") as handle:
        match = re.search(r"^## %s\b[^\n]*\n(.*?)(?=^## |\Z)" % re.escape(number), handle.read(), re.M | re.S)
    if not match or not match.group(1).strip():
        sys.exit("%s has no section for %s" % (file, number))
    lines = []
    for line in match.group(1).strip().split("\n"):
        text = re.sub(r"\*\*|`", "", line.strip())
        text = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", text)
        starts = not text or text.startswith(("- ", "#")) or not lines or not lines[-1] or lines[-1].startswith("#")
        if starts:
            lines.append(text)
        else:
            lines[-1] += " " + text
    return "\n".join(re.sub(r"^#+ ", "", line) for line in lines)


def manifest(zip_path, number, public):
    with open(zip_path, "rb") as handle:
        data = handle.read()
    with zipfile.ZipFile(zip_path) as archive:
        exe = archive.read("Sims4Friends/sims4friends.exe")
    if public.encode("ascii") not in exe:
        sys.exit("the program in the zip does not know this key: run python tools/package.py again")
    return {"program": "sims4friends", "version": number,
            "zip_size": len(data), "zip_sha256": hashlib.sha256(data).hexdigest(),
            "exe_size": len(exe), "exe_sha256": hashlib.sha256(exe).hexdigest(),
            "news": {"en": news(number, "CHANGELOG.md"), "de": news(number, "CHANGELOG.de.md")}}


def sign():
    number = version()
    zip_path = os.path.join(DIST, "Sims4Friends-%s.zip" % number)
    if not os.path.isfile(zip_path):
        sys.exit("%s is missing: python tools/package.py" % zip_path)
    password = getpass.getpass("Password of the key: ")
    public = public_key(key_path(), password)
    if public not in known_keys():
        sys.exit("the public part of this key is not in %s: no launcher would accept it" % KEYS)
    facts = manifest(zip_path, number, public)
    print("Sims4Friends %s, zip sha256 %s\n\n%s\n" % (number, facts["zip_sha256"], "\n\n".join(facts["news"].values())))
    text = json.dumps(facts, ensure_ascii=False, indent=1).encode("utf-8")
    with tempfile.TemporaryDirectory() as folder:
        file = os.path.join(folder, "update.json")
        with open(file, "wb") as handle:
            handle.write(text)
        signature = openssl("pkeyutl", "-sign", "-rawin", "-inkey", key_path(), "-passin", "stdin", "-in", file, password=password)
    for name, data in (("update.json", text), ("update.sig", signature.hex().encode("ascii"))):
        with open(os.path.join(DIST, name), "wb") as handle:
            handle.write(data)
        print(os.path.join(DIST, name))


if __name__ == "__main__":
    if sys.argv[1:] == ["new"]:
        new_key()
    elif sys.argv[1:] == ["sign"]:
        sign()
    else:
        sys.exit(__doc__)

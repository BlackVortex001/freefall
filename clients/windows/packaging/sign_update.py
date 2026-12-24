"""Prepare a release that the app's Update button accepts (src/freefall/update.py).

    python clients/windows/packaging/sign_update.py keygen KEY
    python clients/windows/packaging/sign_update.py sign MSI --version 0.3.40 --key KEY --out DIR

`keygen` makes the private key once and prints the public one, for
src/freefall/update_keys.json. Keep KEY outside the repository and off GitHub:
who has it can make every installed Freefall accept an installer.
`sign` writes the three files to attach to the release v<version>: the
installer, its manifest and the signature. It publishes nothing.
"""

import argparse
import base64
import hashlib
import json
import os
import stat
from datetime import datetime, timezone
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from freefall import update

ASSET = "Freefall-windows-x64.msi"


def keygen(key: Path) -> str:
    private = Ed25519PrivateKey.generate()
    key.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    if os.name != "posix":
        raise SystemExit("make the key on Linux or macOS: Windows does not keep the file private here")
    # "x": an existing key is never replaced, or installed apps refuse all updates.
    with open(os.open(key, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as f:
        f.write(base64.b64encode(private.private_bytes_raw()) + b"\n")
    return base64.b64encode(private.public_key().public_bytes_raw()).decode()


def sign(msi: Path, version: str, key: Path, out: Path, keys_file: Path | None = None) -> Path:
    if os.name == "posix" and stat.S_IMODE(key.stat().st_mode) & 0o077:
        raise SystemExit(f"{key} can be read by others: chmod 600 it first")
    private = Ed25519PrivateKey.from_private_bytes(base64.b64decode(key.read_bytes()))
    # The name build-msi.ps1 gives it: an older installer is not signed as a newer one.
    if msi.name != f"Freefall-{version}-x64.msi":
        raise SystemExit(f"{msi.name} is not the installer of version {version}")
    tag = f"v{version}"
    data = msi.read_bytes()
    manifest = {
        "schema": 1,
        "version": version,
        "tag": tag,
        "published": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "notes_url": update.Feed().releases_page + f"/tag/{tag}",
        "assets": {
            "windows-x64": {
                "name": ASSET,
                "sha256": hashlib.sha256(data).hexdigest(),
                "size": len(data),
                "publisher": None,
            }
        },
    }
    raw = json.dumps(manifest, indent=2).encode() + b"\n"
    signature = base64.b64encode(private.sign(raw)) + b"\n"
    # As the app will: with the keys in this checkout, and its strict reader.
    update.verify_signature(raw, signature, update.load_keys(keys_file))
    update.parse_manifest(raw)
    folder = out / tag
    folder.mkdir(parents=True)
    (folder / ASSET).write_bytes(data)
    (folder / update.MANIFEST_NAME).write_bytes(raw)
    (folder / update.SIGNATURE_NAME).write_bytes(signature)
    return folder


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    k = sub.add_parser("keygen")
    k.add_argument("key", type=Path)
    s = sub.add_parser("sign")
    s.add_argument("msi", type=Path)
    s.add_argument("--version", required=True)
    s.add_argument("--key", type=Path, required=True)
    s.add_argument("--out", type=Path, required=True)
    a = p.parse_args()
    print(keygen(a.key) if a.cmd == "keygen" else sign(a.msi, a.version, a.key, a.out))


if __name__ == "__main__":
    main()

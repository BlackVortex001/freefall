"""What packaging/sign_update.py writes is what the app accepts."""

import hashlib
import json
import sys
from pathlib import Path

import pytest

from fake_github import FakeGitHub
from freefall import update

sys.path.insert(0, str(Path(__file__).parents[1] / "clients/windows/packaging"))
import sign_update  # noqa: E402

MSI = b"an installer"
pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="signing is done on Linux or macOS")


@pytest.fixture
def signed(tmp_path):
    key, keys = tmp_path / "private" / "key", tmp_path / "keys.json"
    public = sign_update.keygen(key)
    keys.write_text(json.dumps({"schema": 1, "keys": [{"id": "t", "ed25519": public}]}))
    (tmp_path / "Freefall-0.3.41-x64.msi").write_bytes(MSI)
    return tmp_path, key, keys


def test_the_app_finds_and_downloads_a_signed_release(signed):
    tmp, key, keys = signed
    folder = sign_update.sign(tmp / "Freefall-0.3.41-x64.msi", "0.3.41", key, tmp / "feed", keys)
    listing = [
        {
            "tag_name": folder.name,
            "draft": False,
            "prerelease": False,
            "assets": [{"name": f.name} for f in folder.iterdir()],
        }
    ]
    (tmp / "feed" / "releases.json").write_text(json.dumps(listing))
    with FakeGitHub(tmp / "feed") as gh:
        feed = update.Feed.loopback(gh.base, keys_file=keys)
        out = update.download("0.3.40", tmp / "got", "windows-x64", feed)
    assert out["version"] == "0.3.41" and Path(out["path"]).read_bytes() == MSI
    assert out["asset"]["sha256"] == hashlib.sha256(MSI).hexdigest()


def test_a_key_is_never_replaced_or_readable_by_others(signed):
    tmp, key, keys = signed
    with pytest.raises(FileExistsError):
        sign_update.keygen(key)
    if sys.platform != "win32":
        assert key.stat().st_mode & 0o077 == 0
        key.chmod(0o644)
        with pytest.raises(SystemExit):
            sign_update.sign(tmp / "Freefall-0.3.41-x64.msi", "0.3.41", key, tmp / "feed", keys)


def test_a_key_the_app_does_not_know_signs_nothing(signed):
    tmp, _, keys = signed
    other = tmp / "other"
    sign_update.keygen(other)
    with pytest.raises(update.UpdateError):
        sign_update.sign(tmp / "Freefall-0.3.41-x64.msi", "0.3.41", other, tmp / "feed", keys)
    assert not (tmp / "feed").exists()


def test_an_older_installer_is_not_signed_as_newer(signed):
    tmp, key, keys = signed
    with pytest.raises(SystemExit):
        sign_update.sign(tmp / "Freefall-0.3.41-x64.msi", "0.3.42", key, tmp / "feed", keys)


def test_this_build_can_check_updates():
    assert len(update.load_keys()) == 1

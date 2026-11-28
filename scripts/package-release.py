#!/usr/bin/env python3
"""Build a signed local archive and record the exact source and binary hashes."""
import hashlib
import json
import pathlib
import plistlib
import subprocess
import tempfile
import importlib.util

ROOT = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("gui_sdk", ROOT / "scripts/verify-gui-sdk.py")
gui_sdk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gui_sdk)


def run(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def main():
    if run("git", "status", "--porcelain"):
        raise SystemExit("Commit project changes before building a release archive.")
    source = run("git", "rev-parse", "HEAD")
    subprocess.run(["sh", "scripts/package-app.sh", "release"], cwd=ROOT, check=True)
    if run("git", "rev-parse", "HEAD") != source or run("git", "status", "--porcelain"):
        raise SystemExit("Source changed during the build; no release archive published.")
    app = ROOT / "dist/Northstar.app"
    with (app / "Contents/Info.plist").open("rb") as stream:
        info = plistlib.load(stream)
    version = info["CFBundleShortVersionString"]
    if not version or any(c not in "0123456789.-" for c in version):
        raise SystemExit("Invalid release version.")
    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
    paths = ["MacOS/Northstar", "MacOS/NorthstarLogin", "Resources/northstar",
             "Resources/northstard", "Resources/northstar-transfer", "Resources/openvpn"]
    binaries = {path: sha256(app / "Contents" / path) for path in paths}
    basename = f"Northstar-{version}"
    with tempfile.TemporaryDirectory(prefix="release-", dir=ROOT / ".build") as temporary:
        staging = pathlib.Path(temporary)
        archive = staging / f"{basename}.zip"
        subprocess.run(["ditto", "-c", "-k", "--sequesterRsrc", "--keepParent",
                        str(app), str(archive)], check=True)
        digest = sha256(archive)
        manifest = {
            "version": version, "source_commit": source, "source_clean": True,
            "architecture": "arm64", "signing": "local ad-hoc; not notarized",
            "signature_verified": True, "binaries_sha256": binaries,
            "gui_build_versions": gui_sdk.build_versions(app / "Contents/MacOS/Northstar"),
            "archive": archive.name, "archive_sha256": digest,
        }
        if run("git", "rev-parse", "HEAD") != source or run("git", "status", "--porcelain"):
            raise SystemExit("Source changed during packaging; no release archive published.")
        (staging / f"{basename}.build.json").write_text(json.dumps(manifest, indent=2) + "\n")
        (staging / f"{basename}.zip.sha256").write_text(f"{digest}  {archive.name}\n")
        for path in staging.iterdir():
            path.replace(ROOT / "dist" / path.name)
    print(f"Archive: {ROOT / 'dist' / (basename + '.zip')}")
    print(f"Source: {source}")
    print(f"SHA-256: {digest}")


if __name__ == "__main__":
    main()

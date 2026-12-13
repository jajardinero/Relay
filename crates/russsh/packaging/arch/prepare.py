#!/usr/bin/env python3
"""Create a standalone Arch source package from this checkout."""

import argparse
import gzip
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tomllib


def main():
    root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output", type=Path, default=root / "dist/arch", help="output directory"
    )
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)

    manifest = tomllib.loads((root / "Cargo.toml").read_text())
    name = manifest["package"]["name"]
    version = manifest["package"]["version"]
    recipe = (root / "packaging/arch/PKGBUILD").read_text()
    recipe = re.sub(r"^pkgver=.*$", f"pkgver={version}", recipe, flags=re.MULTILINE)

    # An explicit allowlist includes uncommitted sources, but excludes build
    # output, .git, credentials and unrelated files in the working directory.
    inputs = [
        "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "README.md",
        "LICENSE-MIT", "LICENSE-APACHE", "src", "docs", "packaging/common",
        "packaging/arch/PKGBUILD", "packaging/arch/prepare.py",
        "packaging/arch/README.md",
    ]
    files = []
    for item in inputs:
        path = root / item
        if not path.exists():
            raise SystemExit(f"Missing required source: {path}")
        files.extend(sorted(path.rglob("*")) if path.is_dir() else [path])

    archive = output / f"{name}-{version}.tar.gz"
    epoch = int(os.environ.get("SOURCE_DATE_EPOCH", "0"))
    with archive.open("wb") as raw:
        with gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=epoch) as zipped:
            with tarfile.open(fileobj=zipped, mode="w") as tar:
                for path in sorted(files):
                    if path.is_symlink():
                        raise SystemExit(f"Source symlinks are not supported: {path}")
                    if not path.is_file():
                        continue
                    info = tar.gettarinfo(path, f"{name}-{version}/{path.relative_to(root)}")
                    info.uid = info.gid = 0
                    info.uname = info.gname = "root"
                    info.mtime = epoch
                    info.mode = 0o755 if path.suffix == ".py" else 0o644
                    with path.open("rb") as source:
                        tar.addfile(info, source)

    with archive.open("rb") as source:
        checksum = hashlib.file_digest(source, "sha256").hexdigest()
    recipe = recipe.replace("sha256sums=('SKIP')", f"sha256sums=('{checksum}')")
    (output / "PKGBUILD").write_text(recipe)
    with (output / ".SRCINFO").open("w") as srcinfo:
        subprocess.run(["makepkg", "--printsrcinfo"], cwd=output, stdout=srcinfo, check=True)
    subprocess.run(["makepkg", "--source", "--force"], cwd=output, check=True)
    print(f"\nSources ready in {output}", flush=True)
    print(f"Build on x86_64 Arch Linux or aarch64 Arch Linux ARM: cd {output} && makepkg -s")


if __name__ == "__main__":
    main()

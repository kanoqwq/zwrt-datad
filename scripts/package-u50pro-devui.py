#!/usr/bin/env python3
"""Build or stage the optional U50 Pro DevUI bundle (zwrt-devui-u50pro.tar.gz).

Can build from an external zwrt-devui checkout (default external/zwrt-devui) or
repackage a prebuilt static ARM32 binary together with start_u50pro.sh,
NotoSansSC.ttf, and eosd-assets.bin into a reproducible, SHA-256-verified archive.
"""
import argparse
import hashlib
import io
import json
import os
import shutil
import subprocess
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "build"
DEFAULT_SUBMODULE = ROOT / "external/zwrt-devui"
DEFAULT_OUTPUT = BUILD / "zwrt-devui-u50pro.tar.gz"
DEFAULT_PROVENANCE = BUILD / "zwrt-devui-provenance.json"
CACHE_OUT_ELF = Path.home() / ".cache/devui-u50pro-probe/out/zwrt-devui-u50pro"


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def verify_arm32_elf(data: bytes, label: str) -> None:
    if len(data) < 64 or data[:6] != b"\x7fELF\x01\x01" or data[18:20] != b"\x28\x00":
        raise ValueError(f"{label}: expected ELF32 little-endian ARM binary")


def add_bytes(tar: tarfile.TarFile, name: str, data: bytes, mode: int) -> None:
    info = tarfile.TarInfo(name=name)
    info.size = len(data)
    info.mode = mode
    info.uid = 0
    info.gid = 0
    info.uname = "root"
    info.gname = "root"
    info.mtime = 0
    tar.addfile(info, io.BytesIO(data))


def git_head(repo: Path) -> str:
    try:
        return subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=repo, stderr=subprocess.DEVNULL, text=True
        ).strip()
    except Exception:
        return ""


def find_existing_file(candidates):
    for p in candidates:
        if p and Path(p).is_file():
            return Path(p)
    return None


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-dir", type=Path, default=None, help="zwrt-devui checkout directory")
    parser.add_argument("--binary", type=Path, default=None, help="Prebuilt zwrt-devui-u50pro ELF (skip source build)")
    parser.add_argument("--start-script", type=Path, default=None, help="start_u50pro.sh path")
    parser.add_argument("--font", type=Path, default=None, help="NotoSansSC.ttf path")
    parser.add_argument("--font-license", type=Path, default=None, help="NotoSansSC-OFL.txt path (optional)")
    parser.add_argument("--assets", type=Path, default=None, help="eosd-assets.bin path (optional)")
    parser.add_argument("--no-eosd", action="store_true", help="Exclude eosd-assets.bin even if present")
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--provenance", type=Path, default=DEFAULT_PROVENANCE)
    args = parser.parse_args()

    source_dir = args.source_dir
    if source_dir is None and (DEFAULT_SUBMODULE / "scripts/build_u50pro.sh").is_file():
        source_dir = DEFAULT_SUBMODULE
    if source_dir is not None:
        source_dir = source_dir.resolve()

    if args.binary:
        binary_path = args.binary.resolve()
        if not binary_path.is_file():
            raise FileNotFoundError(f"DevUI binary not found: {binary_path}")
    else:
        if not source_dir or not (source_dir / "scripts/build_u50pro.sh").is_file():
            raise FileNotFoundError(
                "No --binary given and no zwrt-devui checkout found (init external/zwrt-devui or pass --source-dir)."
            )
        subprocess.run(["bash", "scripts/build_u50pro.sh"], cwd=source_dir, check=True)
        binary_path = CACHE_OUT_ELF
        if not binary_path.is_file():
            raise FileNotFoundError(f"Expected built DevUI ELF at {binary_path}")

    binary_bytes = binary_path.read_bytes()
    verify_arm32_elf(binary_bytes, str(binary_path))

    start_path = find_existing_file([
        args.start_script,
        source_dir / "scripts/start_u50pro.sh" if source_dir else None,
        DEFAULT_SUBMODULE / "scripts/start_u50pro.sh",
    ])
    if not start_path:
        raise FileNotFoundError("start_u50pro.sh not found; pass --start-script or --source-dir")
    start_bytes = start_path.read_bytes().replace(b"\r\n", b"\n")

    font_path = find_existing_file([
        args.font,
        BUILD / "devui-assets/NotoSansSC.ttf",
        source_dir / "build/NotoSansSC.ttf" if source_dir else None,
        Path("/home/kano/.cache/devui-u50pro-probe/NotoSansSC.ttf"),
    ])
    font_license_path = find_existing_file([
        args.font_license,
        font_path.parent / "NotoSansSC-OFL.txt" if font_path else None,
        BUILD / "devui-assets/NotoSansSC-OFL.txt",
    ])
    assets_path = None if args.no_eosd else find_existing_file([
        args.assets,
        BUILD / "devui-assets/eosd-assets.bin",
        source_dir / "build/eosd-assets.bin" if source_dir else None,
    ])

    files = [
        ("zwrt-devui-u50pro", binary_bytes, 0o755),
        ("start_u50pro.sh", start_bytes, 0o755),
    ]
    if font_path:
        files.append(("NotoSansSC.ttf", font_path.read_bytes(), 0o644))
    if font_license_path:
        files.append(("NotoSansSC-OFL.txt", font_license_path.read_bytes(), 0o644))
    if assets_path:
        files.append(("eosd-assets.bin", assets_path.read_bytes(), 0o644))

    manifest_lines = "".join(f"{sha256_bytes(data)}  {name}\n" for name, data, _ in files)
    files.append(("DEVUI-SHA256SUMS", manifest_lines.encode("ascii"), 0o644))

    args.output.parent.mkdir(parents=True, exist_ok=True)
    tmp_out = args.output.with_suffix(args.output.suffix + ".tmp")
    with tarfile.open(tmp_out, mode="w:gz", compresslevel=6, format=tarfile.GNU_FORMAT) as tar:
        for name, data, mode in files:
            add_bytes(tar, name, data, mode)
    os.replace(tmp_out, args.output)

    bundle_bytes = args.output.read_bytes()
    prov = {
        "bundle": args.output.name,
        "sha256": sha256_bytes(bundle_bytes),
        "bytes": len(bundle_bytes),
        "binary_sha256": sha256_bytes(binary_bytes),
        "binary_bytes": len(binary_bytes),
        "has_font": font_path is not None,
        "has_eosd": assets_path is not None,
        "files": [name for name, _, _ in files],
        "source_commit": git_head(source_dir) if source_dir else "",
    }
    args.provenance.parent.mkdir(parents=True, exist_ok=True)
    args.provenance.write_text(json.dumps(prov, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps(prov))


if __name__ == "__main__":
    main()

"""Verify the standalone Windows executable and prepare GitHub release files."""

import argparse
import hashlib
from pathlib import Path
import re
import shutil
import struct
import zipfile


ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "target" / "release" / "drover-next-ui.exe"
OUTPUT = ROOT / "dist"


def verify_pe(data):
    pe, = struct.unpack_from("<I", data, 0x3C)
    if data[:2] != b"MZ" or data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("Invalid PE executable")
    machine, count = struct.unpack_from("<HH", data, pe + 4)
    if machine != 0x8664 or struct.unpack_from("<H", data, pe + 24)[0] != 0x20B:
        raise ValueError("The release executable must target Windows x64")
    optional_size, = struct.unpack_from("<H", data, pe + 20)
    sections = [
        struct.unpack_from("<IIII", data, pe + 24 + optional_size + i * 40 + 8)
        for i in range(count)
    ]

    def file_offset(rva):
        for _, address, length, offset in sections:
            if address <= rva < address + length:
                return offset + rva - address
        raise ValueError(f"Unmapped PE address: {rva:#x}")

    def directory(index):
        return struct.unpack_from("<II", data, pe + 24 + 112 + index * 8)

    resource = file_offset(directory(2)[0])
    named, ids = struct.unpack_from("<HH", data, resource + 12)
    resources = {
        struct.unpack_from("<I", data, resource + 16 + i * 8)[0]
        for i in range(named, named + ids)
    }
    if not {3, 10, 14, 16} <= resources:
        raise ValueError("Missing embedded icon, version information or license notices")

    start, size = directory(1)
    imports = []
    start = file_offset(start)
    for offset in range(start, start + size, 20):
        descriptor = struct.unpack_from("<IIIII", data, offset)
        if not any(descriptor):
            break
        name = file_offset(descriptor[3])
        imports.append(data[name:data.index(b"\0", name)].decode("ascii").lower())
    external_runtime = [
        name for name in imports if re.search(
            r"^(?:vcruntime\d|msvcp\d|concrt\d|libgcc|libstdc\+\+|libwinpthread|wintun)",
            name,
        )
    ]
    if external_runtime:
        raise ValueError(f"Standalone executable imports an external runtime: {external_runtime}")
    return imports


def source_files():
    files = [
        ROOT / path for path in [
            ".gitignore", "Cargo.toml", "Cargo.lock", "README.md", "README.en.md", "LICENSE",
            "SECURITY.md", "THIRD_PARTY_LICENSES.html", "about.toml", "build.rs",
        ]
    ]
    types = {
        ".github": {".yml", ".yaml"},
        "assets": {".svg", ".png", ".ico", ".rc", ".hbs"},
        "driver": {".c", ".h"},
        "scripts": {".ps1", ".py"},
        "src": {".rs"},
        "tests": {".rs"},
        "docs": {".md"},
    }
    for directory, suffixes in types.items():
        files.extend(
            path for path in (ROOT / directory).rglob("*")
            if path.is_file() and not path.is_symlink() and path.suffix in suffixes
            and path.resolve().is_relative_to(ROOT)
            and "superpowers" not in path.relative_to(ROOT).parts
        )
    return sorted(files)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", default=BUILD, type=Path)
    args = parser.parse_args()
    data = args.exe.read_bytes()
    imports = verify_pe(data)
    print("Validated Windows x64 PE, embedded icon, version, licenses, and imports:", ", ".join(sorted(set(imports))))

    import tomllib
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    stem = f"Drover-Next-v{version}"
    OUTPUT.mkdir(exist_ok=True)
    exe = OUTPUT / f"{stem}-windows-x64.exe"
    shutil.copyfile(args.exe, exe)
    binary_zip = OUTPUT / f"{stem}-windows-x64.zip"
    source_zip = OUTPUT / f"{stem}-source.zip"
    with zipfile.ZipFile(binary_zip, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.write(exe, exe.name)
        for name in ("LICENSE", "THIRD_PARTY_LICENSES.html", "README.md", "README.en.md", "SECURITY.md", "docs/RELEASE.md", "docs/RELEASE-AUDIT.md", "docs/EXPERIMENTAL-WFP.md"):
            archive.write(ROOT / name, name)
        for path in sorted((ROOT / "assets/screenshots").glob("*.png")):
            archive.write(path, path.relative_to(ROOT).as_posix())
    with zipfile.ZipFile(source_zip, "w", zipfile.ZIP_DEFLATED) as archive:
        for path in source_files():
            archive.write(path, f"{stem}/{path.relative_to(ROOT).as_posix()}")
    files = [exe, binary_zip, source_zip]
    checksums = OUTPUT / f"{stem}-SHA256SUMS.txt"
    checksums.write_text(
        "".join(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n" for path in files),
        encoding="ascii",
    )
    for archive in (binary_zip, source_zip):
        with zipfile.ZipFile(archive) as zip_file:
            if zip_file.testzip() is not None:
                raise ValueError(f"Invalid release archive: {archive}")
    for path in [*files, checksums]:
        print(path)


if __name__ == "__main__":
    main()

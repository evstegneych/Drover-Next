"""Render the source SVG to the PNG and multi-size ICO used by the app."""

import argparse
from pathlib import Path
import struct
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--resvg", default="resvg", help="path to the resvg renderer")
    args = parser.parse_args()
    assets = Path(__file__).resolve().parents[1] / "assets" / "branding"
    source = assets / "drover-next.svg"
    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    with tempfile.TemporaryDirectory() as temp:
        images = []
        for size in sizes:
            path = Path(temp) / f"icon-{size}.png"
            subprocess.run(
                [args.resvg, "--width", str(size), "--height", str(size), str(source), str(path)],
                check=True,
            )
            images.append(path.read_bytes())

    header = struct.pack("<HHH", 0, 1, len(images))
    table = []
    offset = len(header) + 16 * len(images)
    for size, data in zip(sizes, images, strict=True):
        stored_size = size % 256
        table.append(struct.pack("<BBBBHHII", stored_size, stored_size, 0, 0, 1, 32, len(data), offset))
        offset += len(data)

    (assets / "drover-next.png").write_bytes(images[-1])
    (assets / "drover-next.ico").write_bytes(header + b"".join(table) + b"".join(images))


if __name__ == "__main__":
    main()

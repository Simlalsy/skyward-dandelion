#!/usr/bin/env python3
"""Pack one Skyward flashable archive that carries one recovery image per kernel.

    python3 tools/universal/make_kit.py --out universal.zip \\
        --image path/to/skyward-on-4.19.127.img \\
        --image path/to/skyward-on-4.19.325.img

A recovery runs the kernel inside its own image. So opening the data a system
encrypted needs a recovery built on the kernel that system runs; one image
cannot serve two kernels. This archive carries one image for each kernel and
the update-binary beside this script reads the kernel the installed system
boots with (from the boot partition) and writes the image built on it.

The release name of each image's kernel is read from the image itself (the
banner inside its compressed kernel), so the list in images/kernels.txt always
names the image it really belongs to.
"""

import argparse
import hashlib
import re
import sys
import zipfile
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent

UPDATER_SCRIPT = "; Skyward's recovery: the work is done by update-binary beside it.\n"

README = """Skyward recovery for the Blossom family (dandelion, angelica, angelican,
angelicain, cattail, blossom).

This archive carries one recovery image per kernel; each is the same Skyward
built on the kernel its name says. Flash it from any recovery that runs
update-binary. update-binary reads the kernel of the installed system (from
the boot partition, which a normal start uses) and writes the image built on
that kernel to the recovery partition. Nothing else is touched.

The recovery runs the kernel inside its own image, so it must be the kernel the
installed system runs to open the data that system encrypted. After changing
to a system with another kernel, flash this archive again: it picks the image
for the new system.
"""


def kernel_version(path: Path) -> str:
    """The release name in the Linux banner of the kernel inside a boot image."""
    data = path.read_bytes()
    kernel = data
    start = data.find(b"\x1f\x8b\x08", 0, 8192)
    if start >= 0:
        decompressor = zlib.decompressobj(16 + zlib.MAX_WBITS)
        try:
            kernel = decompressor.decompress(data[start:]) + decompressor.flush()
        except zlib.error:
            kernel = data
    for match in re.finditer(rb"Linux version ([^\s\x00)]+)", kernel):
        name = match.group(1).decode("ascii", "replace")
        if name == "%s" or not name[0].isdigit():
            continue
        if not re.fullmatch(r"[0-9A-Za-z._+-]+", name):
            raise SystemExit(f"{path}: the kernel banner names a release this archive cannot use: {name!r}")
        return name
    raise SystemExit(f"{path}: no Linux version banner found in the kernel")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", required=True, type=Path, help="the flashable archive to write")
    parser.add_argument("--image", action="append", required=True, type=Path, help="a recovery image; may be given again for another kernel")
    args = parser.parse_args()

    images = {}
    for path in args.image:
        version = kernel_version(path)
        if version in images:
            raise SystemExit(f"two images claim kernel {version}: {images[version]} and {path}")
        images[version] = path

    entries = []
    with zipfile.ZipFile(args.out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        info = zipfile.ZipInfo("META-INF/com/google/android/update-binary")
        info.external_attr = 0o755 << 16
        info.compress_type = zipfile.ZIP_DEFLATED
        archive.writestr(info, (HERE / "update-binary").read_bytes())
        archive.writestr("META-INF/com/google/android/updater-script", UPDATER_SCRIPT)

        listing = []
        for version in sorted(images):
            path = images[version]
            name = f"images/recovery-{version}.img"
            archive.write(path, name)
            listing.append(f"{version} recovery-{version}.img\n")
            entries.append(name)
        archive.writestr("images/kernels.txt", "".join(listing))
        archive.writestr("README.txt", README)

    print(f"wrote {args.out} ({args.out.stat().st_size} bytes)")
    for version in sorted(images):
        print(f"  {version}  {entries[sorted(images).index(version)]}  {images[version].stat().st_size} bytes")
    print("sha256", hashlib.sha256(args.out.read_bytes()).hexdigest())
    return 0


if __name__ == "__main__":
    sys.exit(main())

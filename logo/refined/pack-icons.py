"""Package rendered PNGs into the Windows ICO and macOS ICNS containers.

Frames are copied, never resampled: the colour and alpha bytes of each source
PNG reach the container unchanged.

Windows Shell, Explorer's shortcut icon extractor and NSIS `CreateShortcut`
resolve the 16-128 px frames most reliably when they are stored as uncompressed
32-bit BMP DIB images (BITMAPINFOHEADER, bottom-up BGRA pixels, 1-bit AND mask),
so only the 256 px frame keeps PNG compression - a raw 256 px DIB would add
256 KiB to every executable that embeds the icon.
"""

import argparse
from pathlib import Path
from struct import pack

from PIL import Image


ICO_SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
ICO_PNG_SIZES = (256,)
ICNS_TYPES = {
    b"icp4": 16, b"ic11": 32,
    b"icp5": 32, b"ic12": 64,
    b"ic07": 128, b"ic13": 256,
    b"ic08": 256, b"ic14": 512,
    b"ic09": 512, b"ic10": 1024,
}


def frame_path(directory: Path, size: int) -> Path:
    """Staged frames are `<size>.png`; the published `png/` folder uses `app-<size>.png`."""
    for name in (f"{size}.png", f"app-{size}.png"):
        path = directory / name
        if path.exists():
            return path
    raise FileNotFoundError(f"No {size} px frame in {directory}")


def bmp_frame(image: Image.Image) -> bytes:
    """Encode one RGBA frame as a 32-bit BMP DIB: header, XOR pixels, AND mask."""
    width, height = image.size
    rgba = image.tobytes()
    stride = width * 4
    pixels = bytearray()
    for y in range(height - 1, -1, -1):  # DIB rows are stored bottom-up
        row = bytearray(rgba[y * stride:(y + 1) * stride])
        row[0::4], row[2::4] = row[2::4], row[0::4]  # RGBA -> BGRA
        pixels += row
    mask_stride = (width + 31) // 32 * 4
    mask = bytearray(mask_stride * height)
    for y in range(height):
        row = (height - 1 - y) * mask_stride
        for x, alpha in enumerate(rgba[y * stride + 3:(y + 1) * stride:4]):
            if not alpha:  # 1 = transparent for readers that ignore the alpha channel
                mask[row + (x >> 3)] |= 0x80 >> (x & 7)
    # biHeight covers both bitmaps: the XOR pixels and the AND mask below them.
    header = pack("<IiiHHIIiiII", 40, width, height * 2, 1, 32, 0, len(pixels), 0, 0, 0, 0)
    return header + bytes(pixels) + bytes(mask)


def pack_ico(directory: Path, output: Path) -> None:
    frames = []
    for size in ICO_SIZES:
        if size in ICO_PNG_SIZES:
            frames.append((size, frame_path(directory, size).read_bytes()))
        else:
            with Image.open(frame_path(directory, size)) as png:
                frames.append((size, bmp_frame(png.convert("RGBA"))))
    offset = 6 + 16 * len(frames)
    entries = []
    for size, data in frames:
        entries.append(pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset))
        offset += len(data)
    output.write_bytes(
        pack("<HHH", 0, 1, len(frames)) + b"".join(entries) + b"".join(data for _, data in frames)
    )


def pack_icns(directory: Path, output: Path) -> None:
    # ICNS types distinguish 1x/2x backing scales even when PNG dimensions match.
    chunks = []
    for kind, size in ICNS_TYPES.items():
        png = frame_path(directory, size).read_bytes()
        chunks.append(pack(">4sI", kind, 8 + len(png)) + png)
    body = b"".join(chunks)
    output.write_bytes(pack(">4sI", b"icns", 8 + len(body)) + body)


def main() -> None:
    parser = argparse.ArgumentParser(description="Package rendered PNG frames as ICO and ICNS.")
    parser.add_argument("directory", type=Path, help="Folder holding <size>.png or app-<size>.png frames.")
    parser.add_argument("--ico", type=Path, help="Write the ICO here instead of <directory>/icon.ico.")
    parser.add_argument("--icns", type=Path, help="Write the ICNS here instead of <directory>/icon.icns.")
    args = parser.parse_args()
    outputs = [args.ico, args.icns]
    if not any(outputs):
        outputs = [args.directory / "icon.ico", args.directory / "icon.icns"]
    if outputs[0]:
        pack_ico(args.directory, outputs[0])
        print(f"wrote {outputs[0]} ({len(ICO_SIZES)} frames)")
    if outputs[1]:
        pack_icns(args.directory, outputs[1])
        print(f"wrote {outputs[1]} ({len(ICNS_TYPES)} frames)")


if __name__ == "__main__":
    main()

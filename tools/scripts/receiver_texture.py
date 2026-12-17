"""Build a WestPlay receiver texture and print its SII tag and registration."""
import argparse
from fractions import Fraction
from pathlib import Path
import struct

# Wire format shared with crates/shared/src/receiver.rs. Each role has one
# frame-width of addresses per orientation. Each odd DDS width carries one
# u64 registry word, with the padding row selecting the bit.
FRAME_W, FRAME_H = 1280, 720
ROLES = ("controller", "mirror")
ORIENTATIONS = 2
ROWS = 8 * struct.calcsize("<Q")


def length(text):
    try:
        value = Fraction(text)
    except (ValueError, ZeroDivisionError):
        raise argparse.ArgumentTypeError("Expected a positive measurement") from None
    if value <= 0:
        raise argparse.ArgumentTypeError("Expected a positive measurement")
    return value


def texture(width, height, role):
    """Encode physical dimensions using the same integer rounding as Receiver::new."""
    if width <= 0 or height <= 0:
        raise ValueError("Both measurements must be positive")
    aspect = Fraction(width) / Fraction(height)
    short, long = sorted((aspect.numerator, aspect.denominator))
    units = max(1, (short * FRAME_W + long // 2) // long)
    group = ROLES.index(role) * ORIENTATIONS + int(aspect < 1)
    column, row = divmod(group * FRAME_W + units - 1, ROWS)
    return FRAME_W + 1 + 2 * column, FRAME_H + 1 + row


def image_tag(files, size):
    """Add one MAT, TOBJ and transparent DDS per encoded size."""
    width, height = size
    name = f"flex_{width}_{height}"
    base = "material/ui/westplay/" + name
    if base + ".dds" not in files:
        # Match game_mod.rs: a DX10 header, one 2D BGRA8 sRGB surface, no mip chain.
        data = bytearray(148 + 4 * width * height)
        data[:4] = b"DDS "
        data[84:88] = b"DX10"
        for offset, value in [(4, 124), (8, 0x1007), (12, height), (16, width),
                              (76, 32), (80, 4), (108, 0x1000), (128, 91),
                              (132, 3), (140, 1)]:
            struct.pack_into("<I", data, offset, value)
        files[base + ".dds"] = bytes(data)
        path = ("/" + base + ".dds").encode("ascii")
        # Stock UI texture object followed by path length, reserved word and path.
        header = bytes.fromhex(
            "01 0a b1 70 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 "
            "01 00 00 00 02 00 01 01 02 00 02 02 00 00 00 00 00 01 00 00"
        )
        files[base + ".tobj"] = header + struct.pack("<II", len(path), 0) + path
        files[base + ".mat"] = (
            'effect : "ui.rfx" {\n\ttexture : "texture" {\n'
            f'\t\tsource : "{name}.tobj"\n'
            '\t\tu_address : clamp\n\t\tv_address : clamp\n\t\tmip_filter : none\n\t}\n}\n'
        ).encode("ascii")
    return (f"<img src=/{base}.mat xscale=stretch yscale=stretch "
            f"left=0 right={FRAME_W / width:.10f} top=0 bottom={FRAME_H / height:.10f}>")


def main():
    cmd = argparse.ArgumentParser(description=__doc__)
    cmd.add_argument("directory", type=Path, help="Root directory of the add-on's game assets")
    cmd.add_argument("width", type=length, help="Visible physical width, in any unit")
    cmd.add_argument("height", type=length, help="Visible physical height, in the same unit")
    cmd.add_argument("--role", required=True, choices=ROLES, help="Input controller or display-only mirror")
    args = cmd.parse_args()
    size = texture(args.width, args.height, args.role)
    files = {}
    tag = image_tag(files, size)
    for relative, content in files.items():
        dest = args.directory / relative
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(content)
    print(tag)
    print(f'"{args.role}s": [[{size[0]}, {size[1]}]]')


if __name__ == "__main__":
    main()

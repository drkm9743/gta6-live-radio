"""make_logo.py - turns any image into a 256x256 station logo for TTPF Studio.

    pip install pillow numpy etcpak
    python make_logo.py my_logo.png            # -> my_logo_256.png + my_logo_BC7.dds
    python make_logo.py my_logo.png --circle   # also cut it to a circle (transparent corners)

Use the .dds with "Import DDS" when the logo texture is BC7, the .png with "Import PNG" when it is BC1.
"""
import struct
import sys

import etcpak
import numpy as np
from PIL import Image, ImageDraw


def dds_bc7(w, h, data):
    pf = struct.pack('<II4s5I', 32, 0x4, b'DX10', 0, 0, 0, 0, 0)
    hdr = struct.pack('<7I44x', 124, 0x81007, h, w, len(data), 0, 1) + pf + struct.pack('<5I', 0x1000, 0, 0, 0, 0)
    return b'DDS ' + hdr + struct.pack('<5I', 98, 3, 0, 1, 0) + data  # DXGI_FORMAT_BC7_UNORM


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    src = sys.argv[1]
    img = Image.open(src).convert('RGBA')
    side = max(img.size)
    sq = Image.new('RGBA', (side, side), (0, 0, 0, 0))
    sq.paste(img, ((side - img.width) // 2, (side - img.height) // 2))
    a = np.asarray(sq).astype(np.float32) / 255
    if '--circle' in sys.argv:
        s = 4
        m = Image.new('L', (side * s, side * s), 0)
        r = side * s * 0.4965
        c = side * s / 2
        ImageDraw.Draw(m).ellipse([c - r, c - r, c + r, c + r], fill=255)
        a[..., 3] *= np.asarray(m.resize((side, side), Image.LANCZOS), np.float32) / 255
    pm = a.copy()
    pm[..., :3] *= pm[..., 3:4]  # premultiplied resize: no dark or white fringes
    small = Image.fromarray((pm * 255 + 0.5).astype(np.uint8), 'RGBA').resize((256, 256), Image.LANCZOS)
    p = np.asarray(small).astype(np.float32) / 255
    al = p[..., 3:4]
    p[..., :3] = np.where(al > 0, p[..., :3] / np.maximum(al, 1e-6), 0)
    out = Image.fromarray((np.clip(p, 0, 1) * 255 + 0.5).astype(np.uint8), 'RGBA')
    base = src.rsplit('.', 1)[0]
    out.save(base + '_256.png')
    bc7 = etcpak.compress_bc7(bytes(np.asarray(out).tobytes()), 256, 256, etcpak.BC7CompressBlockParams())
    open(base + '_BC7.dds', 'wb').write(dds_bc7(256, 256, bc7))
    print(f'wrote {base}_256.png and {base}_BC7.dds')


if __name__ == '__main__':
    main()

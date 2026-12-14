#!/usr/bin/env python3
"""Draws the .dmg window background (660x400 points, saved at 2x).

Needs Pillow and the Inter font. The PNG it writes is committed, so builds do not run this.
"""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

S = 4  # draw large, then shrink, for smooth edges
W, H = 660, 400
BLUE = (37, 99, 235)
FONTS = Path("/usr/share/fonts/opentype/inter")


def font(name, size):
    return ImageFont.truetype(str(FONTS / name), size * S)


# A soft vertical fade. It stays light because Finder draws icon names in black here.
top, bottom = (255, 255, 255), (232, 240, 254)
img = Image.new("RGB", (1, H * S))
for y in range(H * S):
    t = y / (H * S - 1)
    img.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)))
img = img.resize((W * S, H * S))
d = ImageDraw.Draw(img)

d.text((W / 2 * S, 58 * S), "PDFx", font=font("InterDisplay-Bold.otf", 40), fill=BLUE, anchor="mm")
d.text((W / 2 * S, 96 * S), "Drag PDFx into your Applications folder",
       font=font("Inter-Regular.otf", 15), fill=(90, 100, 120), anchor="mm")

# Arrow between the two icons, which sit at x=180 and x=480, y=215.
y, x0, x1, w = 215, 290, 372, 9
d.line([(x0 * S, y * S), ((x1 - 3) * S, y * S)], fill=BLUE, width=w * S)
d.line([((x1 - 22) * S, (y - 20) * S), (x1 * S, y * S), ((x1 - 22) * S, (y + 20) * S)],
       fill=BLUE, width=w * S, joint="curve")
for px, py in [(x0, y), (x1, y), (x1 - 22, y - 20), (x1 - 22, y + 20)]:
    r = w / 2
    d.ellipse([(px - r) * S, (py - r) * S, (px + r) * S, (py + r) * S], fill=BLUE)

out = Path(__file__).resolve().parent.parent / "src-tauri" / "dmg" / "background.png"
img.resize((W * 2, H * 2), Image.LANCZOS).save(out, dpi=(144, 144))
print(out)

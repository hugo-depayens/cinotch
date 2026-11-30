"""Значок CiNotch: тёмная плитка, чёрная чёлка сверху, зелёная подсветка снизу.

python assets/make_icon.py  →  assets/icon.ico (+ icon.png для просмотра)
"""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

S = 1024  # рисуем крупно, потом уменьшаем — края получаются гладкими
OUT = Path(__file__).parent


def lerp(a, b, t):
    return a + (b - a) * t


def tile():
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    radius = int(S * 0.23)

    # Плитка с лёгким градиентом сверху вниз.
    bg = Image.new("RGBA", (S, S))
    d = ImageDraw.Draw(bg)
    top, bot = (38, 41, 48), (14, 15, 18)
    for y in range(S):
        t = y / (S - 1)
        d.line([(0, y), (S, y)], fill=tuple(int(lerp(a, b, t)) for a, b in zip(top, bot)) + (255,))
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, S - 1, S - 1], radius=radius, fill=255)

    # Зелёная подсветка снизу, как у чёлки при успешной сборке.
    glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    for y in range(int(S * 0.42), S):
        t = max(0.0, (y - S * 0.42) / (S * 0.58))
        gd.line([(0, y), (S, y)], fill=(63, 185, 80, int(200 * t ** 1.6)))
    bg = Image.alpha_composite(bg, glow)
    img.paste(bg, (0, 0), mask)

    # Чёлка: вогнутые ушки у верхнего края и скруглённый низ.
    w, h, ear, rb = S * 0.58, S * 0.25, S * 0.06, S * 0.11
    x0 = (S - w) / 2
    x1 = x0 + w
    notch = Image.new("L", (S, S), 0)
    nd = ImageDraw.Draw(notch)
    nd.rounded_rectangle([x0, -rb, x1, h], radius=rb, fill=255)
    nd.rectangle([x0 - ear, 0, x1 + ear, ear], fill=255)
    nd.ellipse([x0 - 2 * ear, 0, x0, 2 * ear], fill=0)
    nd.ellipse([x1, 0, x1 + 2 * ear, 2 * ear], fill=0)
    notch_img = Image.new("RGBA", (S, S), (5, 5, 7, 255))
    clipped = Image.new("L", (S, S), 0)
    clipped.paste(notch, (0, 0), mask)
    img.paste(notch_img, (0, 0), clipped)

    # В чёлке — точка статуса с ореолом и полоска текста.
    cy = h * 0.52
    dx = x0 + S * 0.10
    r = S * 0.042
    halo = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(halo).ellipse([dx - r * 2.2, cy - r * 2.2, dx + r * 2.2, cy + r * 2.2], fill=(63, 185, 80, 120))
    img = Image.alpha_composite(img, halo.filter(ImageFilter.GaussianBlur(S * 0.02)))
    dd = ImageDraw.Draw(img)
    dd.ellipse([dx - r, cy - r, dx + r, cy + r], fill=(63, 185, 80, 255))
    bh = S * 0.032
    dd.rounded_rectangle([dx + r * 2.4, cy - bh / 2, x1 - S * 0.09, cy + bh / 2], radius=bh / 2, fill=(225, 228, 232, 255))
    return img


def main():
    big = tile()
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    big.resize((256, 256), Image.LANCZOS).save(OUT / "icon.png")
    big.resize((256, 256), Image.LANCZOS).save(OUT / "icon.ico", sizes=[(s, s) for s in sizes])
    print("icon.ico", (OUT / "icon.ico").stat().st_size, "bytes")


if __name__ == "__main__":
    main()

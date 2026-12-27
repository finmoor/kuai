"""画 Kuai 的标志，各处用的图都从这里来：

- crates/fr-app/assets/icon.ico、icon.png（程序图标、README、安装向导）
- web/public/icon.svg（网页的标签页）
- 安卓的自适应图标（android/app/src/main/res 下的前景层、单色层、底色）

一个 K：竖笔加两根筷子，像套色印刷那样叠着，交叠的地方颜色更深；产品叫 Kuai（筷子）。
改了图案重新运行：python tools/make-icon.py（要装 Pillow），再运行 tools/installer/make-wizard-image.py。
安卓界面里的标志（Kit.kt 的 Mark）是同一组数，跟着改。
"""
import math
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

SIDE = 1024  # 图案的坐标
FINE = 4  # 先按几倍画再缩小，边缘平滑

# 一笔：粗的一头 (x, y, 半径) 到细的一头，两头是圆的
STEM = (330, 248, 76, 330, 776, 76)
UPPER = (744, 248, 76, 336, 548, 42)
LOWER = (744, 776, 76, 444, 468, 42)
DOWN, TO_TIP, TO_END = (0, 0, 0, 1), (1, 0, 0, 1), (0, 0, 1, 1)  # 渐变从哪到哪，按各笔自己的外框算
# 先后画的几层：画哪一笔、只画在哪一笔里面、颜色从什么到什么
LAYERS = [
    (STEM, None, "#7b5df0", "#5836cc", DOWN),
    (LOWER, None, "#ffa62b", "#ffc766", TO_END),
    (UPPER, None, "#c0afff", "#9478fb", TO_TIP),
    (LOWER, UPPER, "#8a55dd", "#6f41cf", DOWN),
    (UPPER, STEM, "#5a37cf", "#39209a", TO_TIP),
]
TILE = ("#ffffff", "#ece5ff")  # 底：白往下带一点紫
EDGE = "#3b1f90"  # 底外面一圈线，浅色的任务栏上也看得出边


def outline(pen):
    """一笔的两条边和两头的圆在哪接上：粗头两个点、细头两个点。"""
    x1, y1, r1, x2, y2, r2 = pen
    angle = math.atan2(y2 - y1, x2 - x1)
    open_ = math.acos((r1 - r2) / math.hypot(x2 - x1, y2 - y1))
    at = lambda x, y, r, t: (x + r * math.cos(t), y + r * math.sin(t))
    return at(x1, y1, r1, angle + open_), at(x1, y1, r1, angle - open_), at(x2, y2, r2, angle - open_), at(x2, y2, r2, angle + open_)


def path(pen) -> str:
    a, b, c, d = (f"{x:.1f} {y:.1f}" for x, y in outline(pen))
    r1, r2 = pen[2], pen[5]
    return f"M{a}A{r1} {r1} 0 1 1 {b}L{c}A{r2} {r2} 0 0 1 {d}Z"


def mask(pen) -> Image.Image:
    image = Image.new("L", (SIDE * FINE,) * 2, 0)
    d = ImageDraw.Draw(image)
    d.polygon([(x * FINE, y * FINE) for x, y in outline(pen)], fill=255)
    for x, y, r in (pen[:3], pen[3:]):
        d.ellipse([v * FINE for v in (x - r, y - r, x + r, y + r)], fill=255)
    return image


def box(pen):
    (x1, y1, r1), (x2, y2, r2) = pen[:3], pen[3:]
    return min(x1 - r1, x2 - r2), min(y1 - r1, y2 - r2), max(x1 + r1, x2 + r2), max(y1 + r1, y2 + r2)


def rgb(color: str):
    return tuple(int(color[i : i + 2], 16) for i in (1, 3, 5))


def shade(size, start: str, end: str, way) -> Image.Image:
    """渐变：渐变是直的，画一张小的放大就行。"""
    n = 64
    x1, y1, x2, y2 = way
    dx, dy = x2 - x1, y2 - y1
    small = Image.new("RGB", (n, n))
    for y in range(n):
        for x in range(n):
            t = ((x + 0.5) / n - x1) * dx + ((y + 0.5) / n - y1) * dy
            t = min(max(t / (dx * dx + dy * dy), 0), 1)
            small.putpixel((x, y), tuple(round(a + (b - a) * t) for a, b in zip(rgb(start), rgb(end))))
    return small.resize(size, Image.BICUBIC)


def mark(white: bool = False) -> Image.Image:
    """只有图案，底是透明的。`white`：全白的（安卓的单色层）。"""
    image = Image.new("RGBA", (SIDE * FINE,) * 2, (0, 0, 0, 0))
    for pen, inside, start, end, way in LAYERS:
        shape = mask(pen)
        if inside:
            shape = ImageChops.multiply(shape, mask(inside))
        x1, y1, x2, y2 = (round(v * FINE) for v in box(pen))
        color = Image.new("RGB", image.size, "white")
        if not white:
            color.paste(shade((x2 - x1, y2 - y1), start, end, way), (x1, y1))
        layer = color.convert("RGBA")
        layer.putalpha(shape)
        image.alpha_composite(layer)
    return image


def scaled(image: Image.Image, share: float) -> Image.Image:
    """绕中心放大。"""
    side = round(image.width * share)
    big = image.resize((side, side), Image.LANCZOS)
    at = (side - image.width) // 2
    return big.crop((at, at, at + image.width, at + image.width))


def icon(small: bool = False) -> Image.Image:
    """整个图标。`small`：24 像素以下用的，图案大一点，不画里面那圈白边。"""
    full = SIDE * FINE
    image = Image.new("RGBA", (full, full), (0, 0, 0, 0))

    def plate(inset: float, radius: float) -> Image.Image:
        shape = Image.new("L", (full, full), 0)
        area = [v * FINE for v in (inset, inset, SIDE - inset, SIDE - inset)]
        ImageDraw.Draw(shape).rounded_rectangle(area, radius=radius * FINE, fill=255)
        return shape

    def put(shape: Image.Image, color: Image.Image, alpha: float = 1) -> None:
        layer = color.convert("RGBA")
        layer.putalpha(shape.point(lambda v: round(v * alpha)))
        image.alpha_composite(layer)

    inset = 16 if small else 32
    put(plate(inset, 224), shade((full, full), *TILE, DOWN))
    if not small:
        put(ImageChops.subtract(plate(42, 214), plate(54, 202)), Image.new("RGB", (full, full), "white"), 0.9)
    line = 26 if small else 10
    put(ImageChops.subtract(plate(inset, 224), plate(inset + line, 224 - line)), Image.new("RGB", (full, full), EDGE), 0.16)
    image.alpha_composite(scaled(mark(), 1.14) if small else mark())
    return image


def svg() -> str:
    grads, clips, art = [], [], []

    def grad(name: str, start: str, end: str, way) -> None:
        x1, y1, x2, y2 = way
        grads.append(
            f'<linearGradient id="{name}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}">'
            f'<stop stop-color="{start}"/><stop offset="1" stop-color="{end}"/></linearGradient>'
        )

    grad("t", *TILE, DOWN)
    for at, (pen, inside, start, end, way) in enumerate(LAYERS):
        grad(f"g{at}", start, end, way)
        shape = f'<path fill="url(#g{at})" d="{path(pen)}"/>'
        if inside:
            clips.append(f'<clipPath id="c{at}"><path d="{path(inside)}"/></clipPath>')
            shape = f'<g clip-path="url(#c{at})">{shape}</g>'
        art.append(shape)
    tile = (
        '<rect x="32" y="32" width="960" height="960" rx="224" fill="url(#t)"/>'
        '<rect x="48" y="48" width="928" height="928" rx="208" fill="none" stroke="#fff" stroke-opacity=".9" stroke-width="12"/>'
        f'<rect x="37" y="37" width="950" height="950" rx="219" fill="none" stroke="{EDGE}" stroke-opacity=".16" stroke-width="10"/>'
    )
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">'
        f'<!-- tools/make-icon.py 生成 --><defs>{"".join(grads + clips)}</defs>{tile}{"".join(art)}</svg>\n'
    )


# 安卓自适应图标：图层 108dp，系统按各家的形状裁出中间约 72dp，圆的也不能切到图案
ANDROID_DENSITIES = {"mdpi": 1, "hdpi": 1.5, "xhdpi": 2, "xxhdpi": 3, "xxxhdpi": 4}
ANDROID_MARK = 58  # 整个坐标 1024 画多少 dp：图案是其中的六成


def android(root: Path) -> None:
    res = root / "android" / "app" / "src" / "main" / "res"
    for layer, art in (("foreground", mark()), ("monochrome", mark(white=True))):
        for name, scale in ANDROID_DENSITIES.items():
            px, size = round(108 * scale), round(ANDROID_MARK * scale)
            image = Image.new("RGBA", (px, px), (0, 0, 0, 0))
            image.alpha_composite(art.resize((size, size), Image.LANCZOS), ((px - size) // 2,) * 2)
            image.save(res / f"mipmap-{name}" / f"ic_launcher_{layer}.png")
    start, end = TILE
    (res / "drawable" / "ic_launcher_background.xml").write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n<!-- tools/make-icon.py 生成 -->\n'
        '<shape xmlns:android="http://schemas.android.com/apk/res/android" android:shape="rectangle">\n'
        f'    <gradient android:angle="270" android:startColor="{start}" android:endColor="{end}" />\n</shape>\n',
        encoding="utf-8",
    )
    print(f"写好了：{res}")


def main() -> None:
    root = Path(__file__).resolve().parent.parent
    out = root / "crates" / "fr-app" / "assets" / "icon.ico"
    big, small = icon(), icon(small=True)
    images = [(small if s <= 24 else big).resize((s, s), Image.LANCZOS) for s in (16, 20, 24, 32, 40, 48, 64, 128, 256)]
    images[-1].save(out, format="ICO", sizes=[i.size for i in images], append_images=images[:-1])
    images[-1].save(out.with_suffix(".png"), optimize=True)
    (root / "web" / "public" / "icon.svg").write_text(svg(), encoding="utf-8", newline="\n")
    print(f"写好了：{out}")
    android(root)


if __name__ == "__main__":
    main()

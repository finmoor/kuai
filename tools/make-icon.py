"""画 Kuai 的标志，各处用的图都从这里来：

- crates/fr-app/assets/icon.ico、icon.png（程序图标、README、安装向导）
- web/public/icon.svg（网页的标签页）
- 安卓的自适应图标（android/app/src/main/res 下的前景层、单色层、底色）、通知用的单色图标（drawable/ic_kuai.xml）

一个 K：两根筷子从右上斜到左下，竖笔叠在上面那根下面，斜腿从下面那根后面伸出来；产品叫 Kuai（筷子）。
改了图案重新运行：python tools/make-icon.py（要装 Pillow），再运行 tools/installer/make-wizard-image.py。
安卓界面里的标志（Kit.kt 的 Mark）是同一组数，跟着改：它的几条路径用 python tools/make-icon.py paths 打印。
"""
import math
import re
import sys
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

SIDE = 128  # 图案的坐标
FINE = 32  # 先按几倍画再缩小，边缘平滑

ROUND = 2.6  # 筷子粗的一头切平，两个角的圆角


class Stick:
    """一根筷子：细的一头 (x, y, 半径) 是圆的，粗的一头 (x, y, 半径) 切平。"""

    def __init__(self, x1, y1, r1, x2, y2, r2):
        self.length = math.hypot(x2 - x1, y2 - y1)
        self.from_, self.r1, self.r2 = (x1, y1), r1, r2
        self.way = ((x2 - x1) / self.length, (y2 - y1) / self.length)

    def at(self, along: float, side: float) -> str:
        (x, y), (dx, dy) = self.from_, self.way
        return f"{x + dx * along - dy * side:.2f} {y + dy * along + dx * side:.2f}"

    def half(self, along: float) -> float:
        return self.r1 + (self.r2 - self.r1) * along / self.length

    def end(self) -> str:
        """粗的一头，从一边的圆角前面画到另一边的圆角后面。"""
        near = self.length - ROUND
        return (
            f"L{self.at(near, -self.half(near))}Q{self.at(self.length, -self.r2)} {self.at(self.length, ROUND - self.r2)}"
            f"L{self.at(self.length, self.r2 - ROUND)}Q{self.at(self.length, self.r2)} {self.at(near, self.half(near))}"
        )

    def path(self) -> str:
        r = self.r1
        return f"M{self.at(0, -r)}{self.end()}L{self.at(0, r)}A{r} {r} 0 0 1 {self.at(0, -r)}Z"

    def cap(self, long: float) -> str:
        """粗的一头包着的那一段，`long` 是多长。"""
        start = self.length - long
        return f"M{self.at(start, -self.half(start))}{self.end()}L{self.at(start, self.half(start))}Z"


UPPER = Stick(30.6, 65.6, 6.4, 83.4, 24.6, 9.4)
LOWER = Stick(30.6, 98, 6.4, 100.4, 46.8, 9.4)
STEM = "M24.2 65V38C24.2 26 30 20 41.4 20H42.2C45.7 20 46.8 21.5 46.8 25.2V60Z"
LEG = "M54 74L70 62L101.5 97.5C105.6 102 104.4 106 99.4 106H89C81.5 106 77.6 104 72.8 98.6Z"

# 渐变从哪到哪、从什么颜色到什么颜色
STEM_INK = ((34, 20, 34, 66), "#b3a5f0", "#8a75e2")
LEG_INK = ((60, 72, 96, 106), "#3b2793", "#6648d4")
UPPER_INK = ((28, 70, 82, 26), "#4a31b4", "#7a60de")
LOWER_INK = ((28, 102, 99, 48), "#4a31b4", "#7a60de")
FOLD, FOLD_ALPHA = "#2f1d86", 0.5  # 竖笔和上面那根交叠的地方
CAP = ("#ddd4fc", "#c6b8fc")
CAP_SMALL = ("#b9a9f8", "#a896f2")  # 小图上这一段只有两三个像素，淡了就和底混在一起

TILE = ("#ffffff", "#ebe6fc")  # 底：白往下带一点紫
EDGE = "#3b1f90"  # 底外面一圈线，浅色的任务栏上也看得出边
# 底的形状：四边比圆角矩形鼓一点
PLATE = (
    "M45 3H83C96.8 3 103.6 3 111 7.4C115.1 9.8 118.2 12.9 120.6 17C125 24.4 125 31.2 125 45V83C125 96.8 125 103.6 120.6 111"
    "C118.2 115.1 115.1 118.2 111 120.6C103.6 125 96.8 125 83 125H45C31.2 125 24.4 125 17 120.6C12.9 118.2 9.8 115.1 7.4 111"
    "C3 103.6 3 96.8 3 83V45C3 31.2 3 24.4 7.4 17C9.8 12.9 12.9 9.8 17 7.4C24.4 3 31.2 3 45 3Z"
)
# 图案的外框正中，挪到底的正中
MIDDLE = (64.4, 61.7)


def layers(small: bool):
    """先后画的几层：路径、只画在哪条路径里面、渐变、多不透明。`small`：小图用的。"""
    long = 14 if small else 11.5
    start, end = CAP_SMALL if small else CAP
    return [
        (STEM, None, STEM_INK, 1),
        (LEG, None, LEG_INK, 1),
        (UPPER.path(), None, UPPER_INK, 1),
        (STEM, UPPER.path(), ((0, 0, 0, 1), FOLD, FOLD), FOLD_ALPHA),
        (UPPER.cap(long), None, ((70, 18, 86, 40), start, end), 1),
        (LOWER.path(), None, LOWER_INK, 1),
        (LOWER.cap(long), None, ((88, 40, 104, 62), start, end), 1),
    ]


def polygon(path: str):
    """路径 → 一圈点。只认这里用到的 M、L、H、V、C、Q、A（圆弧，小于半圈）、Z。"""
    points, steps = [], 24
    for name, rest in re.findall(r"([MLHVCQAZ])([^MLHVCQAZ]*)", path):
        v = [float(n) for n in rest.split()]
        x0, y0 = points[-1] if points else (0, 0)
        if name in "ML":
            points.append((v[0], v[1]))
        elif name == "H":
            points.append((v[0], y0))
        elif name == "V":
            points.append((x0, v[0]))
        elif name in "CQ":
            ends = [(x0, y0), *zip(v[::2], v[1::2])]
            for i in range(1, steps + 1):
                line, t = ends, i / steps
                while len(line) > 1:
                    line = [(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t) for a, b in zip(line, line[1:])]
                points.append(line[0])
        elif name == "A":
            r, (x1, y1) = v[0], v[5:7]
            dx, dy = x1 - x0, y1 - y0
            half = math.hypot(dx, dy) / 2
            off = math.sqrt(max(r * r - half * half, 0))
            cx, cy = (x0 + x1) / 2 - dy / half / 2 * off, (y0 + y1) / 2 + dx / half / 2 * off
            a, b = math.atan2(y0 - cy, x0 - cx), math.atan2(y1 - cy, x1 - cx)
            b += 2 * math.pi if b < a else 0
            points += [(cx + r * math.cos(a + (b - a) * i / steps), cy + r * math.sin(a + (b - a) * i / steps)) for i in range(1, steps + 1)]
    return points


def mask(path: str) -> Image.Image:
    image = Image.new("L", (SIDE * FINE,) * 2, 0)
    ImageDraw.Draw(image).polygon([(x * FINE, y * FINE) for x, y in polygon(path)], fill=255)
    return image


def rgb(color: str):
    return tuple(int(color[i : i + 2], 16) for i in (1, 3, 5))


def shade(ink) -> Image.Image:
    """整张图那么大的渐变：渐变是直的，画一张小的放大就行。"""
    (x1, y1, x2, y2), start, end = ink
    n = SIDE
    dx, dy = x2 - x1, y2 - y1
    small = Image.new("RGB", (n, n))
    for y in range(n):
        for x in range(n):
            t = ((x + 0.5 - x1) * dx + (y + 0.5 - y1) * dy) / (dx * dx + dy * dy)
            t = min(max(t, 0), 1)
            small.putpixel((x, y), tuple(round(a + (b - a) * t) for a, b in zip(rgb(start), rgb(end))))
    return small.resize((SIDE * FINE,) * 2, Image.BICUBIC)


def put(image: Image.Image, shape: Image.Image, color: Image.Image, alpha: float = 1) -> None:
    layer = color.convert("RGBA")
    layer.putalpha(shape.point(lambda v: round(v * alpha)))
    image.alpha_composite(layer)


def mark(small: bool = False, white: bool = False) -> Image.Image:
    """只有图案，底是透明的。`white`：全白的（安卓的单色层），两根筷子之间的缝照样透着。"""
    image = Image.new("RGBA", (SIDE * FINE,) * 2, (0, 0, 0, 0))
    for path, inside, ink, alpha in layers(small):
        shape = mask(path)
        if inside:
            shape = ImageChops.multiply(shape, mask(inside))
        put(image, shape, Image.new("RGB", image.size, "white") if white else shade(ink), 1 if white else alpha)
    return image


def scaled(image: Image.Image, share: float) -> Image.Image:
    """绕图案的正中放大，挪到正中。"""
    side = round(image.width * share)
    big = image.resize((side, side), Image.LANCZOS)
    left, top = (round((at * share - SIDE / 2) * FINE) for at in MIDDLE)
    return big.crop((left, top, left + image.width, top + image.width))


def icon(small: bool = False) -> Image.Image:
    """整个图标。`small`：24 像素以下用的，图案大一点，边上的线粗一点。"""
    image = Image.new("RGBA", (SIDE * FINE,) * 2, (0, 0, 0, 0))
    plate = mask(PLATE)
    put(image, plate, shade(((64, 3, 64, 125), *TILE)))
    line = round((3.2 if small else 1) * FINE)
    inner = plate.resize((plate.width - 2 * line,) * 2, Image.LANCZOS)
    rim = Image.new("L", plate.size, 0)
    rim.paste(inner, (line, line))
    put(image, ImageChops.subtract(plate, rim), Image.new("RGB", image.size, EDGE), 0.18)
    image.alpha_composite(scaled(mark(small), SMALL if small else 1))
    return image


SMALL = 1.14


def svg() -> str:
    """网页的标签页用，多半只画 16、32 像素：照小图的样子画。"""
    defs, art = [], []

    def grad(name: str, ink) -> str:
        (x1, y1, x2, y2), start, end = ink
        defs.append(
            f'<linearGradient id="{name}" gradientUnits="userSpaceOnUse" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}">'
            f'<stop stop-color="{start}"/><stop offset="1" stop-color="{end}"/></linearGradient>'
        )
        return f"url(#{name})"

    tile = grad("t", ((64, 3, 64, 125), *TILE))
    for at, (path, inside, ink, alpha) in enumerate(layers(small=True)):
        fill = f'fill="{ink[1]}" fill-opacity="{alpha}"' if alpha < 1 else f'fill="{grad(f"g{at}", ink)}"'
        shape = f'<path {fill} d="{path}"/>'
        if inside:
            defs.append(f'<clipPath id="c{at}"><path d="{inside}"/></clipPath>')
            shape = f'<g clip-path="url(#c{at})">{shape}</g>'
        art.append(shape)
    x, y = MIDDLE
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {SIDE} {SIDE}">'
        f'<!-- tools/make-icon.py 生成 --><defs>{"".join(defs)}</defs>'
        f'<path fill="{tile}" stroke="{EDGE}" stroke-opacity=".18" stroke-width="2" d="{PLATE}"/>'
        f'<g transform="translate(64 64) scale({SMALL}) translate(-{x} -{y})">{"".join(art)}</g></svg>\n'
    )


# 安卓自适应图标：图层 108dp，系统按各家的形状裁出中间约 72dp，圆的也不能切到图案
ANDROID_DENSITIES = {"mdpi": 1, "hdpi": 1.5, "xhdpi": 2, "xxhdpi": 3, "xxxhdpi": 4}
ANDROID_MARK = 66  # 整个坐标 128 画多少 dp：图案是其中的六成多


def android(root: Path) -> None:
    res = root / "android" / "app" / "src" / "main" / "res"
    for layer, art in (("foreground", mark()), ("monochrome", mark(white=True))):
        art = scaled(art, 1)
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
    # 状态栏、通知上的：系统只看形状，自己上色
    paths = "".join(
        f'    <path android:pathData="{path}" android:fillColor="#FF000000" />\n'
        for path in (STEM, LEG, UPPER.path(), LOWER.path())
    )
    (res / "drawable" / "ic_kuai.xml").write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n<!-- tools/make-icon.py 生成 -->\n'
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        '    android:width="24dp"\n    android:height="24dp"\n'
        '    android:viewportWidth="96"\n    android:viewportHeight="96">\n'
        '    <group android:translateX="-16" android:translateY="-14">\n'
        f'{paths}    </group>\n</vector>\n',
        encoding="utf-8",
    )
    print(f"写好了：{res}")


def main() -> None:
    if sys.argv[1:] == ["paths"]:
        for name, path in ("STEM", STEM), ("LEG", LEG), ("UPPER", UPPER.path()), ("LOWER", LOWER.path()), ("UPPER_CAP", UPPER.cap(11.5)), ("LOWER_CAP", LOWER.cap(11.5)):
            print(f'private const val {name} = "{path}"')
        return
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

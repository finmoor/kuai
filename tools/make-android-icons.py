"""把安卓版要用的图标转成矢量图，输出到 android/app/src/main/res/drawable；插件能用的图标也写给网页。

- 界面图标：Lucide（和电脑版同一份，取自 cargo 依赖 gpui-kit-assets，ISC 许可证），`ic_<名字>.xml`，
  描边，颜色由界面着色。
- 程序图标：crates/fr-app/assets/logos 里的单色形状，`logo_<名字>.xml`，填充。官方有彩色的（和电脑版、网页同一份，
  crates/fr-core/assets/art）另有 `logo_<名字>_art`：渐变的是矢量图；带模糊的矢量图画不了，画成 WebP（要 Pillow）。
- 系统标志：assets/os 里的单色形状（取自 Simple Icons，CC0；Windows 的四个方块是自己画的），`os_<名字>.xml`，名字是
  crates/fr-front/src/os.rs 认出来的。
- 插件在左栏、列表里能用的图标：名单在 crates/fr-core/src/view.rs 的 `ICONS`，照它写
  PluginIcons.kt（名字 → 资源）和 web/src/pluginIcons.ts（名字 → SVG 的内容）。

要加图标时把名字加进 ICONS 再运行：python tools/make-android-icons.py
"""
import json
import re
import subprocess
import xml.etree.ElementTree as ET
from pathlib import Path

ICONS = [
    "archive", "arrow-down", "arrow-down-to-line", "arrow-left", "arrow-right-left", "arrow-up", "arrow-up-from-line", "bell",
    "bot", "brain", "camera", "check",
    "chevron-down", "chevron-left", "chevron-right", "chevron-up", "circle", "circle-arrow-up", "circle-check", "circle-gauge", "circle-minus", "circle-x", "clock",
    "cloud-off", "code", "copy", "corner-down-left", "corner-down-right", "download", "ellipsis", "external-link", "eye", "eye-off", "file",
    "file-diff", "file-minus", "file-plus", "file-text", "file-x", "files", "fingerprint-pattern", "folder",
    "folder-search", "git-merge", "git-pull-request", "git-pull-request-closed", "globe", "hourglass", "image", "info", "keyboard",
    "layers", "layout-grid", "library", "list", "list-checks", "list-todo", "list-tree", "lock", "menu", "message-square", "minus", "monitor", "moon", "palette", "pen", "pencil", "play",
    "pin", "plug", "plus", "power", "refresh-cw", "rotate-ccw", "rotate-cw", "route", "scan-line", "search", "server", "settings",
    "shield", "shield-alert", "shield-check", "share-2", "smartphone", "sparkles", "square", "terminal", "text-wrap",
    "trash", "triangle-alert", "wrench", "x", "zap",
]
LOGOS = {
    "claude": "claude-code.svg",
    "codex": "openai.svg",
    "agy": "antigravity.svg",
    "pi": "pi.svg",
}
# 外框跟着文字的颜色，里面一块淡的（和网页 icons.tsx 里的一样）
OPENCODE = [("M8 10h8v8H8z", 0.38), ("M16 6H8v12h8V6zm4 16H4V2h16v20z", 1)]
ART = {"codex": "openai.svg", "agy": "antigravity.svg"}

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "android" / "app" / "src" / "main" / "res" / "drawable"
PLUGIN_NAMES = ROOT / "crates" / "fr-core" / "src" / "view.rs"
PLUGIN_KOTLIN = ROOT / "android/app/src/main/kotlin/io/github/finmoor/kuai/ui/PluginIcons.kt"
PLUGIN_WEB = ROOT / "web" / "src" / "pluginIcons.ts"
HEADER = '<?xml version="1.0" encoding="utf-8"?>\n<!-- tools/make-android-icons.py 生成 -->\n'


def lucide_dir() -> Path:
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1"],
            cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8",
        ).stdout
    )
    for package in meta["packages"]:
        if package["name"] == "gpui-kit-assets":
            return Path(package["manifest_path"]).parent / "assets" / "icons"
    raise SystemExit("找不到 gpui-kit-assets")


def num(value: str) -> float:
    return float(value)


def fmt(*values: float) -> str:
    return " ".join(f"{v:g}" for v in values)


def points(text: str) -> list[float]:
    return [float(v) for v in re.split(r"[\s,]+", text.strip()) if v]


def element_path(tag: str, a: dict) -> str:
    """一个 SVG 元素换成 pathData。"""
    if tag == "path":
        return a["d"]
    if tag == "line":
        return f"M{fmt(num(a['x1']), num(a['y1']))} L{fmt(num(a['x2']), num(a['y2']))}"
    if tag in ("polyline", "polygon"):
        p = points(a["points"])
        d = f"M{fmt(p[0], p[1])}" + "".join(f" L{fmt(p[i], p[i + 1])}" for i in range(2, len(p), 2))
        return d + (" Z" if tag == "polygon" else "")
    if tag in ("circle", "ellipse"):
        cx, cy = num(a["cx"]), num(a["cy"])
        rx = num(a.get("rx", a.get("r")))
        ry = num(a.get("ry", a.get("r")))
        return (
            f"M{fmt(cx - rx, cy)} A{fmt(rx, ry)} 0 1 0 {fmt(cx + rx, cy)}"
            f" A{fmt(rx, ry)} 0 1 0 {fmt(cx - rx, cy)} Z"
        )
    if tag == "rect":
        x, y = num(a.get("x", "0")), num(a.get("y", "0"))
        w, h = num(a["width"]), num(a["height"])
        rx = num(a.get("rx", a.get("ry", "0")))
        ry = num(a.get("ry", a.get("rx", "0")))
        if not rx:
            return f"M{fmt(x, y)} H{fmt(x + w)} V{fmt(y + h)} H{fmt(x)} Z"
        arc = f"A{fmt(rx, ry)} 0 0 1"
        return (
            f"M{fmt(x + rx, y)} H{fmt(x + w - rx)} {arc} {fmt(x + w, y + ry)}"
            f" V{fmt(y + h - ry)} {arc} {fmt(x + w - rx, y + h)}"
            f" H{fmt(x + rx)} {arc} {fmt(x, y + h - ry)}"
            f" V{fmt(y + ry)} {arc} {fmt(x + rx, y)} Z"
        )
    raise SystemExit(f"不认识的元素：{tag}")


def spaced(d: str) -> str:
    """压缩过的 pathData 把圆弧的两个开关和后面的数连着写（`0 01.5`），安卓不认：每个数都隔开。"""
    out = []
    for cmd, rest in re.findall(r"([MmZzLlHhVvCcSsQqTtAa])([^MmZzLlHhVvCcSsQqTtAa]*)", d):
        numbers, at = [], 0
        while at < len(rest):
            if rest[at] in " ,\n\t":
                at += 1
                continue
            flag = cmd in "Aa" and len(numbers) % 7 in (3, 4)
            found = re.compile(r"[01]" if flag else r"[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?").match(rest, at)
            numbers.append(found.group())
            at = found.end()
        out.append(cmd + " ".join(numbers))
    return "".join(out)


def shapes(svg: Path) -> tuple[list[str], list[float]]:
    root = ET.parse(svg).getroot()
    box = points(root.get("viewBox", "0 0 24 24"))
    paths = []
    for el in root.iter():
        tag = el.tag.split("}")[-1]
        if tag in ("svg", "title", "desc", "g"):
            continue
        paths.append(element_path(tag, el.attrib))
    return paths, box


def vector(box: list[float], body: str) -> str:
    x, y, w, h = box
    group_open = group_close = ""
    if x or y:
        group_open = f'    <group android:translateX="{-x:g}" android:translateY="{-y:g}">\n'
        group_close = "    </group>\n"
        body = "".join("    " + line + "\n" for line in body.splitlines())
    return (
        HEADER
        + '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        + '    android:width="24dp"\n    android:height="24dp"\n'
        + f'    android:viewportWidth="{w:g}"\n    android:viewportHeight="{h:g}">\n'
        + group_open + body + group_close
        + "</vector>\n"
    )


def gradient(svg: Path) -> str:
    """一个形状、一道渐变的标志。"""
    root = ET.parse(svg).getroot()
    find = lambda tag: [el.attrib for el in root.iter() if el.tag.split("}")[-1] == tag]
    (shape,), (line,) = find("path"), find("linearGradient")
    stops = "".join(
        f'                <item\n                    android:color="{stop["stop-color"]}"\n'
        f'                    android:offset="{num(stop.get("offset", "0")):g}" />\n'
        for stop in find("stop")
    )
    body = (
        f'    <path android:pathData="{spaced(shape["d"])}">\n        <aapt:attr name="android:fillColor">\n'
        f'            <gradient\n                android:startX="{line["x1"]}"\n                android:startY="{line["y1"]}"\n'
        f'                android:endX="{line["x2"]}"\n                android:endY="{line["y2"]}"\n'
        f'                android:type="linear">\n{stops}            </gradient>\n        </aapt:attr>\n    </path>\n'
    )
    space = 'xmlns:android="http://schemas.android.com/apk/res/android"'
    whole = vector(points(root.get("viewBox")), body)
    return whole.replace(space, space + '\n    xmlns:aapt="http://schemas.android.com/aapt"')


def outline(d: str) -> list[tuple[float, float]]:
    """只有直线和三次曲线的一圈，取成多边形。"""
    at, last, line = (0.0, 0.0), None, []
    for cmd, rest in re.findall(r"([MmLlCcSsZz])([^MmLlCcSsZz]*)", d):
        n = [float(v) for v in re.findall(r"[-+]?(?:\d+\.?\d*|\.\d+)", rest)]
        step = {"M": 2, "L": 2, "C": 6, "S": 4, "Z": 1}[cmd.upper()]
        for i in range(0, len(n), step):
            base = at if cmd.islower() else (0.0, 0.0)
            p = [(base[0] + n[k], base[1] + n[k + 1]) for k in range(i, i + step, 2)]
            if len(p) == 1:
                at, last = p[0], None
                line.append(at)
                continue
            if len(p) == 2:
                p.insert(0, (2 * at[0] - last[0], 2 * at[1] - last[1]) if last else at)
            for k in range(1, 25):
                t, u = k / 24, 1 - k / 24
                line.append(tuple(
                    u**3 * at[c] + 3 * u * u * t * p[0][c] + 3 * u * t * t * p[1][c] + t**3 * p[2][c] for c in (0, 1)
                ))
            at, last = p[2], p[1]
    return line


def painted(svg: Path, out: Path, size: int = 192) -> None:
    """几块各自模糊过的颜色叠起来，套一个形状。"""
    from PIL import Image, ImageChops, ImageDraw, ImageFilter

    root = ET.parse(svg).getroot()
    local = lambda el: el.tag.split("}")[-1]
    named = lambda text: text[text.index("#") + 1:-1]
    blur = {
        el.get("id"): num(next(one for one in el if local(one) == "feGaussianBlur").get("stdDeviation"))
        for el in root.iter() if local(el) == "filter"
    }
    # 画大一倍再缩；四周留出模糊要的边
    k, pad = size / 24 * 2, 30
    side = round((24 + pad * 2) * k)

    def filled(d: str) -> Image.Image:
        layer = Image.new("L", (side, side))
        ImageDraw.Draw(layer).polygon([((x + pad) * k, (y + pad) * k) for x, y in outline(d)], fill=255)
        return layer

    whole = Image.new("RGBA", (side, side))
    mask = next(el for el in root if local(el) == "mask")
    for group in next(el for el in root if local(el) == "g"):
        color = group[0].get("fill")
        soft = filled(group[0].get("d")).filter(ImageFilter.GaussianBlur(blur[named(group.get("filter"))] * k))
        layer = Image.new("RGBA", (side, side), color)
        layer.putalpha(soft)
        whole = Image.alpha_composite(whole, layer)
    whole.putalpha(ImageChops.multiply(whole.getchannel("A"), filled(mask[0].get("d"))))
    edge = round(pad * k)
    out.parent.mkdir(parents=True, exist_ok=True)
    whole.crop((edge, edge, side - edge, side - edge)).resize((size, size), Image.LANCZOS).save(out, "WEBP", quality=90, method=6)


def plugin_names() -> list[str]:
    text = PLUGIN_NAMES.read_text(encoding="utf-8")
    listed = re.search(r"pub const ICONS: &\[&str\] = &\[(.*?)\];", text, re.S)
    if not listed:
        raise SystemExit(f"{PLUGIN_NAMES} 里没有 ICONS")
    return re.findall(r'"([a-z0-9-]+)"', listed.group(1))


def inner(svg: Path) -> str:
    """SVG 里面的内容，写成一行。"""
    text = svg.read_text(encoding="utf-8")
    body = text[text.index(">", text.index("<svg")) + 1:text.rindex("</svg>")]
    return "".join(line.strip() for line in body.splitlines()).replace(" />", "/>")


def plugin_icons(icons: Path, names: list[str]) -> None:
    rows = "".join(f'    "{name}" to R.drawable.ic_{name.replace("-", "_")},\n' for name in names)
    PLUGIN_KOTLIN.write_text(
        "// tools/make-android-icons.py 生成\npackage io.github.finmoor.kuai.ui\n\n"
        "import io.github.finmoor.kuai.R\n\n"
        "/** 插件在左栏、列表里能用的图标（`fr_core::view::ICONS`）。 */\n"
        f"internal val PLUGIN_ICONS = mapOf(\n{rows})\n",
        encoding="utf-8",
    )
    rows = "".join(f'  "{name}": {json.dumps(inner(icons / f"{name}.svg"))},\n' for name in names)
    PLUGIN_WEB.write_text(
        "// tools/make-android-icons.py 生成\n"
        "/** 插件在左栏、列表里能用的图标（`fr_core::view::ICONS`）：24 格的 SVG 里的内容。 */\n"
        f"export const PLUGIN_ICONS: Record<string, string> = {{\n{rows}}};\n",
        encoding="utf-8",
    )


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    icons = lucide_dir()
    names = plugin_names()
    plugin_icons(icons, names)
    for name in sorted({*ICONS, *names}):
        paths, box = shapes(icons / f"{name}.svg")
        body = "".join(
            f'    <path\n        android:pathData="{d}"\n        android:strokeColor="#FF000000"\n'
            '        android:strokeWidth="1.75"\n        android:strokeLineCap="round"\n'
            '        android:strokeLineJoin="round" />\n'
            for d in paths
        )
        (OUT / f"ic_{name.replace('-', '_')}.xml").write_text(vector(box, body), encoding="utf-8")
    logos = ROOT / "crates" / "fr-app" / "assets" / "logos"
    for name, file in LOGOS.items():
        paths, box = shapes(logos / file)
        body = "".join(
            f'    <path\n        android:pathData="{d}"\n        android:fillColor="#FF000000" />\n'
            for d in paths
        )
        (OUT / f"logo_{name}.xml").write_text(vector(box, body), encoding="utf-8")
    body = "".join(
        f'    <path\n        android:pathData="{d}"\n        android:fillColor="#FF000000"\n'
        f'        android:fillType="evenOdd"\n        android:fillAlpha="{alpha:g}" />\n'
        for d, alpha in OPENCODE
    )
    (OUT / "logo_opencode.xml").write_text(vector([0, 0, 24, 24], body), encoding="utf-8")
    art = ROOT / "crates" / "fr-core" / "assets" / "art"
    for name, file in ART.items():
        if "<filter" in (art / file).read_text(encoding="utf-8"):
            painted(art / file, OUT.parent / "drawable-nodpi" / f"logo_{name}_art.webp")
        else:
            (OUT / f"logo_{name}_art.xml").write_text(gradient(art / file), encoding="utf-8")
    systems = sorted((ROOT / "assets" / "os").glob("*.svg"))
    for file in systems:
        paths, box = shapes(file)
        body = "".join(
            f'    <path\n        android:pathData="{spaced(d)}"\n        android:fillColor="#FF000000" />\n'
            for d in paths
        )
        (OUT / f"os_{file.stem}.xml").write_text(vector(box, body), encoding="utf-8")
    print(f"写好了：{OUT}（{len({*ICONS, *names})} 个图标、{len(LOGOS) + 1} 个程序图标、{len(systems)} 个系统标志）")


if __name__ == "__main__":
    main()

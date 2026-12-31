"""把安卓版要用的图标转成矢量图，输出到 android/app/src/main/res/drawable；插件能用的图标也写给网页。

- 界面图标：Lucide（和电脑版同一份，取自 cargo 依赖 gpui-kit-assets，ISC 许可证），`ic_<名字>.xml`，
  描边，颜色由界面着色。
- 程序图标：crates/fr-app/assets/logos 里的单色形状，`logo_<名字>.xml`，填充。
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
    "layers", "layout-grid", "list", "list-checks", "list-todo", "list-tree", "lock", "menu", "message-square", "minus", "monitor", "moon", "palette", "pen", "pencil", "play",
    "pin", "plug", "plus", "power", "refresh-cw", "rotate-ccw", "rotate-cw", "route", "scan-line", "search", "server", "settings",
    "shield", "shield-alert", "shield-check", "share-2", "smartphone", "sparkles", "square", "terminal", "text-wrap",
    "trash", "triangle-alert", "wrench", "x", "zap",
]
LOGOS = {
    "claude": "claude-code.svg",
    "codex": "openai.svg",
    "opencode": "opencode.svg",
    "agy": "antigravity.svg",
    "pi": "pi.svg",
}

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
    systems = sorted((ROOT / "assets" / "os").glob("*.svg"))
    for file in systems:
        paths, box = shapes(file)
        body = "".join(
            f'    <path\n        android:pathData="{spaced(d)}"\n        android:fillColor="#FF000000" />\n'
            for d in paths
        )
        (OUT / f"os_{file.stem}.xml").write_text(vector(box, body), encoding="utf-8")
    print(f"写好了：{OUT}（{len({*ICONS, *names})} 个图标、{len(LOGOS)} 个程序图标、{len(systems)} 个系统标志）")


if __name__ == "__main__":
    main()

"""把安卓版要用的图标转成矢量图，输出到 android/app/src/main/res/drawable。

- 界面图标：Lucide（和电脑版同一份，取自 cargo 依赖 gpui-kit-assets，ISC 许可证），`ic_<名字>.xml`，
  描边，颜色由界面着色。
- 程序图标：crates/fr-app/assets/logos 里的单色形状，`logo_<名字>.xml`，填充。

要加图标时把名字加进 ICONS 再运行：python tools/make-android-icons.py
"""
import json
import re
import subprocess
import xml.etree.ElementTree as ET
from pathlib import Path

ICONS = [
    "archive", "arrow-down-to-line", "arrow-left", "arrow-right-left", "arrow-up", "arrow-up-from-line", "bell",
    "bot", "brain", "camera", "check",
    "chevron-down", "chevron-right", "chevron-up", "circle", "circle-arrow-up", "circle-check", "circle-x", "clock",
    "cloud-off", "code", "copy", "corner-down-left", "download", "ellipsis-vertical", "external-link", "eye", "file",
    "file-diff", "file-minus", "file-plus", "file-text", "file-x", "files", "fingerprint-pattern", "folder",
    "folder-search", "globe", "image", "info",
    "list", "list-todo", "lock", "menu", "message-square", "monitor", "moon", "paperclip", "pen", "pencil", "play",
    "pin", "plug", "plus", "power", "refresh-cw", "route", "scan-line", "search", "server", "settings",
    "shield", "shield-alert", "shield-check", "share-2", "smartphone", "sparkles", "square", "terminal", "text-wrap",
    "trash", "triangle-alert", "wrench", "x", "zap",
]
LOGOS = {
    "claude": "claude-code.svg",
    "codex": "openai.svg",
    "opencode": "opencode.svg",
    "agy": "antigravity.svg",
    "qwen": "qwen.svg",
    "kimi": "kimi.svg",
    "copilot": "githubcopilot.svg",
}

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "android" / "app" / "src" / "main" / "res" / "drawable"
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


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    icons = lucide_dir()
    for name in ICONS:
        paths, box = shapes(icons / f"{name}.svg")
        body = "".join(
            f'    <path\n        android:pathData="{d}"\n        android:strokeColor="#FF000000"\n'
            '        android:strokeWidth="2"\n        android:strokeLineCap="round"\n'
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
    print(f"写好了：{OUT}（{len(ICONS)} 个图标、{len(LOGOS)} 个程序图标）")


if __name__ == "__main__":
    main()

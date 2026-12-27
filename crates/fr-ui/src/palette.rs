//! 配色。每套配色只定十几个颜色（背景、面板、文字的三个层级、主色、六个标志色），
//! 组件库要的上百个颜色键从它们推出来，所以各套主题的明暗关系、层级是一致的。
//!
//! 定配色时守的几条：
//! - 深色主题不用纯黑底、纯白字：底色带一点灰，正文的对比度压到 11:1 左右，长时间看不刺眼。
//! - 文字分三级：正文（`fg`）、次要（`muted`，路径、时间、说明）、最弱（`subtle`，占位符、分隔）。
//! - 主色是选中的、能点的、主要的按钮、自己说的话。选中的底是主色加透明度，叠在哪一层上都看得出；悬停、线、
//!   次要按钮是正文色加透明度，是灰的，和选中分得开。
//! - 状态各有颜色：琥珀是等待处理，红是失败、额度用完，蓝是新回复，绿只给新增的行。主色不用这几种。
//! - 边都画在里面，不占地方（[`crate::ui::Faces`]）：输入框、药丸 `field_line`，卡片、看内容的面 `card_line`。
//!
//! 「默认深色」「默认浅色」的数值和网页 `web/src/styles.css`、安卓 `Theme.kt` 是同一张表，三处一起改。

use fr_core::i18n::{tr, tr_key};
use gpui_kit::Hsla;
use gpui_kit::component::ThemeConfig;
use serde_json::{Value, json};

pub struct Palette {
    /// 设置里存的名字
    pub id: &'static str,
    /// 显示的名字（专有名词不翻译，「默认」两套翻译）
    name: &'static str,
    pub dark: bool,
    /// 主背景：列表、改动内容
    pub bg: &'static str,
    /// 侧栏、标题栏、工具栏
    pub panel: &'static str,
    /// 浮起来的东西：菜单、对话框、通知
    pub(crate) raised: &'static str,
    pub(crate) border: &'static str,
    /// 正文
    pub fg: &'static str,
    /// 次要文字
    pub muted: &'static str,
    /// 主色
    pub accent: &'static str,
    /// 主色上面的文字
    pub(crate) accent_fg: &'static str,
    pub(crate) red: &'static str,
    pub(crate) green: &'static str,
    pub(crate) yellow: &'static str,
    pub(crate) blue: &'static str,
    pub(crate) magenta: &'static str,
    pub(crate) cyan: &'static str,
    /// 另外写明的几层；没写的从上面这些推，见 [`Palette::shades`]
    pub(crate) own: Option<Shades<&'static str>>,
}

/// 从基本色推出来的、或者配色自己写明的几层颜色。
#[derive(Clone, Copy)]
pub(crate) struct Shades<T> {
    /// 最弱的字：占位符、分组标题
    pub(crate) dim: T,
    /// 输入框、卡片、药丸的底
    pub(crate) card: T,
    /// 发送键不能按时的底
    pub(crate) card_high: T,
    /// 远程页的分组栏：比左栏高一层
    pub(crate) shelf: T,
    /// 看内容的面：差异、右侧栏、代码块
    pub(crate) sheet: T,
    /// 主色的字和图标：选中的、链接
    pub(crate) act: T,
    /// 自己说的话的底
    pub(crate) bubble: T,
    /// 新回复：字，点
    pub(crate) fresh: T,
    pub(crate) fresh_dot: T,
    /// 等待处理：点和条，要人答的卡片的底和边（字是 `yellow`）
    pub(crate) wait_dot: T,
    pub(crate) wait_card: T,
    pub(crate) wait_line: T,
    /// 提交图：一条分支一个颜色
    pub(crate) lanes: [T; 5],
    /// 带透明度的：线，输入框和药丸的边，卡片和看内容的面的边，悬停，次要按钮、标签的底，选中，焦点的边
    pub(crate) line: T,
    pub(crate) field_line: T,
    pub(crate) card_line: T,
    pub(crate) hover: T,
    pub(crate) quiet: T,
    pub(crate) select: T,
    pub(crate) focus: T,
    /// 加的、删的行：底色，逐字的部分，字
    pub(crate) add: T,
    pub(crate) del: T,
    pub(crate) add_mark: T,
    pub(crate) del_mark: T,
    pub(crate) add_fg: T,
    pub(crate) del_fg: T,
    /// 两根筷子（运行中）：标志的一浅一深
    pub(crate) stick: T,
    pub(crate) stick_dark: T,
    /// 提交图上当前分支的主干，代码里的关键字
    pub(crate) trunk: T,
    /// 代码里的字符串、注释
    pub(crate) string: T,
    pub(crate) comment: T,
}

impl<T> Shades<T> {
    fn map<U>(self, f: impl Fn(T) -> U) -> Shades<U> {
        Shades {
            dim: f(self.dim),
            card: f(self.card),
            card_high: f(self.card_high),
            shelf: f(self.shelf),
            sheet: f(self.sheet),
            act: f(self.act),
            bubble: f(self.bubble),
            fresh: f(self.fresh),
            fresh_dot: f(self.fresh_dot),
            wait_dot: f(self.wait_dot),
            wait_card: f(self.wait_card),
            wait_line: f(self.wait_line),
            lanes: self.lanes.map(&f),
            line: f(self.line),
            field_line: f(self.field_line),
            card_line: f(self.card_line),
            hover: f(self.hover),
            quiet: f(self.quiet),
            select: f(self.select),
            focus: f(self.focus),
            add: f(self.add),
            del: f(self.del),
            add_mark: f(self.add_mark),
            del_mark: f(self.del_mark),
            add_fg: f(self.add_fg),
            del_fg: f(self.del_fg),
            stick: f(self.stick),
            stick_dark: f(self.stick_dark),
            trunk: f(self.trunk),
            string: f(self.string),
            comment: f(self.comment),
        }
    }
}

impl Palette {
    pub fn label(&self) -> &'static str {
        match self.id {
            "light" => tr("默认浅色"),
            "dark" => tr("默认深色"),
            _ => self.name,
        }
    }
}

pub const PALETTES: &[Palette] = &[
    Palette {
        id: "light",
        name: tr_key("默认浅色"),
        dark: false,
        // 中性灰，一个平面，主色是紫
        bg: "#fbfaf8",
        panel: "#fbfaf8",
        raised: "#ffffff",
        border: "#dcd9d3",
        fg: "#1c1b19",
        muted: "#54524c",
        accent: "#6648d4",
        accent_fg: "#ffffff",
        red: "#b52f27",
        green: "#286a35",
        yellow: "#845300",
        blue: "#245bbd",
        magenta: "#7a4e96",
        cyan: "#2f6f76",
        own: Some(Shades {
            dim: "#626059",
            card: "#ffffff",
            card_high: "#dbd8d1",
            shelf: "#ffffff",
            sheet: "#ffffff",
            act: "#5535bd",
            bubble: "#ebe5fd",
            fresh: "#245bbd",
            fresh_dot: "#1f7ae8",
            wait_dot: "#cf7f00",
            wait_card: "#fef6e7",
            wait_line: "#c87d005c",
            lanes: ["#2f6ae0", "#c8418f", "#0b8894", "#7a54d6", "#7c7d17"],
            line: "#28221626",
            field_line: "#2822162b",
            card_line: "#28221621",
            hover: "#28221611",
            quiet: "#28221622",
            select: "#7452ff2e",
            focus: "#6648d4b8",
            add: "#28823c17",
            del: "#c8322814",
            add_mark: "#28823c38",
            del_mark: "#c8322833",
            add_fg: "#286a35",
            del_fg: "#ab332b",
            stick: "#9a86ea",
            stick_dark: "#5535bd",
            trunk: "#8a5a26",
            string: "#4d6b36",
            comment: "#626059",
        }),
    },
    Palette {
        id: "dark",
        name: tr_key("默认深色"),
        dark: true,
        // 中性灰，一个平面，主色是紫
        bg: "#171716",
        panel: "#171716",
        raised: "#2e2d2a",
        border: "#363531",
        fg: "#ecebe7",
        muted: "#b0aea7",
        accent: "#7c62dd",
        accent_fg: "#ffffff",
        red: "#f68e87",
        green: "#8fc18a",
        yellow: "#e6ad4d",
        blue: "#6ba3f3",
        magenta: "#c3a3d6",
        cyan: "#8abcc0",
        own: Some(Shades {
            dim: "#9d9b93",
            card: "#232321",
            card_high: "#3b3936",
            shelf: "#272624",
            sheet: "#20201e",
            act: "#c6b8fc",
            bubble: "#332c50",
            fresh: "#6ba3f3",
            fresh_dot: "#6ba3f3",
            wait_dot: "#e6ad4d",
            wait_card: "#382f21",
            wait_line: "#e6ad4d57",
            lanes: ["#6f9bf5", "#e07ab4", "#3fb3c0", "#a78bf0", "#a5a84a"],
            line: "#fffaf01f",
            field_line: "#fffaf026",
            card_line: "#00000000",
            hover: "#fffaf013",
            quiet: "#fffaf025",
            select: "#a58cff33",
            focus: "#7c62dd",
            add: "#7ebe781c",
            del: "#f0746b1c",
            add_mark: "#7ebe7845",
            del_mark: "#f0746b47",
            add_fg: "#8fc18a",
            del_fg: "#ee8d85",
            stick: "#ddd4fc",
            stick_dark: "#9a86ea",
            trunk: "#cfa36b",
            string: "#a9bf98",
            comment: "#9d9b93",
        }),
    },
    Palette {
        id: "github-light",
        name: "GitHub Light",
        dark: false,
        bg: "#ffffff",
        panel: "#f6f8fa",
        raised: "#ffffff",
        border: "#d1d9e0",
        fg: "#1f2328",
        muted: "#59636e",
        accent: "#0969da",
        accent_fg: "#ffffff",
        red: "#d1242f",
        green: "#1a7f37",
        yellow: "#9a6700",
        blue: "#0969da",
        magenta: "#8250df",
        cyan: "#1b7c83",
        own: None,
    },
    Palette {
        id: "solarized-light",
        name: "Solarized Light",
        dark: false,
        bg: "#fdf6e3",
        panel: "#f3ecd8",
        raised: "#fdf6e3",
        border: "#ddd6c1",
        fg: "#4f666d",
        muted: "#71878c",
        accent: "#268bd2",
        accent_fg: "#fdf6e3",
        red: "#dc322f",
        green: "#859900",
        yellow: "#b58900",
        blue: "#268bd2",
        magenta: "#d33682",
        cyan: "#2aa198",
        own: None,
    },
    Palette {
        id: "catppuccin-latte",
        name: "Catppuccin Latte",
        dark: false,
        bg: "#eff1f5",
        panel: "#e6e9ef",
        raised: "#eff1f5",
        border: "#ccd0da",
        fg: "#4c4f69",
        muted: "#6c6f85",
        accent: "#1e66f5",
        accent_fg: "#eff1f5",
        red: "#d20f39",
        green: "#40a02b",
        yellow: "#df8e1d",
        blue: "#1e66f5",
        magenta: "#8839ef",
        cyan: "#179299",
        own: None,
    },
    Palette {
        id: "github-dimmed",
        name: "GitHub Dark Dimmed",
        dark: true,
        bg: "#22272e",
        panel: "#1c2128",
        raised: "#2d333b",
        border: "#444c56",
        fg: "#adbac7",
        muted: "#768390",
        accent: "#316dca",
        accent_fg: "#ffffff",
        red: "#f47067",
        green: "#57ab5a",
        yellow: "#c69026",
        blue: "#539bf5",
        magenta: "#b083f0",
        cyan: "#39c5cf",
        own: None,
    },
    Palette {
        id: "one-dark",
        name: "One Dark",
        dark: true,
        bg: "#282c34",
        panel: "#21252b",
        raised: "#2c313a",
        border: "#3b4048",
        fg: "#abb2bf",
        muted: "#7f848e",
        accent: "#4d78cc",
        accent_fg: "#ffffff",
        red: "#e06c75",
        green: "#98c379",
        yellow: "#e5c07b",
        blue: "#61afef",
        magenta: "#c678dd",
        cyan: "#56b6c2",
        own: None,
    },
    Palette {
        id: "dracula",
        name: "Dracula",
        dark: true,
        bg: "#282a36",
        panel: "#21222c",
        raised: "#343746",
        border: "#44475a",
        fg: "#e6e6e0",
        muted: "#9aa0c3",
        accent: "#bd93f9",
        accent_fg: "#21222c",
        red: "#ff5555",
        green: "#50fa7b",
        yellow: "#f1fa8c",
        blue: "#8be9fd",
        magenta: "#ff79c6",
        cyan: "#8be9fd",
        own: None,
    },
    Palette {
        id: "nord",
        name: "Nord",
        dark: true,
        bg: "#2e3440",
        panel: "#272c36",
        raised: "#3b4252",
        border: "#434c5e",
        fg: "#d8dee9",
        muted: "#9aa5b8",
        accent: "#88c0d0",
        accent_fg: "#2e3440",
        red: "#bf616a",
        green: "#a3be8c",
        yellow: "#ebcb8b",
        blue: "#81a1c1",
        magenta: "#b48ead",
        cyan: "#8fbcbb",
        own: None,
    },
    Palette {
        id: "tokyo-night",
        name: "Tokyo Night",
        dark: true,
        bg: "#1a1b26",
        panel: "#16161e",
        raised: "#24283b",
        border: "#2f3549",
        fg: "#a9b1d6",
        muted: "#737aa2",
        accent: "#7aa2f7",
        accent_fg: "#16161e",
        red: "#f7768e",
        green: "#9ece6a",
        yellow: "#e0af68",
        blue: "#7aa2f7",
        magenta: "#bb9af7",
        cyan: "#7dcfff",
        own: None,
    },
    Palette {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        dark: true,
        bg: "#1e1e2e",
        panel: "#181825",
        raised: "#313244",
        border: "#3b3d52",
        fg: "#cdd6f4",
        muted: "#9399b2",
        accent: "#89b4fa",
        accent_fg: "#1e1e2e",
        red: "#f38ba8",
        green: "#a6e3a1",
        yellow: "#f9e2af",
        blue: "#89b4fa",
        magenta: "#cba6f7",
        cyan: "#94e2d5",
        own: None,
    },
    Palette {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        dark: true,
        bg: "#282828",
        panel: "#1d2021",
        raised: "#3c3836",
        border: "#504945",
        fg: "#ebdbb2",
        muted: "#a89984",
        accent: "#83a598",
        accent_fg: "#1d2021",
        red: "#fb4934",
        green: "#b8bb26",
        yellow: "#fabd2f",
        blue: "#83a598",
        magenta: "#d3869b",
        cyan: "#8ec07c",
        own: None,
    },
    Palette {
        id: "solarized-dark",
        name: "Solarized Dark",
        dark: true,
        bg: "#002b36",
        panel: "#00252e",
        raised: "#073642",
        border: "#0e4753",
        fg: "#9aa8a8",
        muted: "#6c8188",
        accent: "#268bd2",
        accent_fg: "#fdf6e3",
        red: "#dc322f",
        green: "#859900",
        yellow: "#b58900",
        blue: "#268bd2",
        magenta: "#d33682",
        cyan: "#2aa198",
        own: None,
    },
];

/// 按 id 找配色；找不到（设置文件里是旧名字、手改错了）就用这个明暗下的默认配色。
pub fn find(id: &str, dark: bool) -> &'static Palette {
    PALETTES
        .iter()
        .find(|p| p.id == id && p.dark == dark)
        .unwrap_or_else(|| default_for(dark))
}

pub(crate) fn default_for(dark: bool) -> &'static Palette {
    PALETTES
        .iter()
        .find(|p| p.dark == dark)
        .expect("深色、浅色各至少有一套配色")
}

/// `#rrggbb` → (r, g, b)
fn rgb(hex: &str) -> (u8, u8, u8) {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    ((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// 两个颜色按比例混：`t` 是 `b` 占的份量。
pub(crate) fn mix(a: &str, b: &str, t: f32) -> String {
    let (a, b) = (rgb(a), rgb(b));
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        ch(a.0, b.0),
        ch(a.1, b.1),
        ch(a.2, b.2)
    )
}

/// 颜色加上透明度（0～1）：`#rrggbb` → `#rrggbbaa`。
fn faint(hex: &str, alpha: f32) -> String {
    format!("{hex}{:02x}", (alpha * 255.).round() as u8)
}

/// 带透明度的颜色（`#rrggbbaa`）叠在底色上是什么颜色。
fn over(faint: &str, base: &str) -> String {
    let alpha = u8::from_str_radix(faint.get(7..9).unwrap_or("ff"), 16).unwrap_or(255);
    mix(base, &faint[..7], f32::from(alpha) / 255.)
}

/// 相对亮度（WCAG），算对比度用。
fn luminance(hex: &str) -> f32 {
    let (r, g, b) = rgb(hex);
    let lin = |c: u8| {
        let c = c as f32 / 255.;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// 两个颜色的对比度（1 到 21）。
pub(crate) fn contrast(a: &str, b: &str) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color` 在这几种底上对比度都到 `least`；不够就一点点往 `toward`（正文色）里混。
fn readable(color: &str, toward: &str, bases: &[String], least: f32) -> String {
    (0..50)
        .map(|step| mix(color, toward, step as f32 / 50.))
        .find(|one| bases.iter().all(|base| contrast(one, base) >= least))
        .unwrap_or_else(|| toward.to_string())
}

impl Palette {
    /// 自己写明了的照写的，没写明的照默认两套的关系从基本色推。
    pub(crate) fn shades(&self) -> Shades<String> {
        if let Some(own) = self.own {
            return own.map(str::to_string);
        }
        let p = self;
        let by = |dark: f32, light: f32| if p.dark { dark } else { light };
        // 卡片、看内容的面：深色比背景亮一点，浅色和弹层一样、靠边分开
        let face = |t: f32| match p.dark {
            true => mix(p.bg, p.fg, t),
            false => p.raised.to_string(),
        };
        // 选中的底：正文在上面看不清就淡一点
        let bases = [p.bg, p.panel, p.raised];
        let select = (0..5)
            .map(|step| faint(p.accent, by(0.18, 0.15) - step as f32 * 0.01))
            .find(|one| (bases.iter()).all(|base| contrast(p.fg, &over(one, base)) >= 4.5))
            .unwrap_or_else(|| faint(p.accent, 0.10));
        let picked = bases.map(|base| over(&select, base));
        let lane = |color: String| readable(&color, p.fg, &[p.bg.to_string()], 3.);
        Shades {
            dim: p.muted.to_string(),
            card: face(0.06),
            card_high: mix(p.bg, p.fg, by(0.17, 0.145)),
            shelf: p.raised.to_string(),
            sheet: face(0.042),
            act: readable(p.accent, p.fg, &picked, 4.5),
            bubble: mix(p.bg, p.accent, by(0.22, 0.12)),
            fresh: p.blue.to_string(),
            fresh_dot: p.blue.to_string(),
            wait_dot: p.yellow.to_string(),
            wait_card: mix(p.bg, p.yellow, by(0.16, 0.10)),
            wait_line: faint(p.yellow, 0.35),
            lanes: [
                lane(p.blue.to_string()),
                lane(p.magenta.to_string()),
                lane(mix(p.cyan, p.green, 0.3)),
                lane(mix(p.blue, p.magenta, 0.5)),
                lane(mix(p.green, p.yellow, 0.5)),
            ],
            line: faint(p.fg, 0.14),
            field_line: faint(p.fg, by(0.15, 0.17)),
            card_line: faint(p.fg, by(0., 0.13)),
            hover: faint(p.fg, 0.075),
            quiet: faint(p.fg, 0.15),
            select,
            focus: faint(p.accent, by(1., 0.72)),
            add: faint(p.green, 0.13),
            del: faint(p.red, 0.13),
            add_mark: faint(p.green, 0.30),
            del_mark: faint(p.red, 0.30),
            add_fg: p.green.to_string(),
            del_fg: p.red.to_string(),
            stick: mix(p.accent, "#ffffff", by(0.62, 0.3)),
            stick_dark: readable(p.accent, p.fg, &[p.bg.to_string()], 3.),
            trunk: p.yellow.to_string(),
            string: p.green.to_string(),
            comment: p.muted.to_string(),
        }
    }

    /// 代码高亮：默认两套只用三种淡色（关键字、字符串、注释），别的配色沿用组件库自带的（None）。
    pub(crate) fn syntax(&self) -> Option<Value> {
        let own = self.own?;
        let color = |hex: &str| json!({ "color": hex });
        let keyword = color(own.trunk);
        let string = color(own.string);
        let comment = color(own.comment);
        Some(json!({
            "comment": comment, "comment.doc": comment, "hint": comment, "predictive": comment,
            "keyword": keyword, "boolean": keyword, "preproc": keyword, "tag": keyword,
            "tag.doctype": keyword, "punctuation.list_marker": keyword,
            "string": string, "string.escape": string, "string.regex": string,
            "string.special": string, "string.special.symbol": string, "text.literal": string,
            "text.code.span": string,
            "title": { "font_weight": 600 }, "emphasis": { "font_style": "italic" },
            "emphasis.strong": { "font_weight": 600 },
            "link_text": color(own.act), "link_uri": color(own.act),
        }))
    }

    /// 推出组件库要的主题配置。
    pub(crate) fn config(&self) -> ThemeConfig {
        let p = self;
        let shades = p.shades();
        // 主色的悬停、按下：暗一点，上面的字更清楚
        let accent_hover = mix(p.accent, "#000000", 0.13);
        let accent_active = mix(p.accent, "#000000", 0.22);
        // 次要按钮是灰的，不和选中的行撞
        let quiet = shades.quiet.clone();
        let quiet_hover = faint(p.fg, 0.20);
        // 标志色上面的字：浅色主题用白的，深色主题用底色（标志色都比较亮）
        let on_color = if p.dark { p.bg } else { "#ffffff" };
        let link = shades.act.clone();
        let overlay = if p.dark { "#00000080" } else { "#00000033" };
        let hover = shades.hover.clone();
        let select = shades.select.clone();
        let colors: Vec<(&str, String)> = vec![
            ("background", p.bg.to_string()),
            ("foreground", p.fg.to_string()),
            ("border", shades.line.clone()),
            ("accent.background", hover.clone()),
            ("accent.foreground", p.fg.to_string()),
            ("muted.background", hover.clone()),
            ("muted.foreground", p.muted.to_string()),
            ("primary.background", p.accent.to_string()),
            ("primary.foreground", p.accent_fg.to_string()),
            ("primary.hover.background", accent_hover.to_string()),
            ("primary.active.background", accent_active.to_string()),
            ("button.background", quiet.clone()),
            ("button.hover.background", quiet_hover.clone()),
            ("button.active.background", quiet_hover.clone()),
            ("secondary.background", quiet.clone()),
            ("secondary.foreground", p.fg.to_string()),
            ("secondary.hover.background", quiet_hover),
            ("button.secondary.active.background", faint(p.fg, 0.26)),
            // 没有底的按钮开着时（切换、打开着菜单）
            ("secondary.active.background", select.clone()),
            ("popover.background", p.raised.to_string()),
            ("popover.foreground", p.fg.to_string()),
            ("accordion.background", p.bg.to_string()),
            ("group_box.background", hover.clone()),
            ("group_box.foreground", p.fg.to_string()),
            ("description_list.label.background", p.panel.to_string()),
            ("description_list.label.foreground", p.muted.to_string()),
            ("caret", p.fg.to_string()),
            ("ring", shades.focus.clone()),
            // 组件库的勾选框、单选框没选中时的边；输入框的边另画（`ui::input`）
            (
                "input.border",
                faint(p.fg, if p.dark { 0.40 } else { 0.48 }),
            ),
            ("selection.background", faint(p.accent, 0.28)),
            ("link", link.clone()),
            ("link.hover", mix(&link, p.fg, 0.20)),
            ("link.active", mix(&link, p.fg, 0.30)),
            ("list.background", p.bg.to_string()),
            ("list.hover.background", hover.clone()),
            ("list.active.background", select.clone()),
            ("list.active.border", "#00000000".to_string()),
            ("list.even.background", p.bg.to_string()),
            ("list.head.background", p.panel.to_string()),
            ("table.background", p.bg.to_string()),
            ("table.hover.background", hover),
            ("table.active.background", select),
            ("table.active.border", "#00000000".to_string()),
            ("table.even.background", p.bg.to_string()),
            ("table.head.background", p.panel.to_string()),
            ("table.head.foreground", p.muted.to_string()),
            ("table.row.border", shades.line.clone()),
            ("sidebar.background", p.panel.to_string()),
            ("sidebar.foreground", p.fg.to_string()),
            ("sidebar.border", "#00000000".to_string()),
            ("sidebar.accent.background", shades.select.clone()),
            ("sidebar.accent.foreground", p.fg.to_string()),
            ("sidebar.primary.background", p.accent.to_string()),
            ("sidebar.primary.foreground", p.accent_fg.to_string()),
            ("title_bar.background", p.panel.to_string()),
            ("title_bar.border", "#00000000".to_string()),
            ("status_bar.background", p.panel.to_string()),
            ("status_bar.border", shades.line.clone()),
            ("tab_bar.background", p.panel.to_string()),
            ("tab_bar.segmented.background", shades.hover.clone()),
            ("tab.background", "#00000000".to_string()),
            ("tab.foreground", p.muted.to_string()),
            ("tab.active.background", p.bg.to_string()),
            ("tab.active.foreground", p.fg.to_string()),
            ("scrollbar.background", format!("{}00", p.bg)),
            ("scrollbar.thumb.background", faint(p.fg, 0.20)),
            ("scrollbar.thumb.hover.background", faint(p.fg, 0.36)),
            ("skeleton.background", quiet),
            ("switch.background", faint(p.fg, 0.20)),
            ("switch.thumb.background", p.accent_fg.to_string()),
            ("slider.background", p.accent.to_string()),
            ("slider.thumb.background", p.raised.to_string()),
            ("progress.bar.background", p.accent.to_string()),
            ("danger.background", p.red.to_string()),
            ("danger.foreground", on_color.to_string()),
            // 绿色只给差异组件画新增的行；「成功」自己画的地方都用正文色。提示的图标不用蓝色
            ("success.background", shades.add_fg.clone()),
            ("success.foreground", p.bg.to_string()),
            ("warning.background", p.yellow.to_string()),
            ("warning.foreground", on_color.to_string()),
            ("info.background", p.muted.to_string()),
            ("info.foreground", p.bg.to_string()),
            ("overlay", overlay.to_string()),
            ("window.border", p.border.to_string()),
            ("drag.border", p.accent.to_string()),
            ("drop_target.background", faint(p.accent, 0.22)),
            ("chart.grid", shades.line.clone()),
            ("base.red", p.red.to_string()),
            ("base.red.light", p.red.to_string()),
            ("base.green", p.green.to_string()),
            ("base.green.light", p.green.to_string()),
            ("base.blue", p.blue.to_string()),
            ("base.blue.light", p.blue.to_string()),
            ("base.yellow", p.yellow.to_string()),
            ("base.yellow.light", p.yellow.to_string()),
            ("base.magenta", p.magenta.to_string()),
            ("base.magenta.light", p.magenta.to_string()),
            ("base.cyan", p.cyan.to_string()),
            ("base.cyan.light", p.cyan.to_string()),
        ];
        let colors: Value = Value::Object(
            colors
                .into_iter()
                .map(|(key, value)| (key.to_string(), Value::String(value)))
                .collect(),
        );
        let config = json!({
            "name": p.id,
            "mode": if p.dark { "dark" } else { "light" },
            "radius": 8,
            "radius.lg": 16,
            "shadow": true,
            "colors": colors,
        });
        serde_json::from_value(config).expect("配色推出来的主题配置应该合法")
    }

    /// 编辑器里光标所在的那一行。
    pub(crate) fn active_line(&self) -> String {
        faint(self.accent, 0.08)
    }

    /// 最弱的文字颜色：占位说明、分隔用的小字。
    pub(crate) fn subtle(&self) -> String {
        self.shades().dim
    }

    /// 组件库的主题里没有的几层颜色（见 [`Tones`]）。
    pub(crate) fn tones(&self) -> Tones {
        let p = self;
        let color = |hex: &str| gpui_kit::component::try_parse_color(hex).unwrap_or_default();
        let shades = p.shades();
        let card_hover = color(&mix(&shades.card, p.fg, 0.05));
        // 图标：次要文字里混一点主色
        let icon = |t: f32| color(&mix(p.muted, &shades.act, t));
        let (icon, icon_file, icon_mark) = (icon(0.62), icon(0.45), icon(0.80));
        let s = shades.map(|hex| color(&hex));
        Tones {
            card: s.card,
            card_hover,
            field_line: s.field_line,
            card_line: s.card_line,
            bubble: s.bubble,
            shelf: s.shelf,
            sheet: s.sheet,
            dim: s.dim,
            line_strong: color(&faint(p.fg, 0.26)),
            send: s.card_high,
            select_pop: s.select.opacity(if p.dark { 0.85 } else { 1. }),
            select_hover: s.act.opacity(0.26),
            icon,
            icon_file,
            icon_mark,
            fresh: s.fresh,
            fresh_dot: s.fresh_dot,
            wait_dot: s.wait_dot,
            wait_card: s.wait_card,
            wait_line: s.wait_line,
            lanes: s.lanes,
            add: s.add,
            del: s.del,
            add_mark: s.add_mark,
            del_mark: s.del_mark,
            add_fg: s.add_fg,
            del_fg: s.del_fg,
            stick: s.stick,
            stick_dark: s.stick_dark,
            trunk: s.trunk,
        }
    }
}

/// 组件库的主题里没有对应键的几层颜色，换主题时跟着配色一起换（[`crate::appearance::apply_theme`]），
/// 画的时候用 [`crate::ui::tones`] 取。
#[derive(Clone, Copy)]
pub struct Tones {
    /// 输入框、卡片、药丸的底；悬停
    pub card: Hsla,
    pub card_hover: Hsla,
    /// 输入框、药丸的边；卡片、看内容的面的边（深色没有）
    pub field_line: Hsla,
    pub card_line: Hsla,
    /// 自己说的话的气泡
    pub bubble: Hsla,
    /// 远程页的分组栏：比左栏高一层
    pub shelf: Hsla,
    /// 看内容的面：差异、右侧栏、代码块
    pub sheet: Hsla,
    /// 最弱的字：分组标题、时间、分隔（同 [`Palette::subtle`]）
    pub dim: Hsla,
    /// 重一档的线：弹层的边
    pub line_strong: Hsla,
    /// 发送键不能按时的底
    pub send: Hsla,
    /// 弹层里选中的（深色的弹层比窗口亮，淡一档）；选中的又悬停
    pub select_pop: Hsla,
    pub select_hover: Hsla,
    /// 带一点主色的图标：导航和分组，文件，改动的字母和点
    pub icon: Hsla,
    pub icon_file: Hsla,
    pub icon_mark: Hsla,
    /// 新回复：字，点
    pub fresh: Hsla,
    pub fresh_dot: Hsla,
    /// 等待处理：点和条，要人答的卡片的底和边（字是主题的 `warning`）
    pub wait_dot: Hsla,
    pub wait_card: Hsla,
    pub wait_line: Hsla,
    /// 提交图：一条分支一个颜色
    pub lanes: [Hsla; 5],
    /// 加的、删的行：底色，逐字的部分，字
    pub add: Hsla,
    pub del: Hsla,
    pub add_mark: Hsla,
    pub del_mark: Hsla,
    pub add_fg: Hsla,
    pub del_fg: Hsla,
    /// 运行中的两根筷子
    pub stick: Hsla,
    pub stick_dark: Hsla,
    /// 提交图上当前分支的主干
    pub trunk: Hsla,
}

impl gpui_kit::Global for Tones {}

#[cfg(test)]
mod tests {
    use super::{PALETTES, contrast, default_for, find, mix, over, rgb};

    #[test]
    fn 每套配色都能推出主题配置() {
        for palette in PALETTES {
            let config = palette.config();
            assert_eq!(config.mode.is_dark(), palette.dark, "{}", palette.id);
        }
        // id 不重复
        let mut ids: Vec<_> = PALETTES.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PALETTES.len());
    }

    #[test]
    fn 文字看得清又不刺眼() {
        for p in PALETTES {
            // 正文对背景至少 4.5（WCAG AA）；次要文字至少 3
            assert!(
                contrast(p.fg, p.bg) >= 4.5,
                "{} 正文 {}",
                p.id,
                contrast(p.fg, p.bg)
            );
            assert!(contrast(p.fg, p.panel) >= 4.5, "{} 面板上的正文", p.id);
            assert!(
                contrast(p.muted, p.bg) >= 3.0,
                "{} 次要文字 {}",
                p.id,
                contrast(p.muted, p.bg)
            );
            // 主按钮上的字看得清
            assert!(
                contrast(p.accent_fg, p.accent) >= 3.0,
                "{} 主按钮 {}",
                p.id,
                contrast(p.accent_fg, p.accent)
            );
            // 选中的行上，正文、主色的字还看得清
            let s = p.shades();
            for base in [p.bg, p.panel, p.raised] {
                let picked = over(&s.select, base);
                for (name, color) in [("正文", p.fg), ("主色的字", &s.act)] {
                    let ratio = contrast(color, &picked);
                    assert!(ratio >= 4.5, "{} 选中行的{name} {ratio}", p.id);
                }
            }
            if p.dark {
                // 深色主题：不用纯黑底纯白字，主按钮不是白的
                assert!(
                    contrast(p.fg, p.bg) <= 15.5,
                    "{} 太刺眼 {}",
                    p.id,
                    contrast(p.fg, p.bg)
                );
                assert!(
                    contrast(p.accent, "#ffffff") >= 1.5,
                    "{} 主按钮接近纯白",
                    p.id
                );
            }
        }
    }

    #[test]
    fn 找不到的名字退回默认配色() {
        assert_eq!(find("nord", true).id, "nord");
        assert_eq!(find("没有这个", true).id, "dark");
        // 名字对但明暗不对（浅色的位置填了深色配色）也退回去
        assert_eq!(find("nord", false).id, "light");
        assert_eq!(default_for(false).id, "light");
    }

    #[test]
    fn 颜色混合() {
        assert_eq!(mix("#000000", "#ffffff", 0.5), "#808080");
        assert_eq!(mix("#102030", "#ffffff", 0.0), "#102030");
    }

    /// 两个颜色各通道差得最多的那一个（0～255）。
    fn gap(a: &str, b: &str) -> i32 {
        let (a, b) = (rgb(a), rgb(b));
        [(a.0, b.0), (a.1, b.1), (a.2, b.2)]
            .into_iter()
            .map(|(x, y)| (i32::from(x) - i32::from(y)).abs())
            .max()
            .unwrap_or(0)
    }

    /// 悬停、选中、线都带透明度：叠在主背景、左栏、弹层上都看得出，选中比悬停明显。
    #[test]
    fn 悬停和选中叠在哪一层都看得出() {
        for p in PALETTES {
            let s = p.shades();
            for base in [p.bg, p.panel, p.raised] {
                let (hover, select, line) = (
                    over(&s.hover, base),
                    over(&s.select, base),
                    over(&s.line, base),
                );
                assert!(gap(&hover, base) >= 6, "{} 悬停 {hover} / {base}", p.id);
                assert!(gap(&select, base) >= 12, "{} 选中 {select} / {base}", p.id);
                assert!(gap(&line, base) >= 10, "{} 线 {line} / {base}", p.id);
                assert!(gap(&select, base) > gap(&hover, base), "{}", p.id);
            }
        }
    }

    /// 主色和各种状态分得开：绿只给新增的行，琥珀是等待处理，红是失败。
    #[test]
    fn 主色不和状态撞() {
        for p in PALETTES {
            for (name, color) in [("红", p.red), ("绿", p.green), ("琥珀", p.yellow)] {
                let gap = gap(p.accent, color);
                assert!(gap >= 60, "{} 主色和{name} {gap}", p.id);
            }
        }
    }

    /// 提交图的五种颜色看得清，两两分得开，和当前分支的主干也分得开。
    #[test]
    fn 提交图的颜色分得开() {
        for p in PALETTES {
            let s = p.shades();
            for (ix, lane) in s.lanes.iter().enumerate() {
                let ratio = contrast(lane, p.bg);
                assert!(ratio >= 3., "{} 第 {ix} 种 {lane} {ratio}", p.id);
                for other in &s.lanes[ix + 1..] {
                    assert!(gap(lane, other) >= 20, "{} {lane} / {other}", p.id);
                }
                assert!(gap(lane, &s.trunk) >= 20, "{} {lane}", p.id);
            }
        }
    }

    /// 两根筷子一浅一深：在各层底上都看得出，两根也分得开。
    #[test]
    fn 两根筷子看得出也分得开() {
        for p in PALETTES {
            let s = p.shades();
            for base in [p.bg, p.panel, p.raised, &s.card] {
                let (light, dark) = (contrast(&s.stick, base), contrast(&s.stick_dark, base));
                assert!(light >= 2., "{} 浅的 {} / {base} {light}", p.id, s.stick);
                assert!(
                    dark >= 2.4,
                    "{} 深的 {} / {base} {dark}",
                    p.id,
                    s.stick_dark
                );
            }
            let ratio = contrast(&s.stick, &s.stick_dark);
            assert!(
                ratio >= 1.5,
                "{} {} / {} {ratio}",
                p.id,
                s.stick,
                s.stick_dark
            );
        }
    }

    /// 默认两套：各级文字、状态、代码、主按钮上的字，对它们所在的底都不低于 4.5。
    #[test]
    fn 默认两套的字都看得清() {
        for p in PALETTES.iter().filter(|p| p.own.is_some()) {
            let s = p.shades();
            let icon = |t: f32| mix(p.muted, &s.act, t);
            let texts = [
                ("正文", p.fg.to_string()),
                ("次要", p.muted.to_string()),
                ("主色", s.act.clone()),
                ("图标", icon(0.62)),
                ("等待", p.yellow.to_string()),
                ("失败", p.red.to_string()),
                ("新回复", s.fresh.clone()),
                ("加", s.add_fg.clone()),
                ("删", s.del_fg.clone()),
                ("最弱", s.dim.clone()),
                ("关键字", s.trunk.clone()),
                ("字符串", s.string.clone()),
                ("注释", s.comment.clone()),
            ];
            let check = |texts: &[(&str, String)], base: &str, least: f32| {
                for (name, color) in texts {
                    let ratio = contrast(color, base);
                    assert!(
                        ratio >= least,
                        "{} {name} {color} 在 {base} 上 {ratio}",
                        p.id
                    );
                }
            };
            for base in [p.bg, &s.sheet, &s.card, &s.shelf] {
                check(&texts, base, 4.5);
            }
            // 选中的行、自己说的话、要人答的卡片：写得到上面的那几种
            let picked = over(&s.select, p.bg);
            check(&texts[..9], &picked, 4.5);
            check(&texts[..2], &s.bubble, 4.5);
            check(&texts[..5], &s.wait_card, 4.5);
            // 弹层里选中的淡一档
            let light = |t: f32| over(&format!("{}{:02x}", &s.select[..7], t as u8), p.raised);
            let alpha = f32::from(u8::from_str_radix(&s.select[7..], 16).unwrap());
            check(
                &texts[..6],
                &light(alpha * if p.dark { 0.85 } else { 1. }),
                4.5,
            );
            // 主按钮上的字，悬停时也是
            for base in [p.accent.to_string(), mix(p.accent, "#000000", 0.13)] {
                assert!(contrast(p.accent_fg, &base) >= 4.5, "{} 主按钮", p.id);
            }
            // 图形和有意义的线至少 3：选中的圈、焦点的边、勾选框的边，等待和新回复的点
            let line = |hex: &str, base: &str| contrast(&over(hex, base), base);
            let check_box = format!("{}{:02x}", p.fg, if p.dark { 102 } else { 122 });
            for base in [p.bg, p.raised] {
                assert!(line(p.accent, base) >= 3., "{} 选中的圈", p.id);
                assert!(line(&s.focus, base) >= 3., "{} 焦点的边", p.id);
                assert!(line(&check_box, base) >= 3., "{} 勾选框的边", p.id);
            }
            for dot in [&s.wait_dot, &s.fresh_dot] {
                assert!(contrast(dot, p.bg) >= 3., "{} 点 {dot}", p.id);
            }
        }
    }
}

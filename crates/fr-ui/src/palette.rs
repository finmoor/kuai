//! 配色。每套配色只定十几个颜色（背景、面板、文字的三个层级、主色、六个标志色），
//! 组件库要的上百个颜色键从它们推出来，所以各套主题的明暗关系、层级是一致的。
//!
//! 定配色时守的几条：
//! - 深色主题不用纯黑底、纯白字：底色带一点灰，正文的对比度压到 11:1 左右，长时间看不刺眼。
//! - 文字分三级：正文（`fg`）、次要（`muted`，路径、时间、说明）、最弱（`subtle`，占位符、分隔）。
//! - 有颜色才需要看：琥珀是等待处理，红是失败、额度用完，蓝是新回复，其余是灰阶。选中、悬停、线都是
//!   正文色加透明度，叠在哪一层上都看得出。
//! - 长条的主按钮（`button`）在深色里用深灰，不用全白的；开关、勾、圆的图标按钮用主色（`accent`）。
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
    /// 悬停的行、次要按钮的底
    pub(crate) hover: &'static str,
    /// 选中的行
    pub(crate) select: &'static str,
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
    /// 卡片、输入框、用户消息的底
    pub(crate) card: T,
    /// 比卡片再高一档
    pub(crate) card_high: T,
    /// 远程页的分组栏：比左栏高一层
    pub(crate) shelf: T,
    /// 看内容的面：差异、右侧栏、代码块
    pub(crate) sheet: T,
    /// 长条的主按钮和上面的字
    pub(crate) button: T,
    pub(crate) button_fg: T,
    /// 新回复、拖放的落点
    pub(crate) fresh: T,
    /// 线、悬停、选中：带透明度
    pub(crate) line: T,
    pub(crate) hover: T,
    pub(crate) select: T,
    /// 加的、删的行：底色，逐字的部分，字
    pub(crate) add: T,
    pub(crate) del: T,
    pub(crate) add_mark: T,
    pub(crate) del_mark: T,
    pub(crate) add_fg: T,
    pub(crate) del_fg: T,
    /// 两根筷子（运行中）；第二根的颜色也是代码里的关键字
    pub(crate) stick: T,
    pub(crate) stick_dark: T,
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
            button: f(self.button),
            button_fg: f(self.button_fg),
            fresh: f(self.fresh),
            line: f(self.line),
            hover: f(self.hover),
            select: f(self.select),
            add: f(self.add),
            del: f(self.del),
            add_mark: f(self.add_mark),
            del_mark: f(self.del_mark),
            add_fg: f(self.add_fg),
            del_fg: f(self.del_fg),
            stick: f(self.stick),
            stick_dark: f(self.stick_dark),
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
        // 中性灰，一个平面，只有要看的才有颜色
        bg: "#fbfaf8",
        panel: "#fbfaf8",
        raised: "#ffffff",
        border: "#dcd9d3",
        fg: "#1c1b19",
        muted: "#54524c",
        hover: "#ebe9e4",
        select: "#dbd8d1",
        accent: "#1e1d1b",
        accent_fg: "#fbfaf8",
        red: "#b52f27",
        green: "#286a35",
        yellow: "#845300",
        blue: "#245bbd",
        magenta: "#7a4e96",
        cyan: "#2f6f76",
        own: Some(Shades {
            dim: "#626059",
            card: "#ebe9e4",
            card_high: "#dbd8d1",
            shelf: "#edebe6",
            sheet: "#f0eeea",
            button: "#1e1d1b",
            button_fg: "#fbfaf8",
            fresh: "#245bbd",
            line: "#28221626",
            hover: "#28221611",
            select: "#28221622",
            add: "#28823c17",
            del: "#c8322814",
            add_mark: "#28823c38",
            del_mark: "#c8322833",
            add_fg: "#286a35",
            del_fg: "#ab332b",
            stick: "#c9a36a",
            stick_dark: "#8a5a26",
            string: "#4d6b36",
            comment: "#626059",
        }),
    },
    Palette {
        id: "dark",
        name: tr_key("默认深色"),
        dark: true,
        // 中性灰，一个平面，只有要看的才有颜色
        bg: "#171716",
        panel: "#171716",
        raised: "#2e2d2a",
        border: "#363531",
        fg: "#ecebe7",
        muted: "#b0aea7",
        hover: "#292826",
        select: "#3b3936",
        accent: "#e9e6de",
        accent_fg: "#1a1917",
        red: "#f0746b",
        green: "#8fc18a",
        yellow: "#e6ad4d",
        blue: "#6ba3f3",
        magenta: "#c3a3d6",
        cyan: "#8abcc0",
        own: Some(Shades {
            dim: "#9d9b93",
            card: "#292826",
            card_high: "#3b3936",
            shelf: "#272624",
            sheet: "#20201e",
            button: "#716d65",
            button_fg: "#fbf9f4",
            fresh: "#6ba3f3",
            line: "#fffaf01f",
            hover: "#fffaf013",
            select: "#fffaf025",
            add: "#7ebe781c",
            del: "#f0746b1c",
            add_mark: "#7ebe7845",
            del_mark: "#f0746b47",
            add_fg: "#8fc18a",
            del_fg: "#ee8d85",
            stick: "#ece3cf",
            stick_dark: "#cfa36b",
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
        hover: "#eaeef2",
        select: "#ddf4ff",
        accent: "#1f883d",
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
        hover: "#eee8d5",
        select: "#e7e0ca",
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
        hover: "#dce0e8",
        select: "#c5cdf0",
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
        hover: "#2d333b",
        select: "#2b4571",
        accent: "#347d39",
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
        hover: "#2c313a",
        select: "#3a4a66",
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
        hover: "#343746",
        select: "#4a4d6a",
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
        hover: "#3b4252",
        select: "#46546c",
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
        hover: "#24283b",
        select: "#2f3d66",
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
        hover: "#313244",
        select: "#45475a",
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
        hover: "#3c3836",
        select: "#504945",
        accent: "#d79921",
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
        hover: "#073642",
        select: "#0b4250",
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

/// 相对亮度（WCAG），算对比度用。
#[cfg(test)]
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

/// 两个颜色的对比度（1 到 21）。配色的测试用它查文字看不看得清。
#[cfg(test)]
pub(crate) fn contrast(a: &str, b: &str) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

impl Palette {
    /// 自己写明了的照写的，没写明的从基本色推（同原型 `pals.js` 的 `vars`）。
    pub(crate) fn shades(&self) -> Shades<String> {
        if let Some(own) = self.own {
            return own.map(str::to_string);
        }
        let p = self;
        Shades {
            dim: p.muted.to_string(),
            card: p.hover.to_string(),
            card_high: p.select.to_string(),
            shelf: p.raised.to_string(),
            sheet: mix(p.bg, p.panel, 0.7),
            button: p.accent.to_string(),
            button_fg: p.accent_fg.to_string(),
            fresh: p.blue.to_string(),
            line: faint(p.fg, 0.14),
            hover: faint(p.fg, 0.075),
            select: faint(p.fg, 0.15),
            add: faint(p.green, 0.13),
            del: faint(p.red, 0.13),
            add_mark: faint(p.green, 0.30),
            del_mark: faint(p.red, 0.30),
            add_fg: p.green.to_string(),
            del_fg: p.red.to_string(),
            stick: p.fg.to_string(),
            stick_dark: p.yellow.to_string(),
            string: p.green.to_string(),
            comment: p.muted.to_string(),
        }
    }

    /// 代码高亮：默认两套只用三种淡色（关键字、字符串、注释），别的配色沿用组件库自带的（None）。
    pub(crate) fn syntax(&self) -> Option<Value> {
        let own = self.own?;
        let color = |hex: &str| json!({ "color": hex });
        let keyword = color(own.stick_dark);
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
            "link_text": color(own.fresh), "link_uri": color(own.fresh),
        }))
    }

    /// 推出组件库要的主题配置。
    pub(crate) fn config(&self) -> ThemeConfig {
        let p = self;
        let shades = p.shades();
        // 主色的悬停、按下：往正文色里走
        let accent_hover = mix(p.accent, p.fg, 0.12);
        let accent_active = mix(p.accent, p.fg, 0.20);
        let button_hover = mix(&shades.button, p.fg, 0.12);
        let button_active = mix(&shades.button, p.fg, 0.20);
        // 次要按钮：和选中的行一样重
        let secondary = shades.select.clone();
        let secondary_hover = faint(p.fg, 0.20);
        // 标志色上面的字：浅色主题用白的，深色主题用底色（标志色都比较亮）
        let on_color = if p.dark { p.bg } else { "#ffffff" };
        let link = shades.fresh.clone();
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
            ("button.primary.background", shades.button.clone()),
            ("button.primary.foreground", shades.button_fg.clone()),
            ("button.primary.hover.background", button_hover),
            ("button.primary.active.background", button_active),
            ("secondary.background", secondary.to_string()),
            ("secondary.foreground", p.fg.to_string()),
            ("secondary.hover.background", secondary_hover.to_string()),
            ("secondary.active.background", faint(p.fg, 0.26)),
            ("popover.background", p.raised.to_string()),
            ("popover.foreground", p.fg.to_string()),
            ("accordion.background", p.bg.to_string()),
            ("group_box.background", hover.clone()),
            ("group_box.foreground", p.fg.to_string()),
            ("description_list.label.background", p.panel.to_string()),
            ("description_list.label.foreground", p.muted.to_string()),
            ("caret", p.fg.to_string()),
            ("ring", mix(p.bg, p.fg, 0.28)),
            ("input.border", faint(p.fg, 0.14)),
            ("selection.background", faint(&shades.fresh, 0.30)),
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
            ("skeleton.background", shades.select.clone()),
            ("switch.background", faint(p.fg, 0.20)),
            ("slider.background", p.accent.to_string()),
            ("slider.thumb.background", p.raised.to_string()),
            ("progress.bar.background", p.muted.to_string()),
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
            ("drag.border", shades.fresh.clone()),
            ("drop_target.background", faint(&shades.fresh, 0.22)),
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

    /// 最弱的文字颜色：占位说明、分隔用的小字。
    pub(crate) fn subtle(&self) -> String {
        self.shades().dim
    }

    /// 组件库的主题里没有的几层颜色（见 [`Tones`]）。
    pub(crate) fn tones(&self) -> Tones {
        let p = self;
        let color = |hex: &str| gpui_kit::component::try_parse_color(hex).unwrap_or_default();
        let s = p.shades().map(|hex| color(&hex));
        Tones {
            card: s.card,
            bubble: s.card,
            shelf: s.shelf,
            sheet: s.sheet,
            dim: s.dim,
            line_strong: color(&faint(p.fg, 0.26)),
            send: s.card_high,
            lift: color(&faint(p.fg, 0.18)),
            fresh: s.fresh,
            add: s.add,
            del: s.del,
            add_mark: s.add_mark,
            del_mark: s.del_mark,
            add_fg: s.add_fg,
            del_fg: s.del_fg,
            stick: s.stick,
            stick_dark: s.stick_dark,
        }
    }
}

/// 组件库的主题里没有对应键的几层颜色，换主题时跟着配色一起换（[`crate::appearance::apply_theme`]），
/// 画的时候用 [`crate::ui::tones`] 取。
#[derive(Clone, Copy)]
pub struct Tones {
    /// 卡片：输入框、确认框、提交框
    pub card: Hsla,
    /// 用户消息的气泡
    pub bubble: Hsla,
    /// 远程页的分组栏：比左栏高一层
    pub shelf: Hsla,
    /// 看内容的面：差异、右侧栏、代码块
    pub sheet: Hsla,
    /// 最弱的字：分组标题、时间、分隔（同 [`Palette::subtle`]）
    pub dim: Hsla,
    /// 重一档的线：输入框拿到焦点、弹层的边
    pub line_strong: Hsla,
    /// 发送键不能按时的底
    pub send: Hsla,
    /// 分段控件里选中的那格
    pub lift: Hsla,
    /// 新回复的点、拖放的落点
    pub fresh: Hsla,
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
}

impl gpui_kit::Global for Tones {}

#[cfg(test)]
mod tests {
    use super::{PALETTES, contrast, default_for, find, mix, rgb};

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
            // 选中的行上正文还看得清
            assert!(
                contrast(p.fg, p.select) >= 4.0,
                "{} 选中行 {}",
                p.id,
                contrast(p.fg, p.select)
            );
            if p.dark {
                // 深色主题：不用纯黑底纯白字，长条的主按钮不是白的
                assert!(
                    contrast(p.fg, p.bg) <= 15.5,
                    "{} 太刺眼 {}",
                    p.id,
                    contrast(p.fg, p.bg)
                );
                assert!(
                    contrast(&p.shades().button, "#ffffff") >= 1.5,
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

    /// 带透明度的颜色（`#rrggbbaa`）叠在底色上是什么颜色。
    fn over(faint: &str, base: &str) -> String {
        let alpha = f32::from(u8::from_str_radix(&faint[7..9], 16).unwrap()) / 255.;
        mix(base, &faint[..7], alpha)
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

    /// 默认两套：各级文字、状态、代码、主按钮上的字，对它们所在的底都不低于 4.5。
    #[test]
    fn 默认两套的字都看得清() {
        for p in PALETTES.iter().filter(|p| p.own.is_some()) {
            let s = p.shades();
            let texts = [
                ("正文", p.fg),
                ("次要", p.muted),
                ("最弱", &s.dim),
                ("等待", p.yellow),
                ("失败", p.red),
                ("新回复", &s.fresh),
                ("加", &s.add_fg),
                ("删", &s.del_fg),
                ("关键字", &s.stick_dark),
                ("字符串", &s.string),
                ("注释", &s.comment),
            ];
            for (name, color) in texts {
                for base in [p.bg, &s.sheet, &s.card] {
                    let ratio = contrast(color, base);
                    assert!(ratio >= 4.5, "{} {name} {color} 在 {base} 上 {ratio}", p.id);
                }
            }
            assert!(contrast(&s.button_fg, &s.button) >= 4.5, "{} 主按钮", p.id);
            assert!(contrast(p.accent_fg, p.accent) >= 4.5, "{} 主色", p.id);
        }
    }
}

//! 搜索设置：搜到哪一项就直接到那一项。标题栏的「快速打开」用同一份清单，三端共用。
//!
//! 一项是它的名称（界面上的原文，也是到了那一页以后找它的记号）、在哪一页、别的叫法。共用的在前，只在这台主机上的写在
//! 它的名字下面。加了设置、改了名称，这里跟着改：电脑版的界面测试照各页真实的标题核对。

use fr_core::i18n::{tr, trc};
use serde::{Deserialize, Serialize};

/// 哪一端。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Desktop,
    Web,
}

const BOTH: &[End] = &[End::Desktop, End::Web];
const DESKTOP: &[End] = &[End::Desktop];
const WEB: &[End] = &[End::Web];

/// 窗口看着的主机要是什么样的才有这一项。
#[derive(Clone, Copy, PartialEq, Eq)]
enum On {
    Any,
    /// 开着 Kuai 的这台电脑是 Windows，和看着哪台无关
    WindowsPc,
    Windows,
    /// 本机（网页上是登录的那台）
    Here,
    /// 连着的别的主机
    Away,
    /// 名单里还有别的主机
    Many,
}

struct Spot {
    page: &'static str,
    /// 界面上的原文（中文）
    name: &'static str,
    /// 别的叫法，空格分开；中英文都写
    words: &'static str,
    ends: &'static [End],
    on: On,
    /// 页上点亮的是哪一处的原文；空的就是名称
    mark: &'static str,
}

impl Spot {
    const fn on(mut self, on: On) -> Self {
        self.on = on;
        self
    }

    const fn mark(mut self, mark: &'static str) -> Self {
        self.mark = mark;
        self
    }
}

const fn on(
    ends: &'static [End],
    page: &'static str,
    name: &'static str,
    words: &'static str,
) -> Spot {
    Spot {
        page,
        name,
        words,
        ends,
        on: On::Any,
        mark: "",
    }
}

const fn both(page: &'static str, name: &'static str, words: &'static str) -> Spot {
    on(BOTH, page, name, words)
}

/// 各台共用的。
const SHARED: &[Spot] = &[
    both("general", "界面语言", "中文 英文 language"),
    both("general", "时区", "时间 timezone utc"),
    on(
        DESKTOP,
        "general",
        "登录时自动启动",
        "开机 自启 自动启动 重启 startup autostart boot",
    ),
    on(DESKTOP, "general", "退出前确认", "关闭 quit exit"),
    both("general", "自动获取", "git fetch 拉取"),
    on(
        DESKTOP,
        "general",
        "本地修改默认视图",
        "分栏 单列表 tree list",
    ),
    on(DESKTOP, "general", "丢弃改动前确认", "git discard 撤销"),
    both("general", "默认先贮藏未提交的改动", "git stash 切换分支"),
    on(DESKTOP, "general", "代码字号", "字体 font size diff"),
    on(DESKTOP, "general", "Tab 宽度", "缩进 indent"),
    on(DESKTOP, "general", "外部比较工具", "diff beyond compare"),
    on(DESKTOP, "general", "外部合并工具", "merge 冲突 conflict"),
    both(
        "appearance",
        "颜色模式",
        "主题 深色 浅色 夜间 theme dark light",
    ),
    on(DESKTOP, "appearance", "全部配色", "主题 颜色 palette color"),
    both("appearance", "字体", "界面 font"),
    both("appearance", "字号", "界面 字体大小 font size 缩放 zoom"),
    both("appearance", "显示最后一行输出", "会话 左栏 列表 last line"),
    on(DESKTOP, "terminal", "字体", "终端 等宽 font mono"),
    on(DESKTOP, "terminal", "中文字体", "终端 font cjk"),
    both("terminal", "字号", "终端 字体大小 font size"),
    both("terminal", "行高", "终端 line height"),
    both("terminal", "光标样式", "cursor"),
    both("terminal", "光标闪烁", "cursor blink"),
    both("terminal", "回滚行数", "历史 滚动 scrollback history"),
    both("terminal", "选中即复制", "粘贴 copy select"),
    both("terminal", "右键", "菜单 粘贴 right click"),
    both("terminal", "Ctrl+V 交给程序", "粘贴 快捷键 paste"),
    on(DESKTOP, "terminal", "终端聚焦时切换英文输入", "输入法 ime").on(On::WindowsPc),
    on(
        DESKTOP,
        "terminal",
        "默认 shell",
        "powershell pwsh cmd bash 终端 新建终端",
    ),
    on(
        WEB,
        "terminal",
        "默认 shell",
        "powershell pwsh cmd bash 终端 新建终端",
    )
    .on(On::Windows),
    both("chat", "AI 会话默认显示", "对话 终端 chat terminal"),
    both("chat", "字体", "对话 font"),
    both("chat", "字号", "对话 字体大小 font size"),
    both("keys", "快捷键", "按键 键盘 shortcut keyboard hotkey"),
    on(
        DESKTOP,
        "alerts",
        "会话待查看时提醒",
        "通知 任务栏 完成 待确认 声音 notification",
    ),
    on(
        WEB,
        "alerts",
        "会话待查看时发送浏览器通知",
        "提醒 完成 待确认 notification",
    ),
    on(
        DESKTOP,
        "alerts",
        "发送系统通知",
        "windows 通知 弹窗 完成 待确认 notification",
    )
    // 开着提醒才有这一行：亮上面那个开关
    .mark("会话待查看时提醒"),
    both(
        "alerts",
        "通知渠道",
        "webhook telegram ntfy 飞书 钉钉 手机 推送 notification channel",
    )
    .mark("Kuai 未打开时也发送"),
    both(
        "presets",
        "预设",
        "默认运行 默认程序 默认 ai 默认模型 新建终端 命令 启动 右键 preset model",
    ),
    both("mcp", "MCP", "服务 工具 连接器 导入 接管 server tool"),
    both("skills", "技能", "导入 接管 skill"),
    both("memory", "使用记忆", "开启 关闭 memory"),
    both("memory", "使用范围", "记忆 排除 项目 memory"),
    both("memory", "自动整理", "记忆 模型 间隔 memory tidy"),
    both("power", "定时查询用量", "额度 订阅 quota usage"),
    both("power", "额度重置后自动继续", "用量 quota continue"),
    both("power", "休眠闲置的 AI 会话", "内存 结束 sleep idle memory"),
    both(
        "plugins",
        "插件",
        "扩展 安装 更新 自动更新 plugin extension",
    ),
    both("sources", "来源", "插件库 市场 仓库 目录 source registry"),
    both(
        "forges",
        "托管平台",
        "github gitlab gitea 合并请求 令牌 token pr",
    ),
    both(
        "hosts",
        "主机",
        "同步 添加主机 加入码 服务器 sync server host",
    ),
    both(
        "phones",
        "添加手机",
        "扫码 二维码 配对 安卓 phone android qr",
    )
    .mark("添加手机…"),
    both("about", "更新记录", "版本 changelog release"),
    on(
        DESKTOP,
        "about",
        "自动检查更新",
        "升级 新版本 update upgrade",
    ),
    on(
        DESKTOP,
        "about",
        "更新通道",
        "预览版 正式版 preview channel",
    ),
    on(WEB, "about", "安装为应用", "pwa install"),
    both("about", "报告问题", "反馈 bug issue feedback"),
    both("about", "源代码", "github source"),
    both("about", "许可证", "开源 gpl license"),
    on(DESKTOP, "about", "诊断信息", "日志 log"),
    on(DESKTOP, "about", "设置文件", "文件夹 目录 appdata config"),
];

/// 这台主机自己的，在「管理此主机」里。
const HOST: &[Spot] = &[
    both(
        "overview",
        "概览",
        "占用 进程 端口 cpu 内存 磁盘 process port",
    ),
    both(
        "repos",
        "仓库",
        "工作区 工作树 准备命令 复制的文件 env repository worktree",
    ),
    both(
        "programs",
        "AI 程序",
        "安装 登录 更新 账号 claude codex opencode antigravity pi",
    ),
    both("conn", "地址", "ip ssh 端口 连接 address").on(On::Here),
    both("conn", "公网地址", "外网 远程 public").on(On::Here),
    both("conn", "主机地址", "ip ssh 端口 连接 address").on(On::Away),
    both("conn", "登录方式", "密码 密钥 私钥 ssh password key").on(On::Away),
    both("conn", "跳板机", "代理 内网 jump proxy").on(On::Away),
    both("conn", "主机编号", "会话号 number"),
    both("conn", "可连接其他主机", "权限 登录 公钥").on(On::Many),
    both("daemon", "代理", "proxy http 网络"),
    both("daemon", "AI 工作时阻止系统睡眠", "电源 待机 awake power"),
    both("daemon", "Windows 密码", "无人登录 开机启动 凭据 password").on(On::Windows),
    both("daemon", "在通知区显示图标", "托盘 tray").on(On::Windows),
    both("web", "网页访问", "浏览器 端口 外部地址 browser web"),
    on(
        DESKTOP,
        "maps",
        "目录映射",
        "网络驱动器 盘符 挂载 mount drive",
    ),
];

/// 共用的各页，照左栏的先后。
const PAGES: &[&str] = &[
    "general",
    "appearance",
    "terminal",
    "chat",
    "keys",
    "alerts",
    "presets",
    "mcp",
    "skills",
    "memory",
    "power",
    "plugins",
    "sources",
    "forges",
    "hosts",
    "phones",
    "about",
];

/// 这台主机自己的各页，照左栏的先后。
const HOST_PAGES: &[&str] = &[
    "overview", "repos", "programs", "conn", "daemon", "web", "maps",
];

/// 在哪里搜：哪一端、这一端现在有的几页、窗口看着的是什么主机。
#[derive(Clone, Debug, Deserialize)]
pub struct Scope<'a> {
    pub end: End,
    #[serde(borrow)]
    pub pages: Vec<&'a str>,
    /// 本机（网页上是登录的那台）
    pub here: bool,
    pub windows: bool,
    /// 共用设置的不止一台
    pub many: bool,
}

/// 搜到的一项，或者一整页。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub page: &'static str,
    /// 名称，照现在的语言
    pub name: String,
    /// 在哪一页；一整页的是空的
    pub at: &'static str,
    /// 到了那一页点亮哪一处，照页上写的；一整页的是空的
    pub mark: &'static str,
    /// 别的叫法：快速打开照它找，不显示
    pub words: &'static str,
    /// 只在这台主机上的
    pub host: bool,
}

/// 页的名称；不认得的是空的。
pub fn page_title(page: &str) -> &'static str {
    match page {
        "general" => tr("常规"),
        "appearance" => tr("外观"),
        "terminal" => tr("终端"),
        "chat" => tr("对话"),
        "keys" => tr("快捷键"),
        "alerts" => tr("通知"),
        "power" => tr("额度和休眠"),
        "phones" => tr("手机"),
        "about" => tr("关于"),
        "presets" => tr("预设"),
        "mcp" => "MCP",
        "skills" => tr("技能"),
        "memory" => tr("记忆"),
        "plugins" => trc("列表", "插件"),
        "sources" => trc("列表", "来源"),
        "forges" => tr("托管平台"),
        "hosts" => tr("主机"),
        "overview" => tr("概览"),
        "repos" => trc("列表", "仓库"),
        "programs" => tr("AI 程序"),
        "conn" => trc("标题", "连接"),
        "daemon" => tr("常驻进程"),
        "web" => tr("网页"),
        "maps" => tr("目录映射"),
        _ => "",
    }
}

/// 名称就是页名的那几项，页名另有写法。
fn shown(spot: &Spot) -> &'static str {
    match spot.name {
        "插件" | "来源" | "仓库" => page_title(spot.page),
        "代理" => trc("标题", "代理"),
        "发送系统通知" if cfg!(windows) => tr("发送 Windows 通知"),
        name => tr(name),
    }
}

/// 有的全部：各项，和没有同名的一项的各页。共用的在前。
pub fn every(scope: &Scope) -> Vec<Found> {
    let mut all = Vec::new();
    for (host, spots, pages) in [(false, SHARED, PAGES), (true, HOST, HOST_PAGES)] {
        for page in pages.iter().filter(|page| scope.pages.contains(page)) {
            let title = page_title(page);
            let mine = spots.iter().filter(|spot| {
                let here = match spot.on {
                    On::Any => true,
                    On::WindowsPc => cfg!(windows),
                    On::Windows => scope.windows,
                    On::Here => scope.here,
                    On::Away => !scope.here,
                    On::Many => scope.many,
                };
                spot.page == *page && here && spot.ends.contains(&scope.end)
            });
            let items: Vec<Found> = mine
                .map(|spot| {
                    let name = shown(spot);
                    let whole = name == title;
                    Found {
                        page: spot.page,
                        name: name.to_string(),
                        at: if whole { "" } else { title },
                        mark: match spot.mark {
                            _ if whole => "",
                            "" => name,
                            mark => tr(mark),
                        },
                        words: spot.words,
                        host,
                    }
                })
                .collect();
            if items.iter().all(|one| !one.at.is_empty()) {
                all.push(Found {
                    page,
                    name: title.to_string(),
                    at: "",
                    mark: "",
                    words: "",
                    host,
                });
            }
            all.extend(items);
        }
    }
    all
}

/// 搜 `query`：空格隔开的每个词，名称、页名、别的叫法里有就算。整句就是名称的在前，再是别的叫法、名称里有的。
pub fn find(query: &str, scope: &Scope) -> Vec<Found> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let whole = words.join(" ");
    let mut hits: Vec<(bool, usize, Found)> = (every(scope).into_iter())
        .filter_map(|one| {
            let name = one.name.to_lowercase();
            // 界面是别的语言时，中文名称、叫法照样搜得到
            let all = format!("{name} {} {} {}", one.at, chinese(&one), one.words).to_lowercase();
            let has = |text: &str| words.iter().all(|word| text.contains(word));
            let rank = match () {
                _ if name == whole => 0,
                _ if name.contains(&whole) => 1,
                _ if all.contains(&whole) => 2,
                _ if has(&name) => 3,
                _ if has(&all) => 4,
                _ => return None,
            };
            Some((one.host, rank, one))
        })
        .collect();
    hits.sort_by_key(|(host, rank, _)| (*host, *rank));
    hits.into_iter().map(|(_, _, one)| one).collect()
}

/// 这一项界面上的原文。
fn chinese(one: &Found) -> &'static str {
    let mut all = SHARED.iter().chain(HOST);
    (all.find(|spot| spot.page == one.page && shown(spot) == one.name)).map_or("", |spot| spot.name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::i18n::{Lang, scoped};

    fn scope(end: End) -> Scope<'static> {
        Scope {
            end,
            pages: [PAGES, HOST_PAGES].concat(),
            here: true,
            windows: true,
            many: true,
        }
    }

    fn first(query: &str) -> (String, &'static str) {
        let found = find(query, &scope(End::Desktop));
        let one = found.first().unwrap_or_else(|| panic!("搜不到 {query}"));
        (one.name.clone(), one.page)
    }

    #[test]
    fn 常用的叫法都搜得到() {
        let _zh = scoped(Some(Lang::Zh));
        let wanted = [
            ("二维码", "phones"),
            ("扫码", "phones"),
            ("添加手机", "phones"),
            ("代理", "daemon"),
            ("Webhook", "alerts"),
            ("默认程序", "presets"),
            ("默认 AI", "presets"),
            ("默认模型", "presets"),
            ("开机", "general"),
            ("休眠", "power"),
            ("同步", "hosts"),
            ("深色", "appearance"),
            ("终端 字号", "terminal"),
            ("托盘", "daemon"),
        ];
        for (query, page) in wanted {
            assert_eq!(first(query).1, page, "{query}");
        }
        // 名称里有的在前；共用的在这台主机的前面
        assert_eq!(first("字号").0, "字号");
        let all = find("更新", &scope(End::Desktop));
        assert!(all.iter().position(|one| one.host) > all.iter().rposition(|one| !one.host));
        assert!(find("  ", &scope(End::Desktop)).is_empty());
        // 一整页也搜得到；页名就是那一项的只列一条
        let found = find("终端", &scope(End::Desktop));
        assert_eq!(
            (found[0].name.as_str(), found[0].at, found[0].mark),
            ("终端", "", "")
        );
        let keys = find("快捷键", &scope(End::Desktop));
        assert_eq!(keys.iter().filter(|one| one.name == "快捷键").count(), 1);
    }

    #[test]
    fn 没有的页_别的端_别的主机才有的不列() {
        let _zh = scoped(Some(Lang::Zh));
        let few = Scope {
            pages: vec!["general"],
            ..scope(End::Desktop)
        };
        assert!(find("代理", &few).is_empty());
        assert!(find("外部比较工具", &scope(End::Web)).is_empty());
        assert!(!find("Windows 密码", &scope(End::Web)).is_empty());
        let away = Scope {
            here: false,
            windows: false,
            ..scope(End::Desktop)
        };
        assert!(find("Windows 密码", &away).is_empty());
        assert!(find("公网地址", &away).is_empty());
        assert_eq!(find("跳板机", &away)[0].page, "conn");
        // 照开着 Kuai 的这台电脑，不照看着的那台
        let ime = !find("输入法", &away).is_empty();
        assert_eq!(ime, cfg!(windows));
        assert!(find("登录方式", &scope(End::Desktop)).is_empty());
    }

    #[test]
    fn 别的语言也搜得到_每项都有译文() {
        let _en = scoped(Some(Lang::En));
        assert_eq!(first("qr").1, "phones");
        assert_eq!(first("二维码").1, "phones");
        assert_eq!(first("界面语言").1, "general");
        for spot in SHARED.iter().chain(HOST) {
            assert!(
                [PAGES, HOST_PAGES].concat().contains(&spot.page),
                "{}",
                spot.page
            );
            let (name, mark) = (shown(spot), tr(spot.mark));
            assert!(name.is_ascii(), "没有译文：{name}");
            assert!(mark.trim_end_matches('…').is_ascii(), "没有译文：{mark}");
        }
        for page in [PAGES, HOST_PAGES].concat() {
            assert!(
                !page_title(page).is_empty() && page_title(page).is_ascii(),
                "{page}"
            );
        }
    }
}

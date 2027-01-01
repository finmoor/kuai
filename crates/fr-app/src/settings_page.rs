//! 设置页：常规（语言、时区、开机自启、退出前确认）、外观（深色浅色、配色、界面和对话视图的字体字号）、
//! 终端（新建终端的预设、字体、光标、滚动和复制）、提醒、AI 会话、快捷键（见 `keys_page.rs`）、手机
//! （见 `phones.rs`）、关于（版本、检查更新、源代码）。左栏和「管理此主机」一样宽，顶上能搜索；各项的
//! 画法在 `fr_ui::prefs`。
//!
//! 每一项改了马上生效、马上存盘，没有「确定」「应用」。这里只改 [`AppState`] 里的设置；
//! 换主题、换语言这些要动窗口的事，由主窗口（`workspace.rs`）看到设置变了再去做。
//! 登录时自动启动以这台电脑的启动项为准（见 `autostart.rs`），改了交给各台跟着改（见 `look_sync.rs`）。

use fr_core::i18n::{Language, tr};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::palette::PALETTES;
use fr_ui::prefs::{
    self, NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage,
};
use fr_ui::settings::{
    AUTO_FETCH_CHOICES, RightClick, TerminalCursor, TerminalSettings, ThemeChoice, UpdateChannel,
};
use fr_ui::side_row;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, Size as ControlSize, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::manager::{ManagerView, Section};
use crate::update::{self, Updater};
use fr_core::store::{QUOTA_CHOICES, SLEEP_CHOICES, every_text, sleep_text};
use fr_front::find_setting::{self, End, Found};

/// 左栏的几页。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    General,
    Look,
    Terminal,
    Chat,
    Keys,
    Alerts,
    /// 额度和休眠
    Power,
    Phones,
    About,
    /// 由「管理此主机」那边画的（[`Section::shared`]）
    Shared(Section),
}

impl Page {
    /// 几台主机共用的 `section` 在哪一页。
    pub fn of(section: Section) -> Self {
        match section {
            Section::Notify => Page::Alerts,
            section => Page::Shared(section),
        }
    }

    /// 左栏从上到下，分几组。
    const GROUPS: [&'static [Page]; 5] = [
        &[
            Page::General,
            Page::Look,
            Page::Terminal,
            Page::Chat,
            Page::Keys,
            Page::Alerts,
        ],
        &[
            Page::Shared(Section::Presets),
            Page::Shared(Section::Mcp),
            Page::Shared(Section::Skills),
            Page::Shared(Section::Memory),
            Page::Power,
        ],
        &[
            Page::Shared(Section::Plugins),
            Page::Shared(Section::Sources),
            Page::Shared(Section::Forges),
        ],
        &[Page::Shared(Section::Hosts), Page::Phones],
        &[Page::About],
    ];
}

/// 搜到的那一项在哪：设置里的一页，或者「管理此主机」里的一节。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Here(Page),
    Host(Section),
}

impl Place {
    /// [`find_setting`] 里的页。
    const ALL: [(&'static str, Place); 24] = [
        ("general", Place::Here(Page::General)),
        ("appearance", Place::Here(Page::Look)),
        ("terminal", Place::Here(Page::Terminal)),
        ("chat", Place::Here(Page::Chat)),
        ("keys", Place::Here(Page::Keys)),
        ("alerts", Place::Here(Page::Alerts)),
        ("presets", Place::Here(Page::Shared(Section::Presets))),
        ("mcp", Place::Here(Page::Shared(Section::Mcp))),
        ("skills", Place::Here(Page::Shared(Section::Skills))),
        ("memory", Place::Here(Page::Shared(Section::Memory))),
        ("power", Place::Here(Page::Power)),
        ("plugins", Place::Here(Page::Shared(Section::Plugins))),
        ("sources", Place::Here(Page::Shared(Section::Sources))),
        ("forges", Place::Here(Page::Shared(Section::Forges))),
        ("hosts", Place::Here(Page::Shared(Section::Hosts))),
        ("phones", Place::Here(Page::Phones)),
        ("about", Place::Here(Page::About)),
        ("overview", Place::Host(Section::Overview)),
        ("repos", Place::Host(Section::Repos)),
        ("programs", Place::Host(Section::Programs)),
        ("conn", Place::Host(Section::Conn)),
        ("daemon", Place::Host(Section::Daemon)),
        ("web", Place::Host(Section::Web)),
        ("maps", Place::Host(Section::Maps)),
    ];

    pub fn of(page: &str) -> Option<Self> {
        let hit = Self::ALL.iter().find(|(key, _)| *key == page);
        hit.map(|(_, place)| *place)
    }
}

/// 搜到的那一项在「管理此主机」里：由主窗口过去。
pub struct GoHost(pub Section);

impl EventEmitter<GoHost> for SettingsPage {}

/// 左栏的一行。
struct SideRow {
    page: Page,
    icon: IconName,
    title: SharedString,
    count: Option<usize>,
    need: String,
    warn: String,
}

pub struct SettingsPage {
    app: Entity<AppState>,
    updater: Entity<Updater>,
    /// 共用的几页由它画
    manager: Entity<ManagerView>,
    page: Page,
    /// 左栏顶上的搜索框：第一次画的时候建（要窗口）
    query: Option<(Entity<InputState>, Subscription)>,
    /// 搜索时点开的那一条（页、名称）
    picked: Option<(&'static str, String)>,
    /// 快捷键那一页：第一次画的时候建（里面的搜索框要窗口）
    keys: Option<Entity<crate::keys_page::KeysPage>>,
    /// 常规页的「时区」：第一次画的时候建（里面的搜索框要窗口）
    zone: Option<Entity<crate::zone_pick::ZonePick>>,
    /// 手机那一页：第一次画的时候建
    phones: Option<Entity<crate::phones::PhonesPage>>,
    _observe: [Subscription; 3],
}

impl SettingsPage {
    pub fn new(
        app: Entity<AppState>,
        updater: Entity<Updater>,
        manager: Entity<ManagerView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = [
            cx.observe(&app, |_, _, cx| cx.notify()),
            // 检查、下载的进度变了，关于页跟着画
            cx.observe(&updater, |_, _, cx| cx.notify()),
            // 左栏的数、点，共用的几页
            cx.observe(&manager, |_, _, cx| cx.notify()),
        ];
        Self {
            app,
            updater,
            manager,
            page: Page::General,
            query: None,
            picked: None,
            keys: None,
            zone: None,
            phones: None,
            _observe: observe,
        }
    }

    /// 换到 `page` 那一页（别处要打开设置的某一页时也用）。
    pub fn show_at(&mut self, page: Page, cx: &mut Context<Self>) {
        self.query = None;
        self.go(page, cx);
    }

    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        let shared = match page {
            Page::Shared(section) => Some(section),
            Page::Alerts => Some(Section::Notify),
            _ => None,
        };
        (self.manager).update(cx, |manager, cx| manager.show_shared(shared, cx));
        cx.notify();
    }

    /// 设置页打开了：看着的那一页再读一遍。
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.go(self.page, cx);
    }

    /// 现在搜得到的各项设置（标题栏的快速打开也列这些）。
    pub fn scope(&self, cx: &App) -> find_setting::Scope<'static> {
        let sections = self.manager.read(cx).sections(cx);
        let has = |place: Place| match place {
            Place::Here(Page::Shared(section)) | Place::Host(section) => {
                sections.contains(&section)
            }
            Place::Here(_) => true,
        };
        let host = self.manager.read(cx).host_key(cx);
        find_setting::Scope {
            end: End::Desktop,
            pages: (Place::ALL.iter())
                .filter(|(_, place)| has(*place))
                .map(|(key, _)| *key)
                .collect(),
            here: host == fr_ui::machines::LOCAL,
            windows: self.app.read(cx).is_windows(&host),
            many: fr_ui::sync::hosts(&self.app, &host, cx) > 1,
        }
    }

    /// 到搜到的那一项：那一页，并把那一行标出来。
    pub fn open_found(&mut self, one: &Found, cx: &mut Context<Self>) {
        let Some(place) = Place::of(one.page) else {
            return;
        };
        fr_ui::lit::point(one.mark, cx);
        self.picked = Some((one.page, one.name.clone()));
        match place {
            Place::Here(page) => self.go(page, cx),
            Place::Host(section) => cx.emit(GoHost(section)),
        }
    }

    /// 搜索框里的字搜到的；没输入时是 None。
    fn found(&self, cx: &App) -> Option<Vec<Found>> {
        let (input, _) = self.query.as_ref()?;
        let query = input.read(cx).value();
        let typed = !query.trim().is_empty();
        typed.then(|| find_setting::find(&query, &self.scope(cx)))
    }

    /// 设置页关上了。
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.query = None;
        (self.manager).update(cx, |manager, cx| manager.show_shared(None, cx));
    }

    /// 快捷键：上面键盘图、下面分组列出，整页由 [`crate::keys_page::KeysPage`] 画。
    fn shortcuts(&self, keys: Entity<crate::keys_page::KeysPage>) -> SettingPage {
        SettingPage::new(tr("快捷键"), IconName::Keyboard)
            .wide()
            .fill()
            .description(tr(
                "终端有焦点时，Kuai 只处理终端快捷键，其余按键交给终端程序。",
            ))
            .group(
                SettingGroup::new()
                    .plain()
                    .item(SettingItem::render(move |_, _, _| keys.clone())),
            )
    }

    /// 手机：已添加的手机、跳板机、添加手机，整页由 [`crate::phones::PhonesPage`] 画。
    fn phones(&self, phones: Entity<crate::phones::PhonesPage>) -> SettingPage {
        SettingPage::new(tr("手机"), IconName::Smartphone).group(
            SettingGroup::new()
                .plain()
                .item(SettingItem::render(move |_, _, _| phones.clone())),
        )
    }

    fn general(&self) -> SettingPage {
        let app = self.app.clone();
        let language = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("界面语言"),
                SettingField::dropdown(
                    Language::ALL
                        .iter()
                        .map(|l| (l.key().into(), l.label().into()))
                        .collect(),
                    move |cx| get.read(cx).settings.language.key().into(),
                    move |value: SharedString, cx| {
                        let language = Language::ALL
                            .into_iter()
                            .find(|l| l.key() == value.as_ref())
                            .unwrap_or_default();
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.language = language)
                        });
                    },
                ),
            )
            .description(tr("立即生效，已显示的通知不受影响。"))
        };
        let zone = {
            let pick = self.zone.clone();
            SettingItem::new(
                tr("时区"),
                SettingField::render(move |_, _, _| div().children(pick.clone())),
            )
            .description(tr("界面中的时间按此时区显示，主机时区不同时附主机时间。"))
        };
        let autostart = {
            let set = app.clone();
            SettingItem::new(
                tr("登录时自动启动"),
                SettingField::switch(
                    |_| fr_ui::autostart::enabled(),
                    move |on, cx| {
                        match fr_ui::autostart::set(on) {
                            Ok(()) => set.update(cx, |app, cx| {
                                app.update_settings(cx, |s| s.starts_at_login(on))
                            }),
                            Err(err) => report(format!("{err:#}"), cx),
                        }
                        cx.refresh_windows();
                    },
                ),
            )
            .description(tr("启动时最小化窗口。"))
        };
        let confirm_quit = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("退出前确认"),
                SettingField::switch(
                    move |cx| get.read(cx).settings.confirm_quit,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.confirm_quit = on)
                        })
                    },
                ),
            )
            .description(tr("有未保存的修改或本机终端正在运行时始终确认。"))
        };
        let auto_fetch = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("自动获取"),
                SettingField::dropdown(
                    AUTO_FETCH_CHOICES
                        .iter()
                        .map(|minutes| (minutes.to_string().into(), auto_fetch_label(*minutes)))
                        .collect(),
                    move |cx| get.read(cx).settings.auto_fetch_minutes.to_string().into(),
                    move |value: SharedString, cx| {
                        let minutes = value.parse().unwrap_or(0);
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.auto_fetch_minutes = minutes)
                        });
                    },
                ),
            )
            .description(tr(
                "定时后台获取当前仓库（git fetch --all），需密码时跳过。",
            ))
        };
        let changes_view = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("本地修改默认视图"),
                SettingField::dropdown(
                    vec![
                        ("split".into(), tr("分栏").into()),
                        ("single".into(), tr("单列表").into()),
                    ],
                    move |cx| match get.read(cx).settings.changes_single {
                        true => "single".into(),
                        false => "split".into(),
                    },
                    move |value: SharedString, cx| {
                        let single = value.as_ref() == "single";
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.changes_single = single)
                        });
                    },
                ),
            )
            .description(tr(
                "「分栏」区分已暂存和未暂存文件；「单列表」勾选即暂存。各仓库可在「本地修改」中单独切换。",
            ))
        };
        let code_size = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("代码字号"),
                SettingField::dropdown(
                    fr_ui::settings::CODE_SIZES
                        .map(|size| (size.to_string().into(), format!("{size} px").into()))
                        .collect(),
                    move |cx| get.read(cx).settings.code_font_size.to_string().into(),
                    move |value: SharedString, cx| {
                        let size = value.parse().unwrap_or(13);
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.code_font_size = size)
                        });
                    },
                ),
            )
            .description(tr(
                "适用于改动、合并编辑器和文件页。改动中可用 Ctrl+滚轮调整。",
            ))
        };
        let tab_width = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("Tab 宽度"),
                SettingField::dropdown(
                    fr_ui::settings::TAB_WIDTHS
                        .iter()
                        .map(|width| {
                            (
                                width.to_string().into(),
                                tf!("{n} 个空格", n = width).into(),
                            )
                        })
                        .collect(),
                    move |cx| get.read(cx).settings.tab_width.to_string().into(),
                    move |value: SharedString, cx| {
                        let width = value.parse().unwrap_or(4);
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.tab_width = width)
                        });
                    },
                ),
            )
            .description(tr("用于改动视图。"))
        };
        // 外部比较、合并工具：选一个认得的，或者自定义命令
        let tool_choices = |kind: fr_ui::ext_tools::Kind| {
            let mut choices: Vec<(SharedString, SharedString)> =
                vec![("".into(), tr("不使用").into())];
            choices.extend(
                fr_ui::ext_tools::PRESETS
                    .iter()
                    .filter(|p| {
                        // WinMerge 只有 Windows 版；比较、合并都能用的才列
                        p.id != "winmerge" || cfg!(windows)
                    })
                    // 没装的写明，选了也用不了
                    .map(|p| {
                        let label: SharedString = match fr_ui::ext_tools::installed(p.id) {
                            true => p.name.into(),
                            false => tf!("{name}（未找到）", name = p.name).into(),
                        };
                        (p.id.into(), label)
                    }),
            );
            let _ = kind;
            choices.push((fr_ui::ext_tools::CUSTOM.into(), tr("自定义命令").into()));
            choices
        };
        let diff_tool = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("外部比较工具"),
                SettingField::dropdown(
                    tool_choices(fr_ui::ext_tools::Kind::Diff),
                    move |cx| get.read(cx).settings.diff_tool.clone().into(),
                    move |value: SharedString, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.diff_tool = value.to_string())
                        });
                    },
                ),
            )
            .description(tr(
                "在文件右键菜单中选择「用外部工具比较」。远程主机上的文件版本将复制到本机。",
            ))
        };
        let diff_cmd = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("自定义比较命令"),
                SettingField::input(
                    move |cx| get.read(cx).settings.diff_tool_cmd.clone().into(),
                    move |value: SharedString, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.diff_tool_cmd = value.trim().to_string())
                        });
                    },
                ),
            )
            .description(tr("选用「自定义命令」时：$LOCAL 为左侧，$REMOTE 为右侧。例如 code --wait --diff $LOCAL $REMOTE。"))
            .shown_when(custom_tool(&self.app, |s| &s.diff_tool))
        };
        let merge_tool = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("外部合并工具"),
                SettingField::dropdown(
                    tool_choices(fr_ui::ext_tools::Kind::Merge),
                    move |cx| get.read(cx).settings.merge_tool.clone().into(),
                    move |value: SharedString, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.merge_tool = value.to_string())
                        });
                    },
                ),
            )
            .description(tr("用于「用外部工具合并」解决冲突。"))
        };
        let merge_cmd = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("自定义合并命令"),
                SettingField::input(
                    move |cx| get.read(cx).settings.merge_tool_cmd.clone().into(),
                    move |value: SharedString, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.merge_tool_cmd = value.trim().to_string())
                        });
                    },
                ),
            )
            .description(tr("选用「自定义命令」时：$LOCAL 当前版本、$REMOTE 传入的版本、$BASE 共同祖先、$MERGED 结果文件。"))
            .shown_when(custom_tool(&self.app, |s| &s.merge_tool))
        };
        let confirm_discard = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("丢弃改动前确认"),
                SettingField::switch(
                    move |cx| get.read(cx).settings.confirm_discard,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.confirm_discard = on)
                        })
                    },
                ),
            )
            .description(tr(
                "适用于文件、块和行；关闭确认后直接丢弃。可在通知中撤销（Ctrl+Z）。",
            ))
        };
        let stash = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("默认先贮藏未提交的改动"),
                SettingField::switch(
                    move |cx| get.read(cx).settings.stash_before_switch,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.stash_before_switch = on)
                        })
                    },
                ),
            )
            .description(tr("适用于切换分支、检出或拉取。"))
        };
        SettingPage::new(tr("常规"), IconName::Settings2)
            .group(
                SettingGroup::new()
                    .title(tr("语言和时区"))
                    .item(language)
                    .item(zone),
            )
            .group(
                SettingGroup::new()
                    .title(tr("启动和关闭"))
                    .item(autostart)
                    .item(confirm_quit),
            )
            .group(
                SettingGroup::new()
                    .title(tr("代码"))
                    .item(code_size)
                    .item(tab_width),
            )
            .group(
                SettingGroup::new()
                    .title("Git")
                    .item(auto_fetch)
                    .item(changes_view)
                    .item(confirm_discard)
                    .item(stash),
            )
            .group(
                SettingGroup::new()
                    .title(tr("外部工具"))
                    .item(diff_tool)
                    .item(diff_cmd)
                    .item(merge_tool)
                    .item(merge_cmd),
            )
    }

    /// 终端：最上面是预览，下面是字体、光标、滚动和复制、本机仓库用哪个 shell。
    /// 每一项改了马上作用在所有开着的终端上（见 `terminal::prefs`）。
    fn terminal(&self, cx: &App) -> SettingPage {
        let app = self.app.clone();
        let defaults = TerminalSettings::default();
        // 读终端设置里的一项、改一项
        fn get<T>(
            app: &Entity<AppState>,
            read: impl Fn(&TerminalSettings) -> T + 'static,
        ) -> impl Fn(&App) -> T + 'static {
            let app = app.clone();
            move |cx| read(&app.read(cx).settings.terminal)
        }
        fn set<T>(
            app: &Entity<AppState>,
            write: impl Fn(&mut TerminalSettings, T) + 'static,
        ) -> impl Fn(T, &mut App) + 'static {
            let app = app.clone();
            move |value, cx| {
                app.update(cx, |app, cx| {
                    app.update_settings(cx, |s| write(&mut s.terminal, value))
                })
            }
        }

        let preview = SettingItem::render(|_, _, cx| prefs::free(fr_term::terminal::preview(cx)));

        let font = {
            let (read, write) = (app.clone(), app.clone());
            let (dirty, reset) = (app.clone(), app.clone());
            let default = defaults.font.clone();
            let default_again = default.clone();
            SettingItem::new(
                tr("字体"),
                SettingField::render(move |options, _, cx| {
                    let current: SharedString = read.read(cx).settings.terminal.font.clone().into();
                    let mut fonts: Vec<FontOption> = fr_term::terminal::font_choices(cx)
                        .monospace
                        .iter()
                        .map(|name| FontOption::font(name.clone()))
                        .collect();
                    // 设置里写着的字体这台电脑上没装：照样列出来，不然下拉里没有选中的那一项
                    if !fonts.iter().any(|font| font.value == current) {
                        fonts.insert(0, FontOption::font(current.clone()));
                    }
                    let write = write.clone();
                    font_dropdown(
                        "terminal-font",
                        current,
                        fonts,
                        options.size(),
                        move |name, cx| {
                            write.update(cx, |app, cx| {
                                app.update_settings(cx, |s| s.terminal.font = name.to_string())
                            })
                        },
                        cx,
                    )
                })
                .on_reset(
                    move |cx| dirty.read(cx).settings.terminal.font != default,
                    move |_, cx| {
                        let font = default_again.clone();
                        reset.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.terminal.font = font)
                        })
                    },
                ),
            )
            .description(tr("仅列出等宽字体。"))
        };
        let cjk_font = {
            let (read, write) = (app.clone(), app.clone());
            let (dirty, reset) = (app.clone(), app.clone());
            SettingItem::new(
                tr("中文字体"),
                SettingField::render(move |options, _, cx| {
                    let current: SharedString =
                        read.read(cx).settings.terminal.cjk_font.clone().into();
                    let mut fonts = vec![FontOption {
                        value: SharedString::default(),
                        label: tr("跟随系统").into(),
                        family: None,
                    }];
                    fonts.extend(
                        fr_term::terminal::font_choices(cx)
                            .cjk
                            .iter()
                            .map(|name| FontOption::font(name.clone())),
                    );
                    if !fonts.iter().any(|font| font.value == current) {
                        fonts.insert(1, FontOption::font(current.clone()));
                    }
                    let write = write.clone();
                    font_dropdown(
                        "terminal-cjk-font",
                        current,
                        fonts,
                        options.size(),
                        move |name, cx| {
                            write.update(cx, |app, cx| {
                                app.update_settings(cx, |s| s.terminal.cjk_font = name.to_string())
                            })
                        },
                        cx,
                    )
                })
                .on_reset(
                    move |cx| !dirty.read(cx).settings.terminal.cjk_font.is_empty(),
                    move |_, cx| {
                        reset.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.terminal.cjk_font.clear())
                        })
                    },
                ),
            )
            .description(tr("此字体补充主字体缺少的中文字符，每字占两格。"))
        };
        let font_size = SettingItem::new(
            tr("字号"),
            SettingField::number_input(
                NumberFieldOptions {
                    min: f64::from(TerminalSettings::MIN_SIZE),
                    max: f64::from(TerminalSettings::MAX_SIZE),
                    step: 1.,
                },
                get(&app, |t| f64::from(t.font_size)),
                set(&app, |t, size: f64| t.font_size = size as f32),
            )
            .default_value(f64::from(defaults.font_size)),
        )
        .description(tr("终端内：Ctrl+加号或 Ctrl+减号调整，Ctrl+0 恢复默认。"));
        let line_height = {
            let key = |height: f32| SharedString::from(format!("{height}"));
            let label = |height: f32| -> SharedString {
                match height {
                    1. => tr("1.0（紧凑）").into(),
                    1.25 => tr("1.25（默认）").into(),
                    1.6 => tr("1.6（宽松）").into(),
                    h => format!("{h}").into(),
                }
            };
            SettingItem::new(
                tr("行高"),
                SettingField::dropdown(
                    TerminalSettings::LINE_HEIGHTS
                        .into_iter()
                        .map(|height| (key(height), label(height)))
                        .collect(),
                    get(&app, move |t| key(t.line_height)),
                    set(&app, |t, value: SharedString| {
                        t.line_height = value.parse().unwrap_or(1.25)
                    }),
                )
                .default_value(key(defaults.line_height)),
            )
        };

        let cursor = {
            let (read, write) = (app.clone(), app.clone());
            let (dirty, reset) = (app.clone(), app.clone());
            SettingItem::new(
                tr("光标样式"),
                SettingField::render(move |_, _, cx| {
                    let current = read.read(cx).settings.terminal.cursor;
                    fr_ui::ui::segs(cx).children(TerminalCursor::ALL.into_iter().enumerate().map(
                        |(ix, choice)| {
                            let write = write.clone();
                            fr_ui::ui::seg(
                                ("terminal-cursor", ix),
                                choice.label(),
                                choice == current,
                                cx,
                            )
                            .on_click(move |_, _, cx| {
                                write.update(cx, |app, cx| {
                                    app.update_settings(cx, |s| s.terminal.cursor = choice)
                                })
                            })
                        },
                    ))
                })
                .on_reset(
                    move |cx| dirty.read(cx).settings.terminal.cursor != TerminalCursor::default(),
                    move |_, cx| {
                        reset.update(cx, |app, cx| {
                            app.update_settings(cx, |s| {
                                s.terminal.cursor = TerminalCursor::default()
                            })
                        })
                    },
                ),
            )
            .description(tr("终端程序可临时更改光标样式。"))
        };
        let blink = SettingItem::new(
            tr("光标闪烁"),
            SettingField::switch(
                get(&app, |t| t.cursor_blink),
                set(&app, |t, on: bool| t.cursor_blink = on),
            )
            .default_value(defaults.cursor_blink),
        );

        let scrollback = {
            let key = |lines: usize| SharedString::from(lines.to_string());
            SettingItem::new(
                tr("回滚行数"),
                SettingField::dropdown(
                    TerminalSettings::SCROLLBACKS
                        .into_iter()
                        .map(|lines| {
                            let label = match lines {
                                10_000 => tf!("{n} 行（默认）", n = group_digits(lines)),
                                _ => tf!("{n} 行", n = group_digits(lines)),
                            };
                            (key(lines), label.into())
                        })
                        .collect(),
                    get(&app, move |t| key(t.scrollback)),
                    set(&app, |t, value: SharedString| {
                        t.scrollback = value.parse().unwrap_or(10_000)
                    }),
                )
                .default_value(key(defaults.scrollback)),
            )
            .description(tr(
                "每个终端保留的输出行数。远程主机重连后可查看最近 2,000 行。",
            ))
        };
        let copy_on_select = SettingItem::new(
            tr("选中即复制"),
            SettingField::switch(
                get(&app, |t| t.copy_on_select),
                set(&app, |t, on: bool| t.copy_on_select = on),
            )
            .default_value(defaults.copy_on_select),
        );
        let ctrl_v = SettingItem::new(
            tr("Ctrl+V 交给程序"),
            SettingField::switch(
                get(&app, |t| t.ctrl_v_to_program),
                set(&app, |t, on: bool| t.ctrl_v_to_program = on),
            )
            .default_value(defaults.ctrl_v_to_program),
        )
        .description(tr("启用后，使用 Ctrl+Shift+V 或 Shift+Insert 粘贴。"));
        // 中文输入法挡住敲命令（「git log」打成「给i他log」）：点进终端时切到英文。只 Windows 有
        let ime_english = SettingItem::new(
            tr("终端聚焦时切换英文输入"),
            SettingField::switch(
                get(&app, |t| t.ime_english),
                set(&app, |t, on: bool| t.ime_english = on),
            )
            .default_value(defaults.ime_english),
        )
        .description(tr("仅切换中文输入法的模式。输入中文时请手动切回。"));
        let right_click = {
            let key = |choice: RightClick| -> SharedString {
                match choice {
                    RightClick::Paste => "paste".into(),
                    RightClick::Menu => "menu".into(),
                }
            };
            SettingItem::new(
                tr("右键"),
                SettingField::dropdown(
                    RightClick::ALL
                        .into_iter()
                        .map(|choice| (key(choice), choice.label().into()))
                        .collect(),
                    get(&app, move |t| key(t.right_click)),
                    set(&app, move |t, value: SharedString| {
                        t.right_click = RightClick::ALL
                            .into_iter()
                            .find(|choice| key(*choice) == value)
                            .unwrap_or_default()
                    }),
                )
                .default_value(key(defaults.right_click)),
            )
        };

        let shell = {
            let (get, set) = (app.clone(), app.clone());
            // 存的是空字符串时自动挑；下拉里的项不能是空的，用 auto 代替
            let mut options: Vec<(SharedString, SharedString)> =
                vec![("auto".into(), tr("自动").into())];
            options.extend(
                fr_ui::shell::local_shells(app.read(cx).machine_id(fr_ui::machines::LOCAL))
                    .into_iter()
                    .map(|shell| (shell.id.into(), shell.label.into())),
            );
            // 在别的主机上选的，这台没有：照样写着
            let picked = app.read(cx).settings.terminal_shell.clone();
            if !picked.is_empty() && !options.iter().any(|(id, _)| *id == *picked) {
                let name = fr_core::shell::windows_name(&picked).unwrap_or(&picked);
                options.push((picked.clone().into(), name.to_string().into()));
            }
            let about = match cfg!(windows) {
                true => tr("仅对新终端生效，用于所有 Windows 主机。"),
                false => tr("仅对新终端生效。远程主机上的仓库使用其登录 shell。"),
            };
            let state = app.read(cx);
            let lacking = (state.machine(fr_ui::machines::LOCAL))
                .map(|one| {
                    let me = state.machine_id(fr_ui::machines::LOCAL);
                    fr_core::sync_view::shell_note(&one.store, me)
                })
                .filter(|lacking| !lacking.is_empty());
            let about = [Some(about.to_string()), lacking];
            let about: Vec<String> = about.into_iter().flatten().collect();
            SettingItem::new(
                tr("默认 shell"),
                SettingField::dropdown(
                    options,
                    move |cx| match get.read(cx).settings.terminal_shell.as_str() {
                        "" => "auto".into(),
                        id => id.to_string().into(),
                    },
                    move |value: SharedString, cx| {
                        let id = match value.as_ref() {
                            "auto" => String::new(),
                            id => id.to_string(),
                        };
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.terminal_shell = id)
                        });
                    },
                ),
            )
            .description(about.join("\n"))
        };
        SettingPage::new(tr("终端"), IconName::SquareTerminal)
            .description(tr("改动立即作用于所有已打开的终端。"))
            .group(
                SettingGroup::new()
                    .item(preview)
                    .item(font)
                    .item(cjk_font)
                    .item(font_size)
                    .item(line_height),
            )
            .group(
                SettingGroup::new()
                    .title(tr("光标"))
                    .item(cursor)
                    .item(blink),
            )
            .group({
                let group = SettingGroup::new()
                    .title(tr("滚动和复制"))
                    .item(scrollback)
                    .item(copy_on_select)
                    .item(right_click)
                    .item(ctrl_v);
                match cfg!(windows) {
                    true => group.item(ime_english),
                    false => group,
                }
            })
            .group(fr_ui::presets::settings_group().item(shell))
    }

    /// 通知：Kuai 打开时哪些时候提醒，没打开时发到哪些渠道。
    fn alerts(&self) -> SettingPage {
        let app = self.app.clone();
        // 没开「会话待查看时提醒」时下面几样不列
        let alerting = {
            let app = app.clone();
            move || {
                let app = app.clone();
                move |cx: &App| app.read(cx).settings.notify_terminal_stopped
            }
        };
        let notify = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("会话待查看时提醒"),
                SettingField::switch(
                    move |cx| get.read(cx).settings.notify_terminal_stopped,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.notify_terminal_stopped = on)
                        })
                    },
                ),
            )
            .description(tr(
                "AI 回复完成或等待确认，且尚未查看。Kuai 不在前台时，任务栏按钮闪烁。",
            ))
        };
        // AI 程序静默多久算待查看：程序表里设了 `wait` 的各家分开设（`id`），None 是别的 AI 程序
        let wait = |label: SharedString, id: Option<&'static str>, default: u32| {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                label,
                SettingField::dropdown(
                    fr_ui::settings::TermAlerts::MINUTES
                        .into_iter()
                        .map(|minutes| {
                            let text = match minutes == default {
                                true => tf!("{n} 分钟（默认）", n = minutes.to_string()),
                                false => tf!("{n} 分钟", n = minutes.to_string()),
                            };
                            (minutes.to_string().into(), text.into())
                        })
                        .collect(),
                    move |cx| {
                        let alerts = &get.read(cx).settings.term_alerts;
                        alerts.minutes(id).to_string().into()
                    },
                    move |value: SharedString, cx| {
                        let minutes: u32 = value.parse().unwrap_or(default);
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.term_alerts.set_minutes(id, minutes))
                        });
                    },
                )
                .default_value(SharedString::from(default.to_string())),
            )
        };
        let defaults_alerts = fr_ui::settings::TermAlerts::default();
        let waits: Vec<SettingItem> = (fr_ui::settings::TermAlerts::programs().enumerate())
            .map(|(ix, program)| {
                let label = tf!("{program} 静默超时", program = program.name);
                let id = program.spec().id;
                let item = wait(label.into(), Some(id), defaults_alerts.minutes(Some(id)));
                match ix {
                    0 => item.description(tr("静默时长过短可能误报。")),
                    _ => item,
                }
            })
            .collect();
        // 别的：程序表里没分开设的前三家
        let others: Vec<&str> = (fr_core::program::Program::all())
            .filter(|program| {
                program.wait.is_none() && *program != fr_core::program::Program::OTHER
            })
            .take(3)
            .map(|program| program.spec().name)
            .collect();
        let wait_other = wait(
            tr("其他 AI 程序静默超时").into(),
            None,
            defaults_alerts.other,
        )
        .description(tf!("{programs} 等。", programs = others.join(tr("、"))));
        let notify_system = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                match cfg!(windows) {
                    true => tr("发送 Windows 通知"),
                    false => tr("发送系统通知"),
                },
                SettingField::switch(
                    move |cx| get.read(cx).settings.notify_terminal_system,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.notify_terminal_system = on)
                        })
                    },
                ),
            )
            .description(tr("Kuai 不在前台时发送。点击通知前往会话。"))
        };
        // 通知渠道由「管理此主机」那边读、画
        let manager = self.manager.clone();
        let channels = SettingItem::render(move |_, _, cx| {
            let page = manager.update(cx, |manager, cx| manager.notify(cx));
            div().children(page)
        });
        SettingPage::new(tr("通知"), IconName::Bell)
            .group(
                SettingGroup::new()
                    .title(tr("Kuai 打开时"))
                    .item(notify)
                    .items(waits.into_iter().chain([wait_other]).map({
                        let alerting = alerting.clone();
                        move |one| one.sub().shown_when(alerting())
                    }))
                    .item(notify_system.shown_when(alerting())),
            )
            .group(
                SettingGroup::new()
                    .title(tr("Kuai 未打开时也发送"))
                    .plain()
                    .item(channels),
            )
    }

    /// 对话：默认显示它还是终端，字体、字号。
    fn chat(&self, cx: &App) -> SettingPage {
        let app = self.app.clone();
        let session_show = {
            use fr_ui::settings::SessionShow;
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("AI 会话默认显示"),
                SettingField::dropdown(
                    SessionShow::ALL
                        .iter()
                        .map(|show| (show.key().into(), show.label().into()))
                        .collect(),
                    move |cx| get.read(cx).settings.session_show.key().into(),
                    move |value: SharedString, cx| {
                        let show = SessionShow::ALL
                            .into_iter()
                            .find(|show| show.key() == value.as_ref())
                            .unwrap_or_default();
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.session_show = show)
                        });
                    },
                )
                .default_value(SharedString::from(SessionShow::default().key())),
            )
            .description(tr("终端中的 AI 程序关联了对话时生效，可在会话顶栏切换。"))
        };
        SettingPage::new(tr("对话"), IconName::MessageSquare)
            .group(SettingGroup::new().item(session_show))
            .group(
                SettingGroup::new()
                    .title(tr("字体"))
                    .item(text_font(&app, true, cx))
                    .item(chat_size(&app))
                    .item(font_preview()),
            )
    }

    /// 额度和休眠：各台主机的常驻进程都照着做，存在看着的这台主机上，由它同步给别的。
    fn power(&self, cx: &App) -> SettingPage {
        let app = self.app.clone();
        let key = self.manager.read(cx).host_key(cx);
        let conn = self.app.read(cx).live_conn(&key);
        let live = conn.is_some();
        // 看着的那台现在记着的
        let read = |value: fn(&fr_core::store::Store) -> bool| {
            let (app, key) = (app.clone(), key.clone());
            move |cx: &App| {
                let app = app.read(cx);
                app.machine(&key).is_some_and(|m| value(&m.store))
            }
        };
        let choices =
            |list: &[u32], text: fn(u32) -> String| -> Vec<(SharedString, SharedString)> {
                (list.iter())
                    .map(|minutes| (minutes.to_string().into(), text(*minutes).into()))
                    .collect()
            };
        let minutes = |value: fn(&fr_core::store::Store) -> u32| {
            let (app, key) = (app.clone(), key.clone());
            move |cx: &App| -> SharedString {
                let app = app.read(cx);
                let minutes = app.machine(&key).map_or(0, |m| value(&m.store));
                minutes.to_string().into()
            }
        };
        let gone = move |_: &App| !live;
        let (quota_on, go_on, sleep_on) = (
            read(|store| !store.quota_off),
            read(|store| !store.go_on_off),
            read(|store| !store.sleep_off),
        );
        let quota = {
            let (app, key) = (app.clone(), key.clone());
            SettingItem::new(
                tr("定时查询用量"),
                SettingField::switch(quota_on.clone(), move |on, cx| {
                    app.update(cx, |app, cx| app.set_quota(&key, on, 0, cx));
                }),
            )
            .description(tr(
                "Claude Code、Codex、Antigravity CLI 的订阅；查询不消耗额度，关闭后不显示额度。",
            ))
            .off_when(gone)
        };
        let every = {
            let (app, key) = (app.clone(), key.clone());
            SettingItem::new(
                tr("查询间隔"),
                SettingField::dropdown(
                    choices(&QUOTA_CHOICES, every_text),
                    minutes(|store| store.quota_minutes()),
                    move |value: SharedString, cx| {
                        let every = value.parse().unwrap_or(0);
                        app.update(cx, |app, cx| app.set_quota(&key, true, every, cx));
                    },
                ),
            )
            .sub()
            .shown_when(quota_on)
            .off_when(gone)
        };
        let resume = {
            let (app, key) = (app.clone(), key.clone());
            SettingItem::new(
                tr("额度重置后自动继续"),
                SettingField::switch(go_on, move |on, cx| {
                    app.update(cx, |app, cx| app.set_go_on(&key, on, cx));
                }),
            )
            .description(tr(
                "会话因额度用完停下的，重置后自动发送“继续”；可在会话中单独开关。",
            ))
            .off_when(gone)
        };
        let sleep = {
            let (app, key) = (app.clone(), key.clone());
            SettingItem::new(
                tr("休眠闲置的 AI 会话"),
                SettingField::switch(sleep_on.clone(), move |on, cx| {
                    app.update(cx, |app, cx| app.set_sleep(&key, on, 0, cx));
                }),
            )
            .description(tr("结束程序以释放内存，可随时恢复。"))
            .off_when(gone)
        };
        let after = {
            let (app, key) = (app.clone(), key.clone());
            SettingItem::new(
                tr("闲置时长"),
                SettingField::dropdown(
                    choices(&SLEEP_CHOICES, |minutes| sleep_text(minutes).to_string()),
                    minutes(|store| store.sleep_minutes()),
                    move |value: SharedString, cx| {
                        let after = value.parse().unwrap_or(0);
                        app.update(cx, |app, cx| app.set_sleep(&key, true, after, cx));
                    },
                ),
            )
            .sub()
            .shown_when(sleep_on)
            .off_when(gone)
        };
        let can = |cap| conn.as_ref().is_none_or(|conn| conn.can(cap));
        let mut limits = SettingGroup::new().title(tr("额度"));
        if can(fr_core::protocol::CAP_QUOTA_SET) {
            limits = limits.item(quota).item(every);
        }
        if can(fr_core::protocol::CAP_GO_ON) {
            limits = limits.item(resume);
        }
        SettingPage::new(tr("额度和休眠"), IconName::Gauge)
            .group(limits)
            .group(
                SettingGroup::new()
                    .title(tr("休眠"))
                    .item(sleep)
                    .item(after),
            )
    }

    fn appearance(&self, cx: &App) -> SettingPage {
        let app = self.app.clone();
        let mode = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("颜色模式"),
                SettingField::dropdown(
                    ThemeChoice::ALL
                        .iter()
                        .map(|c| (theme_key(*c).into(), c.label().into()))
                        .collect(),
                    move |cx| theme_key(get.read(cx).settings.theme).into(),
                    move |value: SharedString, cx| {
                        let choice = ThemeChoice::ALL
                            .into_iter()
                            .find(|c| theme_key(*c) == value.as_ref())
                            .unwrap_or_default();
                        set.update(cx, |app, cx| app.update_settings(cx, |s| s.theme = choice));
                    },
                ),
            )
        };
        let palette_item = |dark: bool| {
            let (get, set) = (app.clone(), app.clone());
            let options = PALETTES
                .iter()
                .filter(|p| p.dark == dark)
                .map(|p| (p.id.into(), p.label().into()))
                .collect();
            SettingItem::new(
                if dark {
                    tr("深色模式配色")
                } else {
                    tr("浅色模式配色")
                },
                SettingField::dropdown(
                    options,
                    move |cx| {
                        let settings = &get.read(cx).settings;
                        let id = if dark {
                            &settings.dark_theme
                        } else {
                            &settings.light_theme
                        };
                        fr_ui::palette::find(id, dark).id.into()
                    },
                    move |value: SharedString, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| {
                                if dark {
                                    s.dark_theme = value.to_string();
                                } else {
                                    s.light_theme = value.to_string();
                                }
                            })
                        });
                    },
                ),
            )
        };
        let last_line = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("显示最后一行输出"),
                SettingField::switch(
                    move |cx| get.read(cx).settings.term_alerts.last_line,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.term_alerts.last_line = on)
                        })
                    },
                )
                .default_value(fr_ui::settings::TermAlerts::default().last_line),
            )
            .description(tr("在会话页的终端名称下显示。同屏显示的终端将减少。"))
        };
        SettingPage::new(tr("外观"), IconName::Palette)
            .group(
                SettingGroup::new()
                    .title(tr("主题"))
                    .item(mode)
                    .item(palette_item(false))
                    .item(palette_item(true)),
            )
            .group(
                SettingGroup::new()
                    .title(tr("界面"))
                    .item(text_font(&app, false, cx))
                    .item(ui_size(&app)),
            )
            .group(SettingGroup::new().title(tr("左栏")).item(last_line))
            .group(
                SettingGroup::new()
                    .title(tr("全部配色"))
                    .item(SettingItem::render({
                        let app = app.clone();
                        move |_, window, cx| {
                            let active =
                                fr_ui::appearance::current_palette(&app.read(cx).settings, window)
                                    .id;
                            swatches(&app, active, cx)
                        }
                    })),
            )
    }

    fn about(&self) -> SettingPage {
        let updater = self.updater.clone();
        let version =
            SettingItem::render(move |_, _, cx| crate::update_view::about_version(&updater, cx));
        let check_updates = {
            let (get, set) = (self.app.clone(), self.app.clone());
            SettingItem::new(
                tr("自动检查更新"),
                SettingField::switch(
                    move |cx| get.read(cx).settings.check_updates,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.check_updates = on)
                        })
                    },
                ),
            )
            .description(tr("启动时及每 2 小时检查。"))
        };
        let channel = {
            let (get, set) = (self.app.clone(), self.app.clone());
            let updater = self.updater.clone();
            SettingItem::new(
                tr("更新通道"),
                SettingField::dropdown(
                    UpdateChannel::ALL
                        .iter()
                        .map(|one| (one.key().into(), one.label().into()))
                        .collect(),
                    move |cx| get.read(cx).settings.update_channel().key().into(),
                    move |value: SharedString, cx| {
                        let picked = (UpdateChannel::ALL.into_iter())
                            .find(|one| one.key() == value.as_ref())
                            .unwrap_or_default();
                        if set.read(cx).settings.update_channel() == picked {
                            return;
                        }
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.update_channel = Some(picked))
                        });
                        updater.update(cx, |updater, cx| updater.channel_changed(cx));
                    },
                ),
            )
            .description(tr(
                "预览版提前提供新功能，可能不稳定。换回正式版不会降级，下一个正式版发布后更新。",
            ))
        };
        let source = SettingItem::new(
            tr("源代码"),
            SettingField::render(|_, _, _| {
                Button::new("open-repo")
                    .secondary()
                    .small()
                    .icon(Icon::new(IconName::ExternalLink))
                    .label(tr("打开"))
                    .on_click(|_, window, cx| {
                        let result = fr_ui::shell::open_url(&update::repo_url());
                        fr_ui::shell::report(result, window, cx);
                    })
            }),
        )
        .description(
            update::repo_url()
                .trim_start_matches("https://")
                .to_string(),
        );
        // 以前各版改了什么：CHANGELOG 在仓库里
        let changelog = SettingItem::new(
            tr("更新记录"),
            SettingField::render(|_, _, _| {
                Button::new("open-changelog")
                    .secondary()
                    .small()
                    .icon(Icon::new(IconName::ExternalLink))
                    .label(tr("打开"))
                    .on_click(|_, window, cx| {
                        let url = update::changelog_url();
                        let result = fr_ui::shell::open_url(&url);
                        fr_ui::shell::report(result, window, cx);
                    })
            }),
        );
        // 报告问题：开 GitHub 的新建 Issue 页；附诊断信息的话先在下面「复制诊断信息…」里看过再贴
        let issues = SettingItem::new(
            tr("报告问题"),
            SettingField::render(|_, _, _| {
                Button::new("open-issues")
                    .secondary()
                    .small()
                    .icon(Icon::new(IconName::ExternalLink))
                    .label(tr("打开"))
                    .on_click(|_, window, cx| {
                        let url = format!("{}/issues/new", update::repo_url());
                        let result = fr_ui::shell::open_url(&url);
                        fr_ui::shell::report(result, window, cx);
                    })
            }),
        )
        .description(tr(
            "在 GitHub 新建 Issue，可附上「复制诊断信息…」中的内容。安全问题请通过仓库 Security 页的「Report a vulnerability」私下报告，勿公开提 Issue。",
        ));
        // GPL-3.0 要求的「适当的法律声明」：版权、不提供担保、可以按 GPL 再分发、在哪看全文。
        // 原版界面上显示了，改版也必须保留（第 5 条 d 款）
        let license = SettingItem::new(
            tr("许可证"),
            SettingField::render(|_, _, _| {
                Button::new("open-license")
                    .secondary()
                    .small()
                    .icon(Icon::new(IconName::ExternalLink))
                    .label(tr("打开"))
                    .on_click(|_, window, cx| {
                        let url = format!("{}/blob/main/LICENSE", update::repo_url());
                        let result = fr_ui::shell::open_url(&url);
                        fr_ui::shell::report(result, window, cx);
                    })
            }),
        )
        .description(format!(
            "Copyright © 2026 Finn\n{}",
            tr("按 GNU GPL 3.0 或更高版本发布，可自由使用、修改和再分发，不提供任何担保。")
        ));
        // 把服务器目录映射到本机用的是 WinFsp：不随 Kuai 分发，用的时候才装。照它的许可写明出处
        let winfsp = SettingItem::new(
            tr("目录映射"),
            SettingField::render(|_, _, _| {
                Button::new("open-winfsp")
                    .secondary()
                    .small()
                    .icon(Icon::new(IconName::ExternalLink))
                    .label(tr("打开"))
                    .on_click(|_, window, cx| {
                        let result = fr_ui::shell::open_url(fr_mount::WINFSP_URL);
                        fr_ui::shell::report(result, window, cx);
                    })
            }),
        )
        .description(format!(
            "{}\n{}",
            tr("映射主机目录须单独安装 WinFsp。"),
            fr_mount::WINFSP_NOTICE
        ));
        // 诊断信息：版本、系统、各主机的连接情况、最近的错误，复制前可以先看
        let diagnose = {
            let app = self.app.clone();
            SettingItem::new(
                tr("诊断信息"),
                SettingField::render(move |_, _, _| {
                    let app = app.clone();
                    Button::new("copy-diagnose")
                        .secondary()
                        .small()
                        .label(tr("复制诊断信息…"))
                        .on_click(move |_, window, cx| {
                            fr_ui::diagnose::Summary::open(app.clone(), window, cx)
                        })
                }),
            )
            .description(tr(
                "含版本、系统、各主机上次连接结果和近期错误。可预览，不含密码、口令和令牌。",
            ))
        };
        let file = fr_ui::settings::file();
        let folder = file.parent().map(|dir| dir.to_string_lossy().to_string());
        let path: SharedString = file.to_string_lossy().to_string().into();
        let file = SettingItem::new(
            tr("设置文件"),
            SettingField::render(move |_, _, _| {
                let folder = folder.clone();
                Button::new("open-settings-folder")
                    .secondary()
                    .small()
                    .label(tr("打开文件夹"))
                    .on_click(move |_, window, cx| {
                        if let Some(folder) = &folder {
                            let result = fr_ui::shell::open_folder(folder);
                            fr_ui::shell::report(result, window, cx);
                        }
                    })
            }),
        )
        .description(path);
        SettingPage::new(tr("关于"), IconName::Info)
            .group(SettingGroup::new().plain().item(version))
            .group(
                SettingGroup::new()
                    .title(tr("更新"))
                    .item(check_updates)
                    .item(channel)
                    .item(changelog),
            )
            .group(
                SettingGroup::new()
                    .title(tr("支持"))
                    .item(issues)
                    .item(diagnose)
                    .item(file),
            )
            .group(
                SettingGroup::new()
                    .title(tr("关于"))
                    .item(source)
                    // WinFsp 只有 Windows 上用；Linux 上映射用系统的 fuse3，不随 Kuai 分发
                    .items(cfg!(windows).then_some(winfsp))
                    .item(license),
            )
    }

    /// 左栏的一页。
    fn page(&self, page: Page, cx: &App) -> SettingPage {
        match page {
            Page::General => self.general(),
            Page::Look => self.appearance(cx),
            Page::Terminal => self.terminal(cx),
            Page::Alerts => self.alerts(),
            Page::Chat => self.chat(cx),
            Page::Power => self.power(cx),
            // 不照这边的画法画，见 [`Self::render`]
            Page::Shared(_) => SettingPage::new("", IconName::Settings2),
            Page::Keys => match &self.keys {
                Some(keys) => self.shortcuts(keys.clone()),
                None => SettingPage::new(tr("快捷键"), IconName::Keyboard),
            },
            Page::Phones => match &self.phones {
                Some(phones) => self.phones(phones.clone()),
                None => SettingPage::new(tr("手机"), IconName::Smartphone),
            },
            Page::About => self.about(),
        }
    }

    /// 搜到的各项：共用的在上，这台主机自己的在它的名字下面。
    fn render_found(
        &self,
        found: Vec<Found>,
        groups: &[Vec<SideRow>],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let look = fr_ui::lay::Look::of(cx);
        if found.is_empty() {
            let none = div()
                .px(px(side_row::ROW_LEFT))
                .pt(px(6.))
                .text_size(fr_ui::ui::text_px(13.))
                .text_color(look.muted)
                .child(tr("没有匹配的设置"));
            return vec![none.into_any_element()];
        }
        let own = self.manager.read(cx).own_rows(cx);
        let host = self.manager.read(cx).host_key(cx);
        let name = self.app.read(cx).machine_name(&host);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut headed = false;
        for (ix, one) in found.into_iter().enumerate() {
            let icon = match Place::of(one.page) {
                Some(Place::Here(page)) => (groups.iter().flatten())
                    .find(|row| row.page == page)
                    .map(|row| row.icon),
                Some(Place::Host(section)) => (own.iter())
                    .find(|(one, ..)| *one == section)
                    .map(|(_, icon, _)| *icon),
                None => None,
            };
            if one.host && !headed {
                headed = true;
                let title = div()
                    .px(px(side_row::ROW_LEFT))
                    .pt(px(if ix > 0 { 14. } else { 4. }))
                    .pb(px(4.))
                    .child(
                        fr_ui::ui::clipped("settings-found-host", name.clone())
                            .text_size(fr_ui::ui::text_px(12.))
                            .text_color(look.muted),
                    );
                rows.push(title.into_any_element());
            }
            let on = (self.picked.as_ref())
                .is_some_and(|(page, name)| *page == one.page && *name == one.name);
            let id = SharedString::from(format!("settings-found-{}-{}", one.page, one.name));
            let at =
                (!one.at.is_empty()).then(|| side_row::nav_note(one.at, look.muted).mr(px(6.)));
            rows.push(
                side_row::nav_row_at(
                    id,
                    icon.unwrap_or(IconName::Settings2),
                    one.name.clone(),
                    on,
                    cx,
                )
                .test_support()
                .aria_label(match one.at {
                    "" => one.name.clone(),
                    at => format!("{} {at}", one.name),
                })
                .children(at)
                .on_click(cx.listener(move |this, _, _, cx| this.open_found(&one, cx)))
                .into_any_element(),
            );
        }
        rows
    }

    /// 左栏：几台主机共用、搜索框，下面各页分几组；搜索时列搜到的各项。
    fn render_side(
        &self,
        query: &Entity<InputState>,
        groups: Vec<Vec<SideRow>>,
        shown: Page,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let found = self.found(cx);
        let found = found.map(|found| self.render_found(found, &groups, cx));
        let width = fr_ui::side_split::sidebar_open(
            &self.app.read(cx).settings.layout,
            f32::from(window.viewport_size().width),
        );
        let panel = cx.theme().sidebar;
        let look = fr_ui::lay::Look::of(cx);
        let listing = found.is_none();
        let mut rows: Vec<AnyElement> = found.unwrap_or_default();
        for (at, group) in groups
            .into_iter()
            .filter(|group| listing && !group.is_empty())
            .enumerate()
        {
            if at > 0 {
                rows.push(div().h(px(12.)).flex_none().into_any_element());
            }
            for row in group {
                let page = row.page;
                let id = SharedString::from(format!("settings-page-{}", row.title));
                let need = (!row.need.is_empty()).then(|| {
                    let tip = SharedString::from(row.need);
                    div()
                        .id(SharedString::from(format!("settings-need-{}", row.title)))
                        .test_support()
                        .aria_label(tip.clone())
                        .flex_none()
                        .mr(px(8.))
                        .size(px(7.))
                        .rounded_full()
                        .bg(fr_ui::ui::tones(cx).wait_dot)
                        .tooltip(move |window, cx| fr_ui::ui::tip(tip.clone(), window, cx))
                });
                let count =
                    (row.count).map(|n| side_row::nav_note(n.to_string(), look.muted).mr(px(6.)));
                let warn = (!row.warn.is_empty())
                    .then(|| side_row::nav_note(row.warn, look.warning).mr(px(6.)));
                rows.push(
                    side_row::nav_row_at(id, row.icon, row.title.clone(), page == shown, cx)
                        .test_support()
                        .aria_label(row.title)
                        .children(need)
                        .children(count)
                        .children(warn)
                        .on_click(cx.listener(move |this, _, _, cx| this.go(page, cx)))
                        .into_any_element(),
                );
            }
        }
        // 不止一台主机才写几台共用，点了去「主机」
        let hosts = fr_ui::sync::hosts(&self.app, &self.manager.read(cx).host_key(cx), cx);
        let scope = (hosts > 1).then(|| {
            div()
                .id("settings-scope")
                .test_support()
                .flex_none()
                .pl(px(side_row::PAD_LEFT + 8.))
                .pr(px(side_row::PAD_RIGHT))
                .pt(px(10.))
                .cursor_pointer()
                .text_size(fr_ui::ui::text_px(12.))
                .text_color(look.muted)
                .hover(|el| el.text_color(look.fg))
                .child(tf!("{n} 台主机共用", n = hosts))
                .on_click(cx.listener(|this, _, _, cx| this.go(Page::Shared(Section::Hosts), cx)))
        });
        v_flex()
            .w(px(width))
            .flex_none()
            .relative()
            .h_full()
            .bg(panel)
            .children(scope)
            .child(
                div()
                    .flex_none()
                    .pl(px(side_row::PAD_LEFT))
                    .pr(px(side_row::PAD_RIGHT))
                    .pt(px(8.))
                    .pb(px(8.))
                    .child(fr_ui::ui::search_field(query, cx)),
            )
            .child(
                v_flex()
                    .id("settings-pages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pl(px(side_row::PAD_LEFT))
                    .pr(px(side_row::PAD_RIGHT))
                    .pb(px(10.))
                    .children(rows),
            )
            .child(fr_ui::side_split::handle("settings-side-split", &self.app))
            .into_any_element()
    }
}

/// 外部工具选的是「自定义命令」。
fn custom_tool(
    app: &Entity<AppState>,
    tool: fn(&fr_ui::settings::Settings) -> &String,
) -> impl Fn(&App) -> bool + 'static {
    let app = app.clone();
    move |cx| tool(&app.read(cx).settings) == fr_ui::ext_tools::CUSTOM
}

/// 自动获取的一档叫什么。
fn auto_fetch_label(minutes: u32) -> SharedString {
    fr_core::fetch_state::auto_fetch_label(minutes).into()
}

/// 字体下拉里的一项。
struct FontOption {
    /// 存进设置的值（字体名；「跟随系统」是空的）
    value: SharedString,
    label: SharedString,
    /// 这一项用哪个字体显示：字体名就用它自己，一眼看得出长什么样
    family: Option<SharedString>,
}

impl FontOption {
    fn font(name: SharedString) -> Self {
        Self {
            value: name.clone(),
            label: name.clone(),
            family: Some(name),
        }
    }
}

/// 设置里界面（`chat` 为假）或对话视图的字体；空的是默认。
fn text_font_of(settings: &fr_ui::settings::Settings, chat: bool) -> &str {
    match chat {
        true => &settings.chat_font,
        false => &settings.ui_font,
    }
}

/// 外观页的「字体」：界面的第一项是默认（见 [`fr_ui::fonts::apply`]），对话视图的是跟随界面。
/// 选的字体里没有中文时下面说一句：中文照旧由系统字体显示，不然看上去像换了没生效。
fn text_font(app: &Entity<AppState>, chat: bool, cx: &App) -> SettingItem {
    let chosen = text_font_of(&app.read(cx).settings, chat);
    // 没选字体时不查（第一次挑系统字体要几十到几百毫秒）；没装的字体不说
    let latin_only = !chosen.is_empty() && {
        let choices = fr_term::terminal::font_choices(cx);
        let has = |list: &[SharedString]| list.iter().any(|name| name.as_ref() == chosen);
        has(&choices.text) && !has(&choices.cjk)
    };
    let (read, write) = (app.clone(), app.clone());
    let (dirty, reset) = (app.clone(), app.clone());
    let store = move |name: String, s: &mut fr_ui::settings::Settings| match chat {
        true => s.chat_font = name,
        false => s.ui_font = name,
    };
    let item = SettingItem::new(
        tr("字体"),
        SettingField::render(move |options, _, cx| {
            let current: SharedString = text_font_of(&read.read(cx).settings, chat)
                .to_string()
                .into();
            let mut fonts = vec![FontOption {
                value: SharedString::default(),
                label: match chat {
                    true => tr("跟随界面"),
                    false => tr("默认"),
                }
                .into(),
                family: None,
            }];
            fonts.extend(
                fr_term::terminal::font_choices(cx)
                    .text
                    .iter()
                    .map(|name| FontOption::font(name.clone())),
            );
            // 设置里写着的字体这台电脑上没装：照样列出来，不然下拉里没有选中的那一项
            if !fonts.iter().any(|font| font.value == current) {
                fonts.insert(1, FontOption::font(current.clone()));
            }
            let write = write.clone();
            font_dropdown(
                match chat {
                    true => "chat-font",
                    false => "ui-font",
                },
                current,
                fonts,
                options.size(),
                move |name, cx| {
                    write.update(cx, |app, cx| {
                        app.update_settings(cx, |s| store(name.to_string(), s))
                    })
                },
                cx,
            )
        })
        .on_reset(
            move |cx| !text_font_of(&dirty.read(cx).settings, chat).is_empty(),
            move |_, cx| {
                reset.update(cx, |app, cx| {
                    app.update_settings(cx, |s| store(String::new(), s))
                })
            },
        ),
    );
    match latin_only {
        true => item.description(tr("此字体不含中文，中文仍用系统字体显示。")),
        false => item,
    }
}

/// 外观页界面的「字号」。
fn ui_size(app: &Entity<AppState>) -> SettingItem {
    use fr_ui::settings::{UI_SIZE, UI_SIZES};
    let (get, set) = (app.clone(), app.clone());
    SettingItem::new(
        tr("字号"),
        SettingField::dropdown(
            UI_SIZES
                .map(|size| (size.to_string().into(), format!("{size} px").into()))
                .collect(),
            move |cx| get.read(cx).settings.ui_font_size.to_string().into(),
            move |value: SharedString, cx| {
                let size = value.parse().unwrap_or(UI_SIZE);
                set.update(cx, |app, cx| {
                    app.update_settings(cx, |s| s.ui_font_size = size)
                });
            },
        )
        .default_value(SharedString::from(UI_SIZE.to_string())),
    )
}

/// 外观页对话视图的「字号」：第一项是跟随界面（界面字号按比例换算）。
fn chat_size(app: &Entity<AppState>) -> SettingItem {
    let (get, set) = (app.clone(), app.clone());
    let mut options: Vec<(SharedString, SharedString)> =
        vec![(SharedString::default(), tr("跟随界面").into())];
    options.extend(
        fr_ui::settings::CHAT_SIZES
            .map(|size| (size.to_string().into(), format!("{size} px").into())),
    );
    SettingItem::new(
        tr("字号"),
        SettingField::dropdown(
            options,
            move |cx| {
                let size = get.read(cx).settings.chat_font_size;
                size.map(|size| size.to_string()).unwrap_or_default().into()
            },
            move |value: SharedString, cx| {
                let size = value.parse().ok();
                set.update(cx, |app, cx| {
                    app.update_settings(cx, |s| s.chat_font_size = size)
                });
            },
        )
        .default_value(SharedString::default()),
    )
}

/// 对话视图底下的预览：一句话、一段回答，按现在的字体和字号画。
fn font_preview() -> SettingItem {
    SettingItem::render(|_, _, cx| {
        let bubble = fr_ui::ui::tones(cx).bubble;
        // 衬页面的底色：气泡和卡片是同一档灰，直接放在卡片上看不出来
        let body = v_flex()
            .w_full()
            .px(px(16.))
            .py(px(12.))
            .rounded(px(12.))
            .bg(cx.theme().background)
            .gap(px(10.))
            .when_some(fr_ui::fonts::chat_family(), |text, family| {
                text.font_family(family)
            })
            .text_size(fr_ui::fonts::chat_px(fr_ui::fonts::CHAT_BODY))
            .line_height(relative(1.65))
            .child(
                h_flex().justify_end().child(
                    div()
                        .px(px(14.))
                        .py(px(7.))
                        .rounded(px(17.))
                        .bg(bubble)
                        .child(tr("运行测试，修复发现的问题。")),
                ),
            )
            .child(
                div()
                    .whitespace_normal()
                    .child(tr("已修复 3 处问题，测试全部通过。")),
            );
        prefs::free(body)
    })
}

/// 选字体的下拉：和别的下拉一个样子，只是每一项用它自己的字体显示。
fn font_dropdown(
    id: &'static str,
    current: SharedString,
    fonts: Vec<FontOption>,
    size: ControlSize,
    pick: impl Fn(SharedString, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let in_own_face = |label: SharedString, family: Option<SharedString>| {
        div()
            .when_some(family, |text, family| text.font_family(family))
            .child(label)
    };
    let shown = fonts.iter().find(|font| font.value == current);
    let (label, family) = shown.map_or((current.clone(), None), |font| {
        (font.label.clone(), font.family.clone())
    });
    let pick = std::rc::Rc::new(pick);
    fr_ui::ui::field_button(Button::new(id), cx)
        .child(in_own_face(label, family))
        .dropdown_caret(true)
        .with_size(size)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let menu = fonts.iter().fold(menu, |menu, font| {
                let (label, family) = (font.label.clone(), font.family.clone());
                let (value, pick) = (font.value.clone(), pick.clone());
                menu.item(
                    PopupMenuItem::element(move |_, _| in_own_face(label.clone(), family.clone()))
                        .checked(font.value == current)
                        .on_click(move |_, _, cx| pick(value.clone(), cx)),
                )
            });
            fr_ui::ui::long_menu(menu, fonts.len(), 320.)
        })
        .into_any_element()
}

/// 12345 → 12,345。
fn group_digits(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn theme_key(choice: ThemeChoice) -> &'static str {
    match choice {
        ThemeChoice::System => "system",
        ThemeChoice::Light => "light",
        ThemeChoice::Dark => "dark",
    }
}

/// 所有配色的小样：底色、面板、正文、次要文字、主色各一块，下面是名字。点一个就换成它（深色的配色同时把
/// 界面切到深色，浅色的切到浅色）；正在用的那个描一圈。
fn swatches(app: &Entity<AppState>, active: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (border, primary, act, muted) = (
        theme.border,
        theme.primary,
        theme.link,
        theme.muted_foreground,
    );
    let color = |hex: &str| gpui_kit::component::try_parse_color(hex).unwrap_or_default();
    let line = |wide: f32, color: Hsla| div().w(px(wide)).h(px(4.)).rounded_full().bg(color);
    let cards = PALETTES.iter().map(|p| {
        let app = app.clone();
        let on = p.id == active;
        v_flex()
            .id(p.id)
            .flex_1()
            .flex_basis(px(132.))
            .max_w(px(200.))
            .gap(px(6.))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                app.update(cx, |app, cx| {
                    app.update_settings(cx, |s| {
                        if p.dark {
                            s.dark_theme = p.id.to_string();
                            s.theme = ThemeChoice::Dark;
                        } else {
                            s.light_theme = p.id.to_string();
                            s.theme = ThemeChoice::Light;
                        }
                    })
                });
            })
            .child(
                h_flex()
                    .h(px(46.))
                    .rounded(px(9.))
                    .overflow_hidden()
                    .bg(color(p.bg))
                    .border_2()
                    .border_color(if on { primary } else { border })
                    .when(!on, |card| card.hover(|s| s.border_color(muted)))
                    .child(div().w(px(32.)).h_full().bg(color(p.panel)))
                    .child(
                        h_flex()
                            .flex_1()
                            .px(px(10.))
                            .gap(px(6.))
                            .child(line(22., color(p.fg)))
                            .child(line(14., color(p.muted)))
                            .child(div().flex_1())
                            .child(div().size(px(14.)).rounded(px(4.)).bg(color(p.accent))),
                    ),
            )
            .child(
                h_flex()
                    .px(px(2.))
                    .gap(px(4.))
                    .text_size(fr_ui::ui::text_px(12.5))
                    .child(fr_ui::ui::clipped("palette-name", p.label()).flex_1())
                    .when(on, |row| {
                        row.child(fr_ui::ui::icon_small(IconName::Check).text_color(act))
                    }),
            )
    });
    prefs::free(
        h_flex()
            .flex_wrap()
            .gap_x(px(10.))
            .gap_y(px(12.))
            .children(cards),
    )
    .into_any_element()
}

/// 设置页里出了错（比如写注册表失败）：在主窗口上弹通知。
fn report(text: String, cx: &mut App) {
    crate::with_main_window(cx, move |window, cx| {
        window.push_notification(fr_ui::failure::from_text(&text), cx);
    });
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        if self.keys.is_none() {
            let app = self.app.clone();
            self.keys = Some(cx.new(|cx| crate::keys_page::KeysPage::new(app, window, cx)));
        }
        if self.zone.is_none() {
            let app = self.app.clone();
            self.zone = Some(cx.new(|cx| crate::zone_pick::ZonePick::new(app, window, cx)));
        }
        if self.phones.is_none() {
            let app = self.app.clone();
            self.phones = Some(cx.new(|cx| crate::phones::PhonesPage::new(app, cx)));
        }
        let query = self
            .query
            .get_or_insert_with(|| {
                let state = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索设置")));
                let heard = cx.subscribe(&state, |this, _, event: &InputEvent, cx| match event {
                    InputEvent::Change => {
                        this.picked = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        let first = this.found(cx).and_then(|found| found.into_iter().next());
                        if let Some(one) = first {
                            this.open_found(&one, cx);
                        }
                    }
                    _ => {}
                });
                (state, heard)
            })
            .0
            .clone();
        let shared = (self.manager).update(cx, |manager, cx| manager.shared_rows(cx));
        let mut shown = None;
        let mut groups: Vec<Vec<SideRow>> = Vec::new();
        for group in Page::GROUPS {
            let mut rows = Vec::new();
            for page in group.iter().copied() {
                if let Page::Shared(section) = page {
                    let Some(row) = shared.iter().find(|row| row.section == section) else {
                        continue;
                    };
                    rows.push(SideRow {
                        page,
                        icon: row.icon,
                        title: row.label.into(),
                        count: row.count,
                        need: row.need.clone(),
                        warn: row.warn.clone(),
                    });
                    continue;
                }
                let one = self.page(page, cx);
                rows.push(SideRow {
                    page,
                    icon: one.icon,
                    title: one.title.clone(),
                    count: None,
                    need: String::new(),
                    warn: String::new(),
                });
                if page == self.page {
                    shown = Some(one);
                }
            }
            groups.push(rows);
        }
        // 正看着的那一页主机不认得（换了主机、断线了）：先看头一页，认得了再回来
        let mut at = self.page;
        if !(groups.iter().flatten()).any(|row| row.page == at) {
            at = Page::General;
            shown = Some(self.page(at, cx));
        }
        let side = self.render_side(&query, groups, at, window, cx);
        let content = match (at, shown) {
            (Page::Shared(section), _) => {
                (self.manager).update(cx, |manager, cx| manager.render_shared(section, window, cx))
            }
            (_, Some(page)) => page.draw(window, cx),
            (_, None) => div().into_any_element(),
        };
        h_flex()
            .size_full()
            .items_stretch()
            .bg(bg)
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<fr_ui::side_split::DragSide>, window, cx| {
                    fr_ui::side_split::drag(&this.app, event, window, cx)
                },
            ))
            .child(side)
            .child(div().flex_1().min_w_0().h_full().child(content))
    }
}

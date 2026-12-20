//! 设置页：常规（语言、开机自启、退出前确认）、外观（深色浅色、配色、界面和对话视图的字体字号）、
//! 终端（新建终端的预设、字体、光标、滚动和复制）、快捷键（见 `keys_page.rs`）、关于（版本、检查更新、
//! 源代码）。
//!
//! 每一项改了马上生效、马上存盘，没有「确定」「应用」。这里只改 [`AppState`] 里的设置；
//! 换主题、换语言这些要动窗口的事，由主窗口（`workspace.rs`）看到设置变了再去做。
//! 开机自启不存在设置文件里，直接读写注册表（见 `autostart.rs`）。

use fr_core::i18n::{Language, tr};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::palette::PALETTES;
use fr_ui::settings::{
    AUTO_FETCH_CHOICES, COMPACT_CHOICES, RightClick, TerminalCursor, TerminalSettings, ThemeChoice,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::{
    NumberFieldOptions, SelectIndex, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Selectable as _, Sizable as _, Size as ControlSize, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::update::{self, Updater};

pub struct SettingsPage {
    app: Entity<AppState>,
    updater: Entity<Updater>,
    /// 换一个数，设置页就从头画（选中的页、滚到哪都重来），从 [`Self::start_page`] 那一页开始：
    /// 别处要打开设置的某一页时用（界面库的设置页只认第一次画时给的页）
    generation: usize,
    start_page: usize,
    /// 快捷键那一页：第一次画的时候建（里面的搜索框要窗口）
    keys: Option<Entity<crate::keys_page::KeysPage>>,
    /// 手机那一页：第一次画的时候建
    phones: Option<Entity<crate::phones::PhonesPage>>,
    _observe: [Subscription; 2],
}

/// 各主机用的是哪种托管平台（打开提交、分支、合并请求的网页时按它拼地址）：一行一个主机，
/// 可以换一种、可以删掉。
fn hosting_table(app: &Entity<AppState>, cx: &mut App) -> AnyElement {
    use fr_core::hosting::Flavor;
    let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
    let hosts: Vec<(String, Flavor)> = app
        .read(cx)
        .settings
        .hosting
        .iter()
        .map(|(host, flavor)| (host.clone(), *flavor))
        .collect();
    let rows = hosts.into_iter().enumerate().map(|(ix, (host, flavor))| {
        let (pick_app, pick_host) = (app.clone(), host.clone());
        let (drop_app, drop_host) = (app.clone(), host.clone());
        h_flex()
            .gap_2()
            .py_1()
            .when(ix > 0, |row| row.border_t_1().border_color(border))
            .child(
                fr_ui::ui::clipped(("hosting-host", ix), host.clone())
                    .flex_1()
                    .text_sm(),
            )
            // 不加悬停提示：提示出现在按钮下面，会盖住弹出的菜单
            .child(
                Button::new(("hosting-flavor", ix))
                    .small()
                    .outline()
                    .label(flavor.label())
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for choice in Flavor::ALL {
                            let (app, host) = (pick_app.clone(), pick_host.clone());
                            menu = menu.item(
                                PopupMenuItem::new(choice.label())
                                    .checked(choice == flavor)
                                    .on_click(move |_, _, cx| {
                                        let host = host.clone();
                                        app.update(cx, |app, cx| {
                                            app.update_settings(cx, |s| {
                                                s.hosting.insert(host, choice);
                                            })
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .child(
                Button::new(("hosting-forget", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Trash)
                    .tooltip(tr("删除：下次使用此主机时再询问"))
                    .on_click(move |_, _, cx| {
                        let host = drop_host.clone();
                        drop_app.update(cx, |app, cx| {
                            app.update_settings(cx, |s| {
                                s.hosting.remove(&host);
                            })
                        });
                    }),
            )
    });
    v_flex()
        .w_full()
        .gap_1()
        .child(div().text_sm().child(tr("托管平台")))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(tr("用于打开提交、分支和合并请求创建页，按主机区分。")),
        )
        .children(rows)
        .into_any_element()
}

impl SettingsPage {
    pub fn new(app: Entity<AppState>, updater: Entity<Updater>, cx: &mut Context<Self>) -> Self {
        let observe = [
            cx.observe(&app, |_, _, cx| cx.notify()),
            // 检查、下载的进度变了，关于页跟着画
            cx.observe(&updater, |_, _, cx| cx.notify()),
        ];
        Self {
            app,
            updater,
            generation: 0,
            start_page: 0,
            keys: None,
            phones: None,
            _observe: observe,
        }
    }

    /// 打开时显示第几页（顺序见 [`Self::render`]：常规、外观、终端、快捷键、手机、关于）。
    pub fn show_at(&mut self, page: usize, cx: &mut Context<Self>) {
        self.generation += 1;
        self.start_page = page;
        cx.notify();
    }

    /// 快捷键：上面键盘图、下面分组列出，整页由 [`crate::keys_page::KeysPage`] 画。
    fn shortcuts(&self, keys: Entity<crate::keys_page::KeysPage>) -> SettingPage {
        SettingPage::new(tr("快捷键"))
            .icon(Icon::new(IconName::Keyboard))
            .resettable(false)
            .description(tr(
                "终端有焦点时，Kuai 只处理终端快捷键，其余按键交给终端程序。",
            ))
            .group(
                SettingGroup::new()
                    .variant(GroupBoxVariant::Normal)
                    .item(SettingItem::render(move |_, _, _| keys.clone())),
            )
    }

    /// 手机：已添加的手机、跳板机、添加手机，整页由 [`crate::phones::PhonesPage`] 画。
    fn phones(&self, phones: Entity<crate::phones::PhonesPage>) -> SettingPage {
        SettingPage::new(tr("手机"))
            .icon(Icon::new(IconName::Smartphone))
            .resettable(false)
            .group(
                SettingGroup::new()
                    .variant(GroupBoxVariant::Normal)
                    .item(SettingItem::render(move |_, _, _| phones.clone())),
            )
    }

    fn general(&self, cx: &App) -> SettingPage {
        let app = self.app.clone();
        let language = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("界面语言"),
                SettingField::dropdown(
                    Language::ALL
                        .iter()
                        .map(|l| (language_key(*l).into(), l.label().into()))
                        .collect(),
                    move |cx| language_key(get.read(cx).settings.language).into(),
                    move |value: SharedString, cx| {
                        let language = Language::ALL
                            .into_iter()
                            .find(|l| language_key(*l) == value.as_ref())
                            .unwrap_or_default();
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.language = language)
                        });
                    },
                ),
            )
            .description(tr("立即生效，已显示的通知不受影响。"))
        };
        let autostart = SettingItem::new(
            tr("登录时自动启动"),
            SettingField::switch(
                |_| fr_ui::autostart::enabled(),
                |on, cx| {
                    if let Err(err) = fr_ui::autostart::set(on) {
                        report(format!("{err:#}"), cx);
                    }
                    cx.refresh_windows();
                },
            ),
        )
        .description(tr("启动时最小化窗口。"));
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
        let auto_resume = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("用量重置后自动继续"),
                SettingField::switch(
                    move |cx| get.read(cx).settings.auto_resume,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.auto_resume = on)
                        })
                    },
                ),
            )
            .description(tr(
                "Claude Code、Codex 的用量到上限时，重置后由主机自动发送「继续」。改动随下一条消息生效，已排定的请在对话中取消。",
            ))
        };
        let compact_at = {
            let (get, set) = (app.clone(), app.clone());
            let mut choices: Vec<(SharedString, SharedString)> =
                vec![("0".into(), tr("跟随各程序的设置").into())];
            choices.extend(COMPACT_CHOICES.iter().map(|at| {
                (
                    at.to_string().into(),
                    fr_core::agent_view::tokens_label(*at).into(),
                )
            }));
            SettingItem::new(
                tr("自动压缩阈值"),
                SettingField::dropdown(
                    choices,
                    move |cx| get.read(cx).settings.compact_at.to_string().into(),
                    move |value: SharedString, cx| {
                        let at = value.parse().unwrap_or(0);
                        set.update(cx, |app, cx| app.update_settings(cx, |s| s.compact_at = at));
                    },
                ),
            )
            .description(tr(
                "用于 Claude Code、Codex、OpenCode 对话，终端中的不受影响。",
            ))
        };
        let chat_idle = {
            use fr_core::agent::Idle;
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("恢复闲置的长对话时"),
                SettingField::dropdown(
                    vec![
                        ("ask".into(), tr("每次询问").into()),
                        ("compact".into(), tr("压缩后继续").into()),
                        ("keep".into(), tr("保留全部").into()),
                    ],
                    move |cx| match get.read(cx).settings.chat_idle {
                        Idle::Compact => "compact".into(),
                        Idle::Keep => "keep".into(),
                        Idle::Ask | Idle::Other => "ask".into(),
                    },
                    move |value: SharedString, cx| {
                        let idle = match value.as_ref() {
                            "compact" => Idle::Compact,
                            "keep" => Idle::Keep,
                            _ => Idle::Ask,
                        };
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.chat_idle = idle)
                        });
                    },
                ),
            )
            .description(tr("用于 Claude Code、Codex、OpenCode 对话。"))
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
        SettingPage::new(tr("常规"))
            .icon(Icon::new(IconName::Settings2))
            .default_open(true)
            .group(SettingGroup::new().title(tr("语言")).item(language))
            .group(
                SettingGroup::new()
                    .title(tr("启动和关闭"))
                    .item(autostart)
                    .item(confirm_quit),
            )
            .group(
                SettingGroup::new()
                    .title(tr("对话"))
                    .item(auto_resume)
                    .item(compact_at)
                    .item(chat_idle),
            )
            .group(
                SettingGroup::new()
                    .title(tr("代码"))
                    .item(code_size)
                    .item(tab_width),
            )
            .group({
                let group = SettingGroup::new()
                    .title("Git")
                    .item(auto_fetch)
                    .item(changes_view)
                    .item(confirm_discard)
                    .item(stash);
                // 记过是哪种托管平台的主机：可以改、可以忘掉（下次用到再问）
                match self.app.read(cx).settings.hosting.is_empty() {
                    true => group,
                    false => {
                        let app = self.app.clone();
                        group.item(SettingItem::render(move |_, _, cx| hosting_table(&app, cx)))
                    }
                }
            })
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
    fn terminal(&self) -> SettingPage {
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

        let preview = SettingItem::render(|_, _, cx| {
            let muted = cx.theme().muted_foreground;
            v_flex()
                .w_full()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("预览。改动立即作用于所有已打开的终端。")),
                )
                .child(fr_term::terminal::preview(cx))
        });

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
                SettingField::render(move |options, _, cx| {
                    let current = read.read(cx).settings.terminal.cursor;
                    ButtonGroup::new("terminal-cursor")
                        .outline()
                        .with_size(options.size())
                        .children(TerminalCursor::ALL.into_iter().map(|choice| {
                            let write = write.clone();
                            Button::new(choice.label())
                                .label(choice.label())
                                .selected(choice == current)
                                .on_click(move |_, _, cx| {
                                    write.update(cx, |app, cx| {
                                        app.update_settings(cx, |s| s.terminal.cursor = choice)
                                    })
                                })
                        }))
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
                fr_ui::shell::local_shells()
                    .into_iter()
                    .map(|shell| (shell.id.into(), shell.label.into())),
            );
            SettingItem::new(
                tr("本机仓库的终端"),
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
            .description(tr("仅对新终端生效。远程主机上的仓库使用其登录 shell。"))
        };
        let notify = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("终端待查看时提醒"),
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
                "未显示且尚未查看的 AI 终端静默超时后提醒。Kuai 不在前台时，任务栏按钮闪烁。",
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
        let away = {
            let (get, set) = (app.clone(), app.clone());
            SettingItem::new(
                tr("标出离开期间有新输出的终端"),
                SettingField::switch(
                    move |cx| get.read(cx).settings.term_alerts.away,
                    move |on, cx| {
                        set.update(cx, |app, cx| {
                            app.update_settings(cx, |s| s.term_alerts.away = on)
                        })
                    },
                )
                .default_value(defaults_alerts.away),
            )
            .description(tr(
                "重开 Kuai 或重连主机后，在会话页标记有新输出的 AI 终端，并发送一条汇总提醒。",
            ))
        };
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
                .default_value(SessionShow::default().key()),
            )
            .description(tr("终端中的 AI 程序关联了对话时生效，可在会话顶栏切换。"))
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
                .default_value(defaults_alerts.last_line),
            )
            .description(tr("在会话页的终端名称下显示。同屏显示的终端将减少。"))
        };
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
            .description(match cfg!(windows) {
                true => tr("Kuai 不在前台时发送。点击通知前往终端。须开启「终端待查看时提醒」。"),
                false => tr("Kuai 不在前台时发送。点击通知前往终端。须开启「终端待查看时提醒」。"),
            })
        };
        SettingPage::new(tr("终端"))
            .icon(Icon::new(IconName::SquareTerminal))
            .default_open(true)
            .group(fr_ui::presets::settings_group())
            .group(SettingGroup::new().item(preview))
            .group(
                SettingGroup::new()
                    .title(tr("字体"))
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
            .group(SettingGroup::new().title(tr("本机仓库")).item(shell))
            .group(
                SettingGroup::new()
                    .title(tr("提醒"))
                    .item(notify)
                    .item(notify_system)
                    .items(waits)
                    .item(wait_other)
                    .item(away),
            )
            .group(SettingGroup::new().title(tr("终端列表")).item(last_line))
            .group(SettingGroup::new().title(tr("AI 会话")).item(session_show))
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
                SettingField::scrollable_dropdown(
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
        SettingPage::new(tr("外观"))
            .icon(Icon::new(IconName::Palette))
            .default_open(true)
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
            .group(
                SettingGroup::new()
                    .title(tr("对话视图"))
                    .item(text_font(&app, true, cx))
                    .item(chat_size(&app))
                    .item(font_preview()),
            )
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
            .description(tr("启动时及每 6 小时检查。"))
        };
        let source = SettingItem::new(
            tr("源代码"),
            SettingField::render(|_, _, _| {
                Button::new("open-repo")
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
                    .small()
                    .icon(Icon::new(IconName::ExternalLink))
                    .label(tr("打开"))
                    .on_click(|_, window, cx| {
                        let url = format!("{}/blob/main/CHANGELOG.md", update::repo_url());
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
        SettingPage::new(tr("关于"))
            .icon(Icon::new(IconName::Info))
            .default_open(true)
            .group(
                SettingGroup::new()
                    .title("Kuai")
                    .item(version)
                    .item(check_updates)
                    .item(changelog)
                    .item(issues)
                    .item(source)
                    .item(license)
                    // WinFsp 只有 Windows 上用；Linux 上映射用系统的 fuse3，不随 Kuai 分发
                    .items(cfg!(windows).then_some(winfsp))
                    .item(diagnose)
                    .item(SettingItem::render(move |_, _, cx| {
                        let muted = cx.theme().muted_foreground;
                        let folder = folder.clone();
                        v_flex()
                            .gap_3()
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(div().text_sm().child(tr("设置文件")))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .whitespace_normal()
                                            .child(path.clone()),
                                    ),
                            )
                            .child(
                                h_flex().child(
                                    Button::new("open-settings-folder")
                                        .small()
                                        .label(tr("打开文件夹"))
                                        .on_click(move |_, window, cx| {
                                            if let Some(folder) = &folder {
                                                let result = fr_ui::shell::open_folder(folder);
                                                fr_ui::shell::report(result, window, cx);
                                            }
                                        }),
                                ),
                            )
                    })),
            )
    }
}

/// 自动获取的一档叫什么。
fn auto_fetch_label(minutes: u32) -> SharedString {
    fr_core::fetch_state::auto_fetch_label(minutes).into()
}

fn language_key(language: Language) -> &'static str {
    match language {
        Language::System => "system",
        Language::Chinese => "zh-CN",
        Language::English => "en",
    }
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

/// 外观页底下的预览：界面一行、对话视图一行，按现在的字体和字号画。
fn font_preview() -> SettingItem {
    SettingItem::render(|_, _, cx| {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("终端的字体、字号在「终端」页设置。")),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded(px(fr_ui::ui::RADIUS))
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .text_size(fr_ui::ui::text_px(13.))
                            .text_color(muted)
                            .child(tr("会话 · Git · 文件")),
                    )
                    .child(
                        div()
                            .when_some(fr_ui::fonts::chat_family(), |text, family| {
                                text.font_family(family)
                            })
                            .text_size(fr_ui::fonts::chat_px(fr_ui::fonts::CHAT_BODY))
                            .line_height(relative(1.65))
                            .child(tr("已修复 3 处问题，测试全部通过。")),
                    ),
            )
    })
}

/// 选字体的下拉：和别的下拉一个样子，只是每一项用它自己的字体显示。
fn font_dropdown(
    id: &'static str,
    current: SharedString,
    fonts: Vec<FontOption>,
    size: ControlSize,
    pick: impl Fn(SharedString, &mut App) + 'static,
) -> impl IntoElement {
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
    Button::new(id)
        .child(in_own_face(label, family))
        .dropdown_caret(true)
        .outline()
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
            menu.scrollable(true).max_h(px(320.))
        })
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

/// 所有配色的小样：底色、面板、正文、次要文字、主色各一块，下面是名字。
/// 点一个就换成它（深色的配色同时把界面切到深色，浅色的切到浅色）；正在用的那个描一圈主色。
fn swatches(app: &Entity<AppState>, active: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (border, accent, muted) = (theme.border, theme.primary, theme.muted_foreground);
    let color = |hex: &str| gpui_kit::component::try_parse_color(hex).unwrap_or_default();
    let cards = h_flex()
        .flex_wrap()
        .gap_2()
        .children(PALETTES.iter().map(|p| {
            let app = app.clone();
            let on = p.id == active;
            v_flex()
                .id(p.id)
                .w(px(150.))
                .rounded(px(8.))
                .border_2()
                .border_color(if on { accent } else { border })
                .overflow_hidden()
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
                        .h(px(34.))
                        .bg(color(p.bg))
                        .child(div().w(px(36.)).h_full().bg(color(p.panel)))
                        .child(
                            h_flex()
                                .flex_1()
                                .px_2()
                                .gap_1()
                                .child(div().w(px(26.)).h(px(4.)).rounded_full().bg(color(p.fg)))
                                .child(div().w(px(16.)).h(px(4.)).rounded_full().bg(color(p.muted)))
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .w(px(18.))
                                        .h(px(12.))
                                        .rounded(px(3.))
                                        .bg(color(p.accent)),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_1()
                        .text_xs()
                        .child(fr_ui::ui::clipped("palette-name", p.label()).flex_1())
                        .when(on, |row| {
                            row.child(fr_ui::ui::icon_small(IconName::Check).text_color(accent))
                        }),
                )
        }));
    v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(tr("点击即可切换。")),
        )
        .child(cards)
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
        let app = self.app.clone();
        let keys = self
            .keys
            .get_or_insert_with(|| cx.new(|cx| crate::keys_page::KeysPage::new(app, window, cx)))
            .clone();
        let app = self.app.clone();
        let phones = self
            .phones
            .get_or_insert_with(|| cx.new(|cx| crate::phones::PhonesPage::new(app, cx)))
            .clone();
        div()
            .id(("settings-page", self.generation))
            .size_full()
            .bg(bg)
            .child(
                Settings::new("settings")
                    .with_group_variant(GroupBoxVariant::Outline)
                    // 放得下英文最长的分组名（Scrolling and copying），随界面字号放大
                    .sidebar_width(px(224. * fr_ui::ui::scale(cx)))
                    .default_selected_index(SelectIndex {
                        page_ix: self.start_page,
                        group_ix: None,
                    })
                    .pages([
                        self.general(cx),
                        self.appearance(cx),
                        self.terminal(),
                        self.shortcuts(keys),
                        self.phones(phones),
                        self.about(),
                    ]),
            )
    }
}

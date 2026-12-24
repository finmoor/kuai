// 网页端自己的设置：都存在这个浏览器里。主机上的设置（代理、预设这些）在「管理此主机」里改。
// 照电脑版设置页（fr-app/src/settings_page.rs）：左栏是带搜索的分页树，右边是一页一页的分组。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useState } from "preact/hooks";
import { logout, rename, type Me } from "./api";
import { auto_fetch_choices, auto_fetch_label, core_version } from "./core/fr_web";
import { Icon } from "./icons";
import { lang, langChoice, setLangChoice, t, tf, tk } from "./i18n";
import { leaving } from "./leave";
import { autoFetchMinutes, setAutoFetch } from "./gitFetch";
import { canNotify, notifying, setNotifying } from "./notify";
import { KeysPage } from "./KeysPage";
import { PhonesSection } from "./ManagePhones";
import { can, go, handshake, narrow, route } from "./state";
import { CURSORS, LINE_HEIGHTS, SCROLLBACKS, SIZE, TERM_DEFAULTS, setTermPrefs, termPrefs, type TermCursor } from "./termPrefs";
import { CHAT_SIZES, fontChoices, look, setLook, setTheme, theme, UI_SIZE, UI_SIZES, type Theme } from "./theme";
import { Back } from "./Head";
import { clock, fail, Switch } from "./ui";

/** 浏览器说「可以装成应用」时给的事件：留着，点「安装」时用。 */
interface InstallPrompt extends Event {
  prompt(): Promise<void>;
}

const installer = signal<InstallPrompt | null>(null);
window.addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  installer.value = event as InstallPrompt;
});
window.addEventListener("appinstalled", () => (installer.value = null));

/** 终端字号能选的：9～24（同电脑版） */
const SIZES = Array.from({ length: SIZE.max - SIZE.min + 1 }, (_, at) => SIZE.min + at);

/** 左栏的搜索 */
const query = signal("");

interface Item {
  label: string;
  note?: string;
  control: () => ComponentChildren;
  /** 占满一行、没有名字（外观页的预览） */
  full?: boolean;
}
interface Group {
  title: string;
  items: Item[];
}
interface Page {
  key: string;
  title: string;
  /** 左栏这一页的图标（同电脑版 settings_page.rs） */
  icon: string;
  groups: Group[];
  /** 整页自己画（快捷键、手机）：搜索时不列 */
  custom?: () => ComponentChildren;
}

/** 左栏点了哪一组（这一页里的；点页名时清掉）、收起了哪几页 */
const pickedGroup = signal<string | null>(null);
const shutPages = signal<ReadonlySet<string>>(new Set());

function pages(me: Me): Page[] {
  const shook = handshake();
  const themes: [Theme, string][] = [
    ["system", t("跟随系统")],
    ["light", t("浅色")],
    ["dark", t("深色")],
  ];
  return [
    {
      key: "general",
      icon: "sliders",
      title: t("常规"),
      groups: [
        {
          title: t("语言"),
          items: [
            {
              label: t("界面语言"),
              note: t("立即生效，已显示的通知不受影响。"),
              control: () => (
                <select class="field sm" value={langChoice()} onChange={(event) => setLangChoice(event.currentTarget.value as "system" | "zh-CN" | "en")}>
                  <option value="system">{t("跟随系统")}</option>
                  <option value="zh-CN">中文</option>
                  <option value="en">English</option>
                </select>
              ),
            },
          ],
        },
        {
          title: "Git",
          items: [
            {
              label: t("自动获取"),
              note: t("定时后台获取当前仓库（git fetch --all），需密码时跳过。"),
              control: () => (
                <select class="field sm" value={String(autoFetchMinutes())} onChange={(event) => setAutoFetch(Number(event.currentTarget.value))}>
                  {Array.from(auto_fetch_choices()).map((minutes) => (
                    <option key={minutes} value={String(minutes)}>
                      {auto_fetch_label(minutes)}
                    </option>
                  ))}
                </select>
              ),
            },
          ],
        },
      ],
    },
    {
      key: "appearance",
      icon: "palette",
      title: t("外观"),
      groups: [
        {
          title: t("主题"),
          items: [
            {
              label: t("颜色模式"),
              control: () => (
                <select class="field sm" value={theme.value} onChange={(event) => setTheme(event.currentTarget.value as Theme)}>
                  {themes.map(([id, label]) => (
                    <option key={id} value={id}>
                      {label}
                    </option>
                  ))}
                </select>
              ),
            },
          ],
        },
        {
          title: t("界面"),
          items: [
            { label: t("字体"), control: () => <FontPick value={look.value.uiFont} first={t("默认")} onPick={(uiFont) => setLook({ uiFont })} /> },
            {
              label: t("字号"),
              control: () => (
                <select class="field sm" value={String(look.value.uiSize)} onChange={(event) => setLook({ uiSize: Number(event.currentTarget.value) || UI_SIZE })}>
                  {UI_SIZES.map((size) => (
                    <option key={size} value={String(size)}>{`${size} px`}</option>
                  ))}
                </select>
              ),
            },
          ],
        },
        {
          title: t("对话视图"),
          items: [
            { label: t("字体"), control: () => <FontPick value={look.value.chatFont} first={t("跟随界面")} onPick={(chatFont) => setLook({ chatFont })} /> },
            {
              label: t("字号"),
              control: () => (
                <select class="field sm" value={String(look.value.chatSize)} onChange={(event) => setLook({ chatSize: Number(event.currentTarget.value) })}>
                  <option value="0">{t("跟随界面")}</option>
                  {CHAT_SIZES.map((size) => (
                    <option key={size} value={String(size)}>{`${size} px`}</option>
                  ))}
                </select>
              ),
            },
            { label: "", full: true, control: () => <FontPreview /> },
          ],
        },
      ],
    },
    {
      key: "terminal",
      icon: "term",
      title: t("终端"),
      groups: [
        {
          title: t("字体"),
          items: [
            { label: t("字号"), note: t("终端内：Ctrl+加号或 Ctrl+减号调整，Ctrl+0 恢复默认。"), control: () => <TermSize /> },
            {
              label: t("行高"),
              control: () => (
                <select class="field sm" value={String(termPrefs.value.lineHeight)} onChange={(event) => setTermPrefs({ lineHeight: Number(event.currentTarget.value) })}>
                  {LINE_HEIGHTS.map((one) => (
                    <option key={one} value={String(one)}>
                      {lineHeightLabel(one)}
                    </option>
                  ))}
                </select>
              ),
            },
          ],
        },
        {
          title: t("光标"),
          items: [
            {
              label: t("光标样式"),
              note: t("终端程序可临时更改光标样式。"),
              control: () => (
                <span class="seg">
                  {CURSORS.map((one) => (
                    <button key={one} class={termPrefs.value.cursor === one ? "on" : ""} onClick={() => setTermPrefs({ cursor: one })}>
                      {cursorLabel(one)}
                    </button>
                  ))}
                </span>
              ),
            },
            { label: t("光标闪烁"), control: () => <Switch on={termPrefs.value.blink} onChange={(on) => setTermPrefs({ blink: on })} /> },
          ],
        },
        {
          title: t("滚动和复制"),
          items: [
            {
              label: t("回滚行数"),
              note: t("每个终端保留的输出行数。远程主机重连后可查看最近 2,000 行。"),
              control: () => (
                <select class="field sm" value={String(termPrefs.value.scrollback)} onChange={(event) => setTermPrefs({ scrollback: Number(event.currentTarget.value) })}>
                  {SCROLLBACKS.map((one) => (
                    <option key={one} value={String(one)}>
                      {tf(one === TERM_DEFAULTS.scrollback ? tk("{n} 行（默认）") : tk("{n} 行"), { n: one.toLocaleString("en-US") })}
                    </option>
                  ))}
                </select>
              ),
            },
            { label: t("选中即复制"), control: () => <Switch on={termPrefs.value.copyOnSelect} onChange={(on) => setTermPrefs({ copyOnSelect: on })} /> },
            {
              label: t("右键"),
              control: () => (
                <select class="field sm" value={termPrefs.value.rightClick} onChange={(event) => setTermPrefs({ rightClick: event.currentTarget.value === "menu" ? "menu" : "paste" })}>
                  <option value="paste">{t("有选中时复制，否则粘贴")}</option>
                  <option value="menu">{t("显示菜单")}</option>
                </select>
              ),
            },
            {
              label: t("Ctrl+V 交给程序"),
              note: t("启用后，使用 Ctrl+Shift+V 或 Shift+Insert 粘贴。"),
              control: () => <Switch on={termPrefs.value.ctrlV} onChange={(on) => setTermPrefs({ ctrlV: on })} />,
            },
          ],
        },
        {
          title: t("提醒"),
          items: [
            {
              label: t("会话待查看时发送浏览器通知"),
              note: t("等待确认、提问、出错时通知；此页面在前台时不通知。"),
              control: () => (
                <Switch
                  on={notifying.value}
                  onChange={(on) =>
                    void setNotifying(on).then((done) => {
                      if (!done) fail(canNotify() ? t("浏览器未允许此网站发送通知。") : t("此浏览器不支持通知。"));
                    })
                  }
                />
              ),
            },
            {
              label: t("标出离开期间有新输出的终端"),
              note: t("重新打开页面或重连主机后，在会话页标记有新输出的 AI 终端。"),
              control: () => <Switch on={termPrefs.value.away} onChange={(on) => setTermPrefs({ away: on })} />,
            },
          ],
        },
        {
          title: t("终端列表"),
          items: [
            {
              label: t("显示最后一行输出"),
              note: t("在会话页的终端名称下显示。同屏显示的终端将减少。"),
              control: () => <Switch on={termPrefs.value.lastLine} onChange={(on) => setTermPrefs({ lastLine: on })} />,
            },
          ],
        },
        {
          title: t("AI 会话"),
          items: [
            {
              label: t("AI 会话默认显示"),
              note: t("终端中的 AI 程序关联了对话时生效，可在会话顶栏切换。"),
              control: () => (
                <select class="field sm" value={termPrefs.value.sessionShow} onChange={(event) => setTermPrefs({ sessionShow: event.currentTarget.value === "chat" ? "chat" : "terminal" })}>
                  <option value="terminal">{t("终端")}</option>
                  <option value="chat">{t("对话")}</option>
                </select>
              ),
            },
          ],
        },
      ],
    },
    { key: "keys", icon: "keyboard", title: t("快捷键"), groups: [], custom: () => <KeysPage /> },
    ...(can("pair") ? [{ key: "phones", icon: "phone", title: t("手机"), groups: [], custom: () => <PhonesSection /> }] : []),
    {
      key: "browser",
      icon: "globe",
      title: t("此浏览器"),
      groups: [
        {
          title: t("此浏览器"),
          items: [
            { label: t("名称"), note: t("显示在主机的已登录浏览器列表中。"), control: () => <BrowserName me={me} /> },
            {
              label: `${me.user}@${me.host}`,
              note: tf("登录有效期至 {time}", { time: clock(me.browser.expires) }),
              control: () => (
                <button class="btn" onClick={async () => (await leaving(t("退出登录？"), t("退出登录"))) && void logout().then(() => location.reload())}>
                  <Icon name="logout" />
                  {t("退出登录")}
                </button>
              ),
            },
            ...(installer.value
              ? [
                  {
                    label: t("安装为应用"),
                    note: t("在独立窗口中打开，Ctrl+W、Ctrl+T 等按键可传入终端。"),
                    control: () => (
                      <button class="btn" onClick={() => void installer.value?.prompt()}>
                        {t("安装")}
                      </button>
                    ),
                  },
                ]
              : []),
          ],
        },
      ],
    },
    {
      key: "about",
      icon: "info",
      title: t("关于"),
      groups: [
        {
          title: "Kuai",
          items: [
            { label: "Kuai", control: () => <span class="v">{core_version()}</span> },
            { label: "kuaid", control: () => <span class="v">{shook ? `${shook.version} · ${shook.os}` : me.version}</span> },
            { label: t("更新记录"), control: () => <OpenLink url={`${REPO}/blob/main/CHANGELOG.md`} /> },
            {
              label: t("报告问题"),
              note: t("在 GitHub 新建 Issue。安全问题请通过仓库 Security 页的「Report a vulnerability」私下报告，勿公开提 Issue。"),
              control: () => <OpenLink url={`${REPO}/issues/new`} />,
            },
            { label: t("源代码"), note: REPO.replace("https://", ""), control: () => <OpenLink url={REPO} /> },
            {
              label: t("许可证"),
              note: t("按 GNU GPL 3.0 或更高版本发布，可自由使用、修改和再分发，不提供任何担保。"),
              control: () => <OpenLink url={`${REPO}/blob/main/LICENSE`} />,
            },
          ],
        },
      ],
    },
  ];
}

/** 选字体：每一项用它自己的字体显示；存着的这台电脑上没有的照样列出来（同电脑版 `text_font`）。 */
function FontPick(props: { value: string; first: string; onPick: (name: string) => void }) {
  const names = fontChoices();
  const all = props.value && !names.includes(props.value) ? [props.value, ...names] : names;
  return (
    <select class="field sm" value={props.value} style={props.value ? { fontFamily: `"${props.value}"` } : undefined} onChange={(event) => props.onPick(event.currentTarget.value)}>
      <option value="">{props.first}</option>
      {all.map((name) => (
        <option key={name} value={name} style={{ fontFamily: `"${name}"` }}>
          {name}
        </option>
      ))}
    </select>
  );
}

/** 外观页底下的预览：界面一行、对话视图一行，按现在的字体和字号画（同电脑版 `font_preview`）。 */
function FontPreview() {
  return (
    <div class="st-prev">
      <span class="st-prev-n">{t("终端的字体、字号在「终端」页设置。")}</span>
      <div class="st-prev-b">
        <span class="st-prev-ui">{t("会话 · Git · 文件")}</span>
        <span class="st-prev-chat">{t("已修复 3 处问题，测试全部通过。")}</span>
      </div>
    </div>
  );
}

/** 公开仓库（同电脑版 update::repo_url） */
const REPO = "https://github.com/finmoor/kuai";

function OpenLink(props: { url: string }) {
  return (
    <a class="btn" href={props.url} target="_blank" rel="noreferrer">
      {t("打开")}
    </a>
  );
}

function TermSize() {
  return (
    <select class="field sm" value={String(termPrefs.value.size)} onChange={(event) => setTermPrefs({ size: Number(event.currentTarget.value) })}>
      {SIZES.map((one) => (
        <option key={one} value={String(one)}>
          {one}
        </option>
      ))}
    </select>
  );
}

/** 行高的写法（同电脑版：1.0 紧凑、1.25 默认、1.6 宽松）。 */
function lineHeightLabel(height: number): string {
  if (height === 1) return t("1.0（紧凑）");
  if (height === 1.25) return t("1.25（默认）");
  if (height === 1.6) return t("1.6（宽松）");
  return String(height);
}

function cursorLabel(cursor: TermCursor): string {
  return cursor === "block" ? t("方块") : cursor === "bar" ? t("竖线") : t("下划线");
}

function BrowserName(props: { me: Me }) {
  const { me } = props;
  const [name, setName] = useState(me.browser.name);
  return (
    <input
      class="field"
      value={name}
      maxLength={60}
      onInput={(event) => setName(event.currentTarget.value)}
      onBlur={() => name.trim() && name !== me.browser.name && void rename(name.trim())}
      onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()}
    />
  );
}

/** 搜的字：分组名、项的名字、说明里有的项。 */
function matched(page: Page, needle: string): Group[] {
  return page.groups
    .map((group) => ({
      ...group,
      items: group.title.toLowerCase().includes(needle) ? group.items : group.items.filter((item) => `${item.label} ${item.note ?? ""}`.toLowerCase().includes(needle)),
    }))
    .filter((group) => group.items.length > 0);
}

function current(all: Page[]): Page {
  const at = route.value;
  const key = at.page === "settings" ? at.section : undefined;
  return all.find((page) => page.key === key) ?? all[0];
}

/** 左栏（同电脑版 gpui 的 Settings 侧栏）：搜索框，分页树（页名带图标、能收起，下面是它的分组，点了滚到那一组）。 */
export function SettingsSide(props: { me: Me }) {
  void lang.value;
  const all = pages(props.me);
  const now = current(all);
  const needle = query.value.trim().toLowerCase();
  const scrollTo = (page: Page, group: Group) => {
    query.value = "";
    pickedGroup.value = group.title;
    go(`/settings/${page.key}`);
    requestAnimationFrame(() => document.getElementById(`set-${page.key}-${group.title}`)?.scrollIntoView({ block: "start" }));
  };
  return (
    <div class="side setside">
      <div class="st-head">
        <label class="st-search">
          <Icon name="search" />
          <input
            type="text"
            placeholder={t("搜索…")}
            value={query.value}
            spellcheck={false}
            onInput={(event) => (query.value = event.currentTarget.value)}
            onKeyDown={(event) => event.key === "Escape" && query.value && (event.stopPropagation(), (query.value = ""))}
          />
        </label>
      </div>
      <div class="sbody st-tree">
        {all.map((page) => {
          const groups = (needle ? matched(page, needle) : page.groups).filter((group) => group.title !== page.title);
          if (needle && matched(page, needle).length === 0) return null;
          const subs = groups.length > 1;
          const open = subs && (needle !== "" || !shutPages.value.has(page.key));
          const here = !needle && page.key === now.key;
          return (
            <div key={page.key}>
              <div
                class={`st-pg ${here && (!pickedGroup.value || !subs) ? "on" : ""}`}
                role="button"
                onClick={() => {
                  query.value = "";
                  pickedGroup.value = null;
                  if (shutPages.value.has(page.key)) shutPages.value = new Set([...shutPages.value].filter((key) => key !== page.key));
                  go(`/settings/${page.key}`);
                }}
              >
                <Icon name={page.icon} />
                <span class="st-t">{page.title}</span>
                {subs && (
                  <button
                    class="st-car"
                    onClick={(event) => {
                      event.stopPropagation();
                      const next = new Set(shutPages.value);
                      if (open) next.add(page.key);
                      else next.delete(page.key);
                      shutPages.value = next;
                    }}
                  >
                    <Icon name={open ? "down" : "right"} />
                  </button>
                )}
              </div>
              {open && (
                <div class="st-subs">
                  {groups.map((group) => (
                    <button key={group.title} class={`st-sub ${here && pickedGroup.value === group.title ? "on" : ""}`} onClick={() => scrollTo(page, group)}>
                      {group.title}
                    </button>
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function SettingsPage(props: { me: Me }) {
  void lang.value;
  const all = pages(props.me);
  const needle = query.value.trim().toLowerCase();
  const shown = needle ? all.map((page) => ({ page, groups: matched(page, needle) })).filter((one) => one.groups.length > 0) : [{ page: current(all), groups: current(all).groups }];
  const whole = !needle ? current(all).custom : undefined;
  if (whole) return <>{whole()}</>;
  return (
    <div class="setpg">
      {/* 同电脑版设置页的空结果：一句标题、一句说明 */}
      {shown.length === 0 && (
        <div class="empty">
          <div class="setnone">
            <b>{t("没有匹配的设置")}</b>
            <span>{t("请尝试其他关键词。")}</span>
          </div>
        </div>
      )}
      {shown.map(({ page, groups }) => (
        <div key={page.key} class="setpage">
          <h2>
            {narrow.value && <Back to="/settings" />}
            {page.title}
          </h2>
          <div class="st-groups">
            {groups.map((group) => (
              <div key={group.title} class="st-grp" id={`set-${page.key}-${group.title}`}>
                {group.title !== page.title && <h5>{group.title}</h5>}
                <div class="st-box">
                  {group.items.map((item) =>
                    item.full ? (
                      <div key="full" class="st-it">
                        {item.control()}
                      </div>
                    ) : (
                      <div key={item.label} class="st-it">
                        <div class="tx">
                          {item.label}
                          {item.note && <span>{item.note}</span>}
                        </div>
                        {item.control()}
                      </div>
                    ),
                  )}
                </div>
              </div>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

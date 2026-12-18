// 网页端自己的设置：都存在这个浏览器里。主机上的设置（代理、预设这些）在「管理此主机」里改。
// 照电脑版设置页（fr-app/src/settings_page.rs）：左栏是带搜索的分页树，右边是一页一页的分组。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useState } from "preact/hooks";
import { logout, rename, type Me } from "./api";
import { auto_fetch_choices, auto_fetch_label, core_version } from "./core/fr_web";
import { Icon } from "./icons";
import { lang, langChoice, setLangChoice, t, tf } from "./i18n";
import { autoFetchMinutes, setAutoFetch } from "./gitFetch";
import { canNotify, notifying, setNotifying } from "./notify";
import { go, handshake, narrow, route } from "./state";
import { CURSORS, LINE_HEIGHTS, SCROLLBACKS, SIZE, TERM_DEFAULTS, setTermPrefs, termPrefs, type TermCursor } from "./termPrefs";
import { setTheme, theme, type Theme } from "./theme";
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
}
interface Group {
  title: string;
  items: Item[];
}
interface Page {
  key: string;
  title: string;
  groups: Group[];
}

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
      title: t("外观"),
      groups: [
        {
          title: t("主题"),
          items: [
            {
              label: t("主题"),
              control: () => (
                <span class="seg">
                  {themes.map(([id, label]) => (
                    <button key={id} class={theme.value === id ? "on" : ""} onClick={() => setTheme(id)}>
                      {label}
                    </button>
                  ))}
                </span>
              ),
            },
          ],
        },
      ],
    },
    {
      key: "terminal",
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
                      {tf(one === TERM_DEFAULTS.scrollback ? "{n} 行（默认）" : "{n} 行", { n: one.toLocaleString("en-US") })}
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
          ],
        },
      ],
    },
    {
      key: "browser",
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
                <button class="btn" onClick={() => void logout().then(() => location.reload())}>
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
      title: t("关于"),
      groups: [
        {
          title: "Kuai",
          items: [
            { label: "Kuai", control: () => <span class="v">{core_version()}</span> },
            { label: "kuaid", control: () => <span class="v">{shook ? `${shook.version} · ${shook.os}` : me.version}</span> },
          ],
        },
      ],
    },
  ];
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

/** 左栏：搜索和分页树（各页下面是它的分组，点了滚到那一组）。 */
export function SettingsSide(props: { me: Me }) {
  void lang.value;
  const all = pages(props.me);
  const now = current(all);
  const needle = query.value.trim().toLowerCase();
  return (
    <div class="side setside">
      <div class="sbody">
        <label class="gfilter">
          <Icon name="search" />
          <input type="text" placeholder={t("搜索…")} value={query.value} spellcheck={false} onInput={(event) => (query.value = event.currentTarget.value)} />
        </label>
        {all.map((page) => {
          const groups = needle ? matched(page, needle) : page.groups;
          if (needle && groups.length === 0) return null;
          return (
            <div key={page.key}>
              <button class={`nr ${!needle && page.key === now.key ? "on" : ""}`} onClick={() => ((query.value = ""), go(`/settings/${page.key}`))}>
                {page.title}
              </button>
              {groups
                .filter((group) => group.title !== page.title)
                .map((group) => (
                  <button
                    key={group.title}
                    class="nr sub"
                    onClick={() => {
                      query.value = "";
                      go(`/settings/${page.key}`);
                      requestAnimationFrame(() => document.getElementById(`set-${page.key}-${group.title}`)?.scrollIntoView({ block: "start" }));
                    }}
                  >
                    {group.title}
                  </button>
                ))}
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
          {groups.map((group) => (
            <div key={group.title} id={`set-${page.key}-${group.title}`}>
              {group.title !== page.title && <h5>{group.title}</h5>}
              <div class="grp-c">
                {group.items.map((item) => (
                  <div key={item.label} class="it">
                    <div class="tx">
                      {item.label}
                      {item.note && <span>{item.note}</span>}
                    </div>
                    {item.control()}
                  </div>
                ))}
              </div>
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

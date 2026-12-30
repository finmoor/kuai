// 网页端自己的设置：都存在这个浏览器里。主机上的设置（代理、预设这些）在「管理此主机」里改。
// 照电脑版设置页（fr-app/src/settings_page.rs）：左栏顶上搜索、下面各页，右边是一页一页的分组。
import { signal } from "@preact/signals";
import { Fragment, type ComponentChildren } from "preact";
import { useState } from "preact/hooks";
import { logout, rename, type Me } from "./api";
import { auto_fetch_choices, auto_fetch_label, core_version, term_palette } from "./core/fr_web";
import { Icon } from "./icons";
import { languageOptions } from "./languages";
import { ZoneDrop } from "./HostClock";
import { lang, langChoice, setLangChoice, t, tf, tk } from "./i18n";
import { leaving } from "./leave";
import { autoFetchMinutes, setAutoFetch } from "./gitFetch";
import { FilterField, Nt } from "./lay";
import { Mark } from "./marks";
import { canNotify, notifying, setNotifying } from "./notify";
import { KeysPage } from "./KeysPage";
import { PhonesSection } from "./ManagePhones";
import { Aside, Btn, Card, Choice, Free, Line, PrefPage, Section, Stepper } from "./prefs";
import { can, generation, go, handshake, narrow, route } from "./state";
import { CURSORS, LINE_HEIGHTS, SCROLLBACKS, SIZE, TERM_DEFAULTS, setTermPrefs, termPrefs, type TermCursor, type TermPrefs } from "./termPrefs";
import { CHAT_SIZES, fontChoices, isLight, look, setLook, setTheme, theme, UI_SIZE, UI_SIZES, type Theme } from "./theme";
import { clock, fail, Switch } from "./ui";
import "./settings.css";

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

/** 左栏的搜索 */
const query = signal("");

interface Item {
  label: string;
  note?: string;
  control?: () => ComponentChildren;
  /** 整行自己画的（预览） */
  whole?: () => ComponentChildren;
  /** 改过的才有：恢复成默认的 */
  reset?: () => void;
}
interface Group {
  title?: string;
  /** 不要那块底，里面整块自己画 */
  plain?: boolean;
  items: Item[];
}
interface Page {
  key: string;
  title: string;
  /** 左栏这一页的图标 */
  icon: string;
  /** 页头标题后面的一句 */
  note?: string;
  groups: Group[];
  /** 整页自己画（快捷键、手机）：搜索时只看页名 */
  custom?: () => ComponentChildren;
}

/** 终端设置的一项改过了：怎么恢复。 */
function termReset(key: keyof TermPrefs): (() => void) | undefined {
  return termPrefs.value[key] === TERM_DEFAULTS[key] ? undefined : () => setTermPrefs({ [key]: TERM_DEFAULTS[key] });
}

/** 终端设置里的一个开关。 */
function termSwitch(key: "blink" | "copyOnSelect" | "ctrlV" | "away" | "lastLine", label: string, note?: string): Item {
  return { label, note, reset: termReset(key), control: () => <Switch small label={label} on={termPrefs.value[key]} onChange={(on) => setTermPrefs({ [key]: on })} /> };
}

/** 选字体：每一项用它自己的字体显示；存着的这台电脑上没有的照样列出来。`first` 是空着时叫什么。 */
function fontItem(first: string, value: string, pick: (name: string) => void): Item {
  const names = fontChoices();
  const all = value && !names.includes(value) ? [value, ...names] : names;
  return {
    label: t("字体"),
    reset: value ? () => pick("") : undefined,
    control: () => <Choice label={t("字体")} options={[["", first], ...all.map((name): [string, string] => [name, name])]} value={value} font={(name) => name || undefined} onPick={pick} />,
  };
}

const px = (size: number): [number, string] => [size, `${size} px`];

function pages(me: Me): Page[] {
  // 连上了才知道主机能不能添加手机、是哪一版
  void generation.value;
  const shook = handshake();
  const term = termPrefs.value;
  const now = look.value;
  return [
    {
      key: "general",
      icon: "sliders",
      title: t("常规"),
      groups: [
        {
          title: t("语言和时区"),
          items: [
            {
              label: t("界面语言"),
              note: t("立即生效，已显示的通知不受影响。"),
              control: () => (
                <Choice
                  label={t("界面语言")}
                  options={[
                    ["system", t("跟随系统")],
                    ...languageOptions,
                  ]}
                  value={langChoice()}
                  onPick={setLangChoice}
                />
              ),
            },
            {
              label: t("时区"),
              note: t("界面中的时间按此时区显示，主机时区不同时附主机时间。"),
              control: () => <ZoneDrop />,
            },
          ],
        },
        {
          title: "Git",
          items: [
            {
              label: t("自动获取"),
              note: t("定时后台获取当前仓库（git fetch --all），需密码时跳过。"),
              control: () => <Choice label={t("自动获取")} options={Array.from(auto_fetch_choices(), (minutes): [number, string] => [minutes, auto_fetch_label(minutes)])} value={autoFetchMinutes()} onPick={setAutoFetch} />,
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
                <Choice<Theme>
                  label={t("颜色模式")}
                  options={[
                    ["system", t("跟随系统")],
                    ["light", t("浅色")],
                    ["dark", t("深色")],
                  ]}
                  value={theme.value}
                  onPick={setTheme}
                />
              ),
            },
          ],
        },
        {
          title: t("界面"),
          items: [
            fontItem(t("默认"), now.uiFont, (uiFont) => setLook({ uiFont })),
            {
              label: t("字号"),
              reset: now.uiSize === UI_SIZE ? undefined : () => setLook({ uiSize: UI_SIZE }),
              control: () => <Choice label={t("字号")} options={UI_SIZES.map(px)} value={now.uiSize} onPick={(uiSize) => setLook({ uiSize })} />,
            },
          ],
        },
        {
          title: t("对话视图"),
          items: [
            fontItem(t("跟随界面"), now.chatFont, (chatFont) => setLook({ chatFont })),
            {
              label: t("字号"),
              reset: now.chatSize ? () => setLook({ chatSize: 0 }) : undefined,
              control: () => <Choice label={t("字号")} options={[[0, t("跟随界面")], ...CHAT_SIZES.map(px)]} value={now.chatSize} onPick={(chatSize) => setLook({ chatSize })} />,
            },
            { label: "", whole: () => <ChatPreview /> },
          ],
        },
      ],
    },
    {
      key: "terminal",
      icon: "term",
      title: t("终端"),
      note: t("改动立即作用于所有已打开的终端。"),
      groups: [
        {
          items: [
            { label: "", whole: () => <TermPreview /> },
            {
              label: t("字号"),
              note: t("终端内：Ctrl+加号或 Ctrl+减号调整，Ctrl+0 恢复默认。"),
              reset: termReset("size"),
              control: () => <Stepper label={t("字号")} value={term.size} min={SIZE.min} max={SIZE.max} onChange={(size) => setTermPrefs({ size })} />,
            },
            {
              label: t("行高"),
              reset: termReset("lineHeight"),
              control: () => <Choice label={t("行高")} options={LINE_HEIGHTS.map((one): [number, string] => [one, lineHeightLabel(one)])} value={term.lineHeight} onPick={(lineHeight) => setTermPrefs({ lineHeight })} />,
            },
          ],
        },
        {
          title: t("光标"),
          items: [
            {
              label: t("光标样式"),
              note: t("终端程序可临时更改光标样式。"),
              reset: termReset("cursor"),
              control: () => <Choice label={t("光标样式")} options={CURSORS.map((one): [TermCursor, string] => [one, cursorLabel(one)])} value={term.cursor} onPick={(cursor) => setTermPrefs({ cursor })} />,
            },
            termSwitch("blink", t("光标闪烁")),
          ],
        },
        {
          title: t("滚动和复制"),
          items: [
            {
              label: t("回滚行数"),
              note: t("每个终端保留的输出行数。远程主机重连后可查看最近 2,000 行。"),
              reset: termReset("scrollback"),
              control: () => (
                <Choice
                  label={t("回滚行数")}
                  options={SCROLLBACKS.map((one): [number, string] => [one, tf(one === TERM_DEFAULTS.scrollback ? tk("{n} 行（默认）") : tk("{n} 行"), { n: one.toLocaleString("en-US") })])}
                  value={term.scrollback}
                  onPick={(scrollback) => setTermPrefs({ scrollback })}
                />
              ),
            },
            termSwitch("copyOnSelect", t("选中即复制")),
            {
              label: t("右键"),
              reset: termReset("rightClick"),
              control: () => (
                <Choice
                  label={t("右键")}
                  options={[
                    ["paste", t("有选中时复制，否则粘贴")],
                    ["menu", t("显示菜单")],
                  ]}
                  value={term.rightClick}
                  onPick={(rightClick) => setTermPrefs({ rightClick })}
                />
              ),
            },
            termSwitch("ctrlV", t("Ctrl+V 交给程序"), t("启用后，使用 Ctrl+Shift+V 或 Shift+Insert 粘贴。")),
          ],
        },
        {
          title: t("新建终端"),
          items: [{ label: t("预设"), note: t("保存在各主机上"), control: () => <Btn onClick={() => go("/manage/presets")}>{t("管理此主机的预设…")}</Btn> }],
        },
      ],
    },
    {
      key: "alerts",
      icon: "bell",
      title: t("提醒"),
      groups: [
        {
          items: [
            {
              label: t("会话待查看时发送浏览器通知"),
              note: t("等待确认、提问、出错时通知；此页面在前台时不通知。"),
              control: () => (
                <Switch
                  small
                  label={t("会话待查看时发送浏览器通知")}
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
        {
          title: t("终端列表"),
          items: [
            termSwitch("away", t("标出离开期间有新输出的终端"), t("重新打开页面或重连主机后，在会话页标记有新输出的 AI 终端。")),
            termSwitch("lastLine", t("显示最后一行输出"), t("在会话页的终端名称下显示。同屏显示的终端将减少。")),
          ],
        },
      ],
    },
    {
      key: "sessions",
      icon: "messageSquare",
      title: t("AI 会话"),
      groups: [
        {
          items: [
            {
              label: t("AI 会话默认显示"),
              note: t("终端中的 AI 程序关联了对话时生效，可在会话顶栏切换。"),
              reset: termReset("sessionShow"),
              control: () => (
                <Choice
                  label={t("AI 会话默认显示")}
                  options={[
                    ["terminal", t("终端")],
                    ["chat", t("对话")],
                  ]}
                  value={term.sessionShow}
                  onPick={(sessionShow) => setTermPrefs({ sessionShow })}
                />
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
          items: [
            { label: t("名称"), note: t("显示在主机的已登录浏览器列表中。"), control: () => <BrowserName me={me} /> },
            {
              label: `${me.user}@${me.host}`,
              note: tf("登录有效期至 {time}", { time: clock(me.browser.expires) }),
              control: () => (
                <Btn icon="logout" onClick={async () => (await leaving(t("退出登录？"), t("退出登录"))) && void logout().then(() => location.reload())}>
                  {t("退出登录")}
                </Btn>
              ),
            },
            ...(installer.value
              ? [
                  {
                    label: t("安装为应用"),
                    note: t("在独立窗口中打开，Ctrl+W、Ctrl+T 等按键可传入终端。"),
                    control: () => <Btn onClick={() => void installer.value?.prompt()}>{t("安装")}</Btn>,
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
          plain: true,
          items: [
            {
              label: "",
              whole: () => (
                <div class="st-ver">
                  <Mark size={56} />
                  <div>
                    <b>Kuai</b>
                    <span>{tf("版本 {version}", { version: core_version() })}</span>
                  </div>
                  <small>{`kuaid ${shook ? `${shook.version} · ${shook.os}` : me.version}`}</small>
                </div>
              ),
            },
          ],
        },
        { title: t("更新"), items: [{ label: t("更新记录"), control: () => <OpenLink url={`${REPO}/blob/main/CHANGELOG.md`} /> }] },
        {
          title: t("支持"),
          items: [
            {
              label: t("报告问题"),
              note: t("在 GitHub 新建 Issue。安全问题请通过仓库 Security 页的「Report a vulnerability」私下报告，勿公开提 Issue。"),
              control: () => <OpenLink url={`${REPO}/issues/new`} />,
            },
          ],
        },
        {
          title: t("关于"),
          items: [
            { label: t("源代码"), note: REPO.replace("https://", ""), control: () => <OpenLink url={REPO} /> },
            {
              label: t("许可证"),
              note: `Copyright © 2026 Finn\n${t("按 GNU GPL 3.0 或更高版本发布，可自由使用、修改和再分发，不提供任何担保。")}`,
              control: () => <OpenLink url={`${REPO}/blob/main/LICENSE`} />,
            },
          ],
        },
      ],
    },
  ];
}

/** 对话视图底下的预览：一句话、一段回答，按现在的字体和字号画（同电脑版 `font_preview`）。 */
function ChatPreview() {
  return (
    <div class="st-chat">
      <p class="mine">{t("运行测试，修复发现的问题。")}</p>
      <p>{t("已修复 3 处问题，测试全部通过。")}</p>
    </div>
  );
}

const [RED, GREEN, BLUE, DIM] = [1, 2, 4, 8];
type Seg = string | [color: number, text: string];
const PROMPT: Seg[] = [[GREEN, "PS"], " ", [BLUE, "C:\\work\\kuai"], "> "];
/** 终端预览里的内容（同电脑版 terminal/preview.rs）：提示符、彩色、中文、表格线 */
const SAMPLE: Seg[][] = [
  [...PROMPT, "git status -sb"],
  [[GREEN, "## main"], "...", [RED, "origin/main"], " [ahead 1]"],
  [" ", [RED, "M"], " crates/fr-app/src/terminal/mod.rs"],
  [[RED, "??"], " docs/终端设置.md"],
  [...PROMPT, "ls docs"],
  [[DIM, "名称              大小    修改时间"]],
  ["架构.md           48 KB   11-13 21:05"],
  ["界面文案规范.md   6 KB    11-13 10:12"],
  ["┌──────────┬─────────┐"],
  ["│ 构建     │ ", [GREEN, "52.8s"], "   │"],
  ["│ 测试     │ ", [GREEN, "146 项"], "  │"],
  ["└──────────┴─────────┘"],
  PROMPT,
];

/** 中文占两格，和终端里一样对得齐。 */
function cells(text: string): ComponentChildren {
  return text.split(/([\u2e80-\u9fff\uff00-\uff60])/).map((part, index) => (index % 2 ? <i key={index}>{part}</i> : part));
}

/** 终端的预览：字号、行高、光标改了以后终端里就是这个样子。 */
function TermPreview() {
  const { size, lineHeight, cursor, blink } = termPrefs.value;
  const colors = term_palette(!isLight());
  return (
    <pre class="st-term" aria-hidden="true" style={{ fontSize: `${size}px`, lineHeight: String(lineHeight) }}>
      {SAMPLE.map((line, at) => (
        <Fragment key={at}>
          {line.map((seg, index) =>
            typeof seg === "string" ? (
              cells(seg)
            ) : (
              <span key={index} style={{ color: colors[seg[0]] }}>
                {cells(seg[1])}
              </span>
            ),
          )}
          {at < SAMPLE.length - 1 ? "\n" : <u class={`${cursor} ${blink ? "blink" : ""}`} />}
        </Fragment>
      ))}
    </pre>
  );
}

/** 公开仓库（同电脑版 update::repo_url） */
const REPO = "https://github.com/finmoor/kuai";

function OpenLink(props: { url: string }) {
  return (
    <a class="btn h24" href={props.url} target="_blank" rel="noreferrer">
      <Icon name="ext" />
      {t("打开")}
    </a>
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
      class="field st-name"
      aria-label={t("名称")}
      value={name}
      maxLength={60}
      onInput={(event) => setName(event.currentTarget.value)}
      onBlur={() => name.trim() && name !== me.browser.name && void rename(name.trim())}
      onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()}
    />
  );
}

/** 只留下名称、说明里有 `needle` 的；页名、组名对上的整个留着。一项也没有时是 null。 */
function found(page: Page, needle: string): Page | null {
  const has = (text?: string) => Boolean(text?.toLowerCase().includes(needle));
  if (!needle || has(page.title)) return page;
  const groups = page.groups.map((group) => (has(group.title) ? group : { ...group, items: group.items.filter((item) => has(item.label) || has(item.note)) })).filter((group) => group.items.length > 0);
  return groups.length > 0 ? { ...page, groups } : null;
}

/** 列在左栏的几页、看着的那一页：搜索时正看着的没有匹配的，看头一个有的。 */
function shown(me: Me): { all: Page[]; now?: Page } {
  const needle = query.value.trim().toLowerCase();
  const all = pages(me).flatMap((page) => found(page, needle) ?? []);
  const at = route.value;
  const key = (at.page === "settings" ? at.section : undefined) ?? "general";
  return { all, now: all.find((page) => page.key === key) ?? all[0] };
}

export function SettingsSide(props: { me: Me }) {
  void lang.value;
  const { all, now } = shown(props.me);
  const at = route.value;
  // 手机宽时列表是单独一页：还没点进哪一页
  const listing = narrow.value && at.page === "settings" && !at.section;
  return (
    <div class="side">
      <div class="st-head">
        <FilterField
          search
          placeholder={t("搜索设置")}
          value={query.value}
          onInput={(text) => (query.value = text)}
          onKeyDown={(event) => event.key === "Escape" && query.value && (event.stopPropagation(), (query.value = ""))}
        />
      </div>
      <div class="sbody">
        {all.map((page) => (
          <button key={page.key} class={`nr ${!listing && page.key === now?.key ? "on" : ""}`} onClick={() => go(`/settings/${page.key}`)}>
            <Icon name={page.icon} />
            <span class="nt">{page.title}</span>
          </button>
        ))}
        {all.length === 0 && narrow.value && (
          <div class="st-none">
            <Nt>{t("没有匹配的设置")}</Nt>
          </div>
        )}
      </div>
    </div>
  );
}

export function SettingsPage(props: { me: Me }) {
  void lang.value;
  const { now } = shown(props.me);
  if (!now) {
    return (
      <div class="st-none">
        <Nt>{t("没有匹配的设置")}</Nt>
      </div>
    );
  }
  if (now.custom) return <>{now.custom()}</>;
  const changed = now.groups.flatMap((group) => group.items).flatMap((item) => item.reset ?? []);
  return (
    <PrefPage key={now.key} title={now.title} note={now.note} back="/settings" side={changed.length > 0 && <Aside onClick={() => changed.forEach((reset) => reset())}>{t("恢复默认")}</Aside>}>
      {now.groups.map((group, index) => {
        const rows = group.items.map((item) =>
          item.whole ? (
            <Fragment key="whole">{group.plain ? item.whole() : <Free>{item.whole()}</Free>}</Fragment>
          ) : (
            <Line key={item.label} title={item.label} note={item.note}>
              {item.control?.()}
            </Line>
          ),
        );
        return (
          <Section key={group.title ?? index} title={group.title}>
            {group.plain ? rows : <Card>{rows}</Card>}
          </Section>
        );
      })}
    </PrefPage>
  );
}

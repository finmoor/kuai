// 各台主机共用的设置（同电脑版 fr-ui/src/sync.rs、fr-app/src/hosts_page.rs）：「主机」页，预设和插件用在哪几台的标签。
// 传到了没有问网页连着的这台（`sync.status`），变一次问一次；写成什么字由核心定（`fr_front::sync`）。
import { signal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import { CreateButton } from "./lay";
import { Aside, Btn, List, ListRow, Nothing, PrefPage, Section, Words } from "./prefs";
import { openJoin, TwinNote, WaitingKeys } from "./roll";
import { call, can, core, generation, go, link, switchHost, tick, via } from "./state";
import { attempt, Popup, Switch } from "./ui";
import { offsetAt } from "./zone";
import "./sync.css";

interface HostLine {
  server: string;
  machine: string;
  name: string;
  sub: string;
  why: string;
  me: boolean;
  full: boolean;
  old: boolean;
}

/** 还没换上的一条。 */
export interface SyncOdd {
  /** `plg:名字` 是插件 */
  key: string;
  name: string;
  text: string;
  /** 没换成，给「重试」；不然是正在做 */
  failed: boolean;
}

export interface HostsBoard {
  /** 不止一台：只有一台时，和共用、主机有关的字都不写 */
  shared: boolean;
  note: string;
  hosts: HostLine[];
  odds: SyncOdd[];
}

/** 用在哪几台（`fr_core::span::Span`），原样交回核心。 */
export type Span = Record<string, unknown>;

/** 一台主机的标签；`why`：在那台上用不了，缺什么；`never`：选了也没用。 */
interface HostTag {
  machine: string;
  name: string;
  on: boolean;
  why: string;
  never: boolean;
}

export interface HostTags {
  all: boolean;
  none: boolean;
  label: string;
  /** 一行右边的标签；空着写 `label` */
  shows: HostTag[];
  /** 各台缺什么，一台一行 */
  tip: string;
  /** 连着的这台缺什么，写全 */
  lack: string;
  /** `lack` 在「AI 程序」页能补上 */
  fix: boolean;
  tags: HostTag[];
}

/** 上一次问到的（原样的 JSON），和按哪次连接、哪一版名单、第几次变过的情况问的 */
const status = signal<string | null>(null);
let asked = "";
let from = -1;

function refresh(now: boolean): void {
  const board = core();
  const key = `${generation.value}:${board?.store_version() ?? 0}:${board?.sync_turn() ?? 0}`;
  if (!now && asked === key) return;
  asked = key;
  void call("sync.status", now ? { now: true } : {}).then(
    (got) => (status.value = JSON.stringify(got)),
    () => undefined,
  );
}

/** 用到同步情况的页面里叫一次：变了就重问。换了一次连接，旧的不算。 */
export function useSync(): void {
  void tick.value;
  void lang.value;
  const round = generation.value;
  const live = can("sync") && link.value.phase === "live";
  useEffect(() => {
    // 几页共用：换页不算换了连接
    if (from === round) return;
    from = round;
    status.value = null;
    asked = "";
  }, [round]);
  useEffect(() => {
    if (live) refresh(false);
  });
}

/** 上一次问到的 `sync.status`（JSON）；没读到的是 null。用之前叫 [`useSync`]。 */
export const syncStatus = (): string | null => status.value;

/** 各台主机现在的样子；没读到的是 null。用之前叫 [`useSync`]。 */
export function hostsBoard(): HostsBoard | null {
  const host = core();
  if (!host || !status.value) return null;
  const now = Date.now();
  return JSON.parse(host.hosts_board(status.value, now, offsetAt(now))) as HostsBoard;
}

/** 不止一台主机共用这份设置。 */
export const shared = (): boolean => hostsBoard()?.shared ?? false;

/** 删除的确认框里写的：`body`，和别的主机共用着的后面再写一句。 */
export function withAlso(body = ""): string {
  return [body, shared() ? t("所有主机一起删除。") : ""].filter(Boolean).join("\n");
}

/** 照别的主机没换成的：再试一次。 */
export function RetryButton(props: { odd: SyncOdd; disabled?: boolean }) {
  const retry = async () => {
    await attempt(() => call("sync.retry", { key: props.odd.key }));
    refresh(true);
  };
  return (
    <Btn disabled={props.disabled} onClick={() => void retry()}>
      {t("重试")}
    </Btn>
  );
}

/** 标签最多写几台，再多的收成「+N」；窄屏上少一台 */
const MOST = 3;

/** 预设、插件的一行右边那一格：用在哪几台的标签，点开是菜单；只有一台主机时是开关。
 *  `alone`：只在这台上有的，也是开关；`none`：一台都没有时写的字（「不显示」「已停用」）；`onPick`：点了 `all`、`none` 或一台的机器标识。 */
export function HostCell(props: { tags: HostTags; name: string; none: string; alone?: boolean; disabled?: boolean; onPick: (pick: string) => void }) {
  const { tags, name, none, onPick } = props;
  if (props.alone || tags.tags.length < 2) {
    // 这台上用不了的写缺什么；是少一个命令、没填设置的，开关留着：还能关掉
    if (tags.fix)
      return (
        <button class="lack fix" onClick={() => go("/manage/programs")}>
          {tags.lack}
        </button>
      );
    const why = tags.lack && <small class="lack">{tags.lack}</small>;
    if (why && tags.tags[0]?.never) return why;
    return (
      <span class="lackrow">
        {why}
        <Switch small on={!tags.none} label={name} disabled={props.disabled} onChange={(on) => onPick(on ? "all" : "none")} />
      </span>
    );
  }
  const on = tags.shows;
  const said = tags.none ? none : tags.label;
  // 写不下的全写出来，再是各台缺什么
  const tip = [on.length > MOST ? said : "", tags.tip].filter(Boolean).join("\n");
  const row = (key: string, text: string, picked: boolean, run: () => void, why = "", never = false) => (
    <button key={key} role="menuitemcheckbox" aria-checked={picked} disabled={props.disabled || (never && !picked)} onClick={run}>
      <span>{text}</span>
      {why && <small>{why}</small>}
      {picked && <Icon name="check" />}
    </button>
  );
  return (
    <Popup
      class="hostpop"
      float
      align="left"
      button={(open, toggle) => (
        <button class={`hostcell ${open ? "on" : ""}`} aria-label={`${name}${t("：")}${said}`} title={tip || undefined} disabled={props.disabled} onClick={toggle}>
          {!on.length && <i class={tags.all && !tags.tip ? "all" : "none"}>{said}</i>}
          {on.slice(0, MOST).map((tag) => (
            <i key={tag.machine} class={tag.why ? "dim" : ""}>
              {tag.name}
            </i>
          ))}
          {on.length > MOST && <i>{`+${on.length - MOST}`}</i>}
          <Icon name="down" />
        </button>
      )}
    >
      {(close) => (
        <div role="menu">
          {row("all", t("所有主机"), tags.all, () => {
            onPick("all");
            close();
          })}
          <hr />
          {/* 点一台不关，能接着点 */}
          {tags.tags.map((tag) => row(tag.machine, tag.name, tag.on, () => onPick(tag.machine), tag.why, tag.never))}
          <hr />
          {row("none", none, tags.none, () => {
            onPick("none");
            close();
          })}
        </div>
      )}
    </Popup>
  );
}

// ---------- 「设置 › 主机」 ----------

/** 去这一台的「连接」。 */
function openHost(line: HostLine): void {
  if (line.me) return go("/manage/conn");
  switchHost(via ? `${via}>${line.server}` : line.server, line.name, "/manage/conn");
}

export function HostsSection() {
  useSync();
  const live = link.value.phase === "live";
  const board = hostsBoard();
  // 旧版主机没有这一页（换过来的、收藏的网址）
  const none = live && !can("sync");
  useEffect(() => {
    if (none) go("/settings", true);
  }, [none]);
  const side = (
    <>
      {!via && board && !board.shared && <Aside onClick={openJoin}>{t("加入已有主机…")}</Aside>}
      <CreateButton text={t("添加主机…")} disabled={!live} onClick={() => go("/manage/add")} />
    </>
  );
  return (
    <PrefPage title={t("主机")} note={board?.shared ? tf("{n} 台主机", { n: board.hosts.length }) : undefined} side={side} back="/settings" wide>
      <TwinNote />
      <WaitingKeys />
      <Section>
        <List>
          {!board && <Nothing>{live ? t("正在读取…") : t("主机未连接")}</Nothing>}
          {board?.hosts.map((line) => (
            <ListRow key={line.machine || line.server} class="hostline" onClick={() => openHost(line)}>
              <i class={`syd ${line.full ? "full" : ""}`} />
              <Words title={line.name} />
              <small class={line.old ? "warn" : ""} title={line.why || undefined}>
                {line.sub}
              </small>
              <Icon name="right" />
            </ListRow>
          ))}
        </List>
      </Section>
      {board && board.odds.length > 0 && (
        <Section title={t("尚未生效")}>
          <List>
            {board.odds.map((odd) => (
              <ListRow key={odd.key} class={odd.failed ? "bad" : ""}>
                <Words title={odd.name} small={odd.text} />
                {odd.failed && <RetryButton odd={odd} />}
              </ListRow>
            ))}
          </List>
        </Section>
      )}
      {board && (
        <p class="sytail">
          {board.shared
            ? t("各台共用一份设置，在哪台修改都一样。会话、仓库、定时任务和各程序的登录留在各台主机上。")
            : t("添加的主机与此主机共用一份设置，包括密码和令牌。")}
        </p>
      )}
    </PrefPage>
  );
}

// 「插件源」对话框（照原型 plugin-sources.html）：插件库里的插件来自哪些 git 仓库。官方的内置，别人的在这里添加、
// 移除。一行一行由核心算（`fr_front::store::source_rows`）。
import { signal } from "@preact/signals";
import { plugin_sources } from "./core/fr_web";
import { t } from "./i18n";
import { Icon } from "./icons";
import { here, listing, loadListing, NONE, reading, sourcesChanged } from "./pluginListing";
import { pluginsRaw } from "./plugins";
import { call, link } from "./state";
import { confirm, Dialog, fail, reason } from "./ui";

interface SourceRow {
  url: string;
  label: string;
  /** 「内置」；添加的是空的 */
  chip: string;
  /** 名字底下的地址；和名字一样的是空的 */
  address: string;
  note: string;
  bad: boolean;
  removable: boolean;
  /** 移除前先问的一句 */
  ask: { title: string; body: string; button: string } | null;
}

const open = signal(false);
/** 填着的地址；关掉再打开还在 */
const typed = signal("");
const adding = signal(false);
const removing = signal(false);
/** 没加成的原因 */
const bad = signal("");

export function openSources(): void {
  bad.value = "";
  open.value = true;
}

async function add(): Promise<void> {
  const url = typed.value.trim();
  if (!url || adding.value) return;
  adding.value = true;
  bad.value = "";
  try {
    await call("plugin.source.add", { url });
    typed.value = "";
    await sourcesChanged();
  } catch (err) {
    // 读一个仓库可能要一阵：等的时候关掉了，就弹出来说
    if (open.value) bad.value = reason(err);
    else fail(reason(err));
  } finally {
    adding.value = false;
  }
}

async function remove(row: SourceRow): Promise<void> {
  const { ask } = row;
  if (ask && !(await confirm({ title: ask.title, body: ask.body, action: ask.button, danger: true }))) return;
  removing.value = true;
  try {
    await call("plugin.source.remove", { url: row.url });
    await sourcesChanged();
  } catch (err) {
    fail(reason(err));
  } finally {
    removing.value = false;
  }
}

export function PluginSources() {
  if (!open.value) return null;
  const live = link.value.phase === "live";
  const rows = JSON.parse(plugin_sources(listing.value || NONE, pluginsRaw.value || NONE, here())) as SourceRow[];
  const close = () => (open.value = false);
  return (
    <Dialog title={t("插件源")} onClose={close} width={580}>
      <div class="pls-srcs">
        {rows.length === 0 && <div class="ai-msg">{live ? t("正在读取…") : t("主机未连接")}</div>}
        {rows.map((row) => (
          <div key={row.url} class="pls-src">
            <span class="pls-ic">
              <Icon name={row.removable ? "folderGit" : "pkg"} />
            </span>
            <span class="pls-m">
              <span class="pls-n">
                <b title={row.label}>{row.label}</b>
                {row.chip && <span class="plg-chip">{row.chip}</span>}
              </span>
              {row.address && (
                <small class="pls-url" title={row.url}>
                  {row.address}
                </small>
              )}
              <small class={row.bad ? "bad" : ""}>{row.note}</small>
            </span>
            <span class="pls-sa">
              {row.bad && (
                <button class="btn sm" disabled={!live || reading.value} onClick={() => void loadListing(true)}>
                  {t("重试")}
                </button>
              )}
              {row.removable && (
                <button class="btn sm" disabled={!live || removing.value} onClick={() => void remove(row)}>
                  {t("移除")}
                </button>
              )}
            </span>
          </div>
        ))}
      </div>
      <form
        class="pls-add"
        onSubmit={(event) => {
          event.preventDefault();
          void add();
        }}
      >
        <input
          class="field"
          placeholder={t("git 地址，例如 https://github.com/acme/kuai-plugins")}
          aria-label={t("git 地址")}
          value={typed.value}
          readOnly={adding.value}
          onInput={(event) => {
            typed.value = event.currentTarget.value;
            bad.value = "";
          }}
        />
        <button type="submit" class="btn pri" disabled={!live || adding.value || !typed.value.trim()}>
          {adding.value && <i class="spin sm" />}
          {adding.value ? t("正在读取…") : t("添加")}
        </button>
      </form>
      <p class={`pls-tip ${bad.value ? "bad" : ""}`}>{bad.value || t("插件以您的身份在此主机上运行，Kuai 不审查第三方插件。")}</p>
      <div class="dbtns">
        <button class="btn" onClick={close}>
          {t("关闭")}
        </button>
      </div>
    </Dialog>
  );
}

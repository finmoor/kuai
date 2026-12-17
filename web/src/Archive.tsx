// 已归档：按仓库分组列出；点开看存下的对话或终端画面，能继续的在原目录接着开。
import { useEffect, useState } from "preact/hooks";
import { ChatPane } from "./Chat";
import { Avatar, groupName, Head } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { toolIcon } from "./Shell";
import {
  archiveOf,
  archives,
  call,
  connection,
  core,
  generation,
  go,
  listed,
  listedKeys,
  open,
  see,
  termSize,
  type ArchivedRow,
  type Call,
} from "./state";
import { StillTerm } from "./Term";
import { attempt, clock, confirm, fail, reason } from "./ui";

async function resume(row: ArchivedRow): Promise<void> {
  const host = core();
  if (!host) return;
  try {
    const { cols, rows } = termSize();
    const what = JSON.parse(host.continue_archive(row.id, await listedKeys(), cols, rows)) as Call;
    const id = await open(what);
    await listed(id);
    see(id);
    go(`/s/${encodeURIComponent(id)}`);
  } catch (err) {
    fail(tf("无法继续：{err}", { err: reason(err) }));
  }
}

async function remove(row: ArchivedRow): Promise<boolean> {
  const ok = await confirm({
    title: tf("删除归档「{name}」？", { name: row.title }),
    action: t("删除"),
    danger: true,
  });
  if (!ok) return false;
  return attempt(() => call("archive.delete", { id: row.id }));
}

export function ArchivePage(props: { id?: string }) {
  if (props.id) return <ArchiveView id={props.id} />;
  return <ArchiveList />;
}

function ArchiveList() {
  const [query, setQuery] = useState("");
  const wanted = query.trim().toLowerCase();
  const groups = archives.value
    .map((group) => ({
      ...group,
      rows: group.rows.filter(
        (row) =>
          !wanted || row.title.toLowerCase().includes(wanted) || groupName(group).toLowerCase().includes(wanted),
      ),
    }))
    .filter((group) => group.rows.length > 0);
  const total = archives.value.reduce((sum, group) => sum + group.rows.length, 0);
  return (
    <div class="chat">
      <div class="list">
        <h3>
          <button class="ib back" title={t("返回")} onClick={() => go("/")}>
            <Icon name="left" />
          </button>
          {t("已归档")}
          <span class="sp" />
          {total > 8 && (
            <input
              class="field srch"
              placeholder={t("搜索归档")}
              value={query}
              onInput={(event) => setQuery(event.currentTarget.value)}
            />
          )}
        </h3>
        {total === 0 && <div class="none big">{t("暂无归档")}</div>}
        {total > 0 && groups.length === 0 && <div class="none big">{t("没有匹配的归档")}</div>}
        {groups.map((group) => (
          <div key={`${group.kind}:${group.key}`} class="agrp">
            <div class="agh" title={group.key}>
              <Avatar name={groupName(group)} kind={group.kind} />
              {groupName(group)}
            </div>
            {group.rows.map((row) => {
              const icon = toolIcon(row.tool);
              return (
                <div key={row.id} class="trow click" onClick={() => go(`/archive/${encodeURIComponent(row.id)}`)}>
                  <Icon name={icon.name} class={icon.class} />
                  <div class="tx">
                    <b>{row.title}</b>
                    <span>{[clock(row.ended), row.reason].filter(Boolean).join(" · ")}</span>
                  </div>
                  {row.resume && (
                    <button
                      class="btn"
                      title={t("在原目录新建会话并继续对话")}
                      onClick={(event) => {
                        event.stopPropagation();
                        void resume(row);
                      }}
                    >
                      {t("继续")}
                    </button>
                  )}
                  <button
                    class="ib"
                    title={t("删除")}
                    onClick={(event) => {
                      event.stopPropagation();
                      void remove(row);
                    }}
                  >
                    <Icon name="trash" />
                  </button>
                </div>
              );
            })}
          </div>
        ))}
      </div>
    </div>
  );
}

/** 读一个终端流里的全部输出（归档存下的画面）。 */
function useScreen(method: string, params: object, deps: unknown[]): { bytes: Uint8Array | null; why: string | null } {
  const [bytes, setBytes] = useState<Uint8Array | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  const round = generation.value;
  useEffect(() => {
    const conn = connection();
    if (!conn) return;
    setBytes(null);
    setWhy(null);
    const parts: Uint8Array[] = [];
    const join = () => {
      const whole = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
      let at = 0;
      for (const part of parts) {
        whole.set(part, at);
        at += part.length;
      }
      return whole;
    };
    const stream = conn.stream(method, params, (_head, payload) => {
      if (payload.length > 0) parts.push(payload);
    });
    stream.done.then(
      ({ payload }) => {
        if (payload.length > 0) parts.push(payload);
        setBytes(join());
      },
      (err) => setWhy(reason(err)),
    );
    return () => stream.cancel();
  }, [...deps, round]);
  return { bytes, why };
}

function ArchiveView(props: { id: string }) {
  const row = archiveOf(props.id);
  if (!row) return <div class="empty">{connection() ? t("归档已不存在") : ""}</div>;
  const group = archives.value.find((one) => one.rows.some((item) => item.id === row.id));
  return (
    <>
      <Head back="/archive" group={group} title={row.title} sub={`${t("已归档")} · ${clock(row.ended)}`}>
        {row.resume && (
          <button class="btn" title={t("在原目录新建会话并继续对话")} onClick={() => void resume(row)}>
            {t("继续")}
          </button>
        )}
        <button
          class="ib"
          title={t("删除")}
          onClick={() => void remove(row).then((done) => done && go("/archive", true))}
        >
          <Icon name="trash" />
        </button>
      </Head>
      {row.chat ? (
        <ChatPane
          key={row.id}
          source={{ kind: "archive", id: row.term, cwd: row.cwd, root: group?.kind === "repo" ? group.key : row.cwd }}
        />
      ) : (
        <ArchiveScreen key={row.id} row={row} root={group?.kind === "repo" ? group.key : row.cwd} />
      )}
    </>
  );
}

function ArchiveScreen(props: { row: ArchivedRow; root: string }) {
  const { row } = props;
  const { bytes, why } = useScreen("archive.view", { id: row.id }, [row.id]);
  const [cols, rows] = Array.from(core()?.archive_size(row.id) ?? [120, 36]);
  // 全屏的 AI 程序存下的只有最后一屏：盖上它自己存的对话（`archive:` 同 ARCHIVE_TERM）
  const term = `archive:${row.id}`;
  const agent = core()?.transcript_agent(term);
  if (why) return <div class="empty">{why}</div>;
  return (
    <StillTerm bytes={bytes} cols={cols} rows={rows}>
      {agent && bytes && (
        <div class="tcover">
          <ChatPane source={{ kind: "transcript", id: term, agent, cwd: row.cwd, root: props.root }} />
        </div>
      )}
    </StillTerm>
  );
}

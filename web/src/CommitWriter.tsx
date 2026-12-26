// 提交框里自动写说明的按钮、选程序和模型的弹层（写什么字由核心算，见 commitBox.ts）。
import { useEffect, useState } from "preact/hooks";
import {
  clearWriting,
  type CommitBox,
  loadWriter,
  setWriter,
  undoMessage,
  type WriterModel,
  type WriterProgram,
  type WritingAct,
  type WritingLook,
  writeMessage,
  writer,
} from "./commitBox";
import { writer_models, writer_programs, writing_look } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { ModelList, PickHead, ProgramGrid } from "./pick";
import { call, generation, go } from "./state";
import { Popup, reason } from "./ui";

/** 按钮和下面那一行现在怎么画。`ready`：有要提交的改动。 */
export function useWriting(box: CommitBox, ready: boolean): WritingLook {
  const round = generation.value;
  useEffect(loadWriter, [round]);
  const setting = writer.value;
  if (setting === null) return { shown: false, tip: "", usable: false, busy: false, line: null };
  return JSON.parse(
    writing_look(setting ? JSON.stringify(setting) : "", JSON.stringify(box.writing.value), box.text.value, ready),
  ) as WritingLook;
}

/** 说明框下面那一行后面的链接。 */
export function writingAct(box: CommitBox, repo: string, act: WritingAct): void {
  if (act === "cancel") box.stop?.();
  if (act === "retry") void writeMessage(repo);
  if (act === "undo") undoMessage(box);
  if (act === "programs") {
    clearWriting(box);
    go("/manage/programs");
  }
}

export function CommitWriter(props: { repo: string; look: WritingLook }) {
  const { look } = props;
  if (!look.shown) return null;
  return (
    <span class={`cgen ${look.busy ? "busy" : ""}`}>
      <button class="ib" title={look.tip} disabled={!look.usable} onClick={() => void writeMessage(props.repo)}>
        {look.busy ? <i class="spin sm" /> : <Icon name="sparkles" />}
      </button>
      <Popup
        up
        align="left"
        class="mpick"
        button={(open, toggle) => (
          <button
            class={`cgcv ${open ? "on" : ""}`}
            title={t("选择程序和模型")}
            disabled={look.busy || !writer.value}
            onClick={toggle}
          >
            <Icon name="down" />
          </button>
        )}
      >
        {(close) => <WriterPick onClose={close} />}
      </Popup>
    </span>
  );
}

type Models = { state: "loading" } | { state: "failed"; why: string } | { state: "ready"; rows: WriterModel[] };

/** 上面一排程序，下面是它的模型。点程序就换成它（模型照这次打开以后选过的），点了模型关上。 */
function WriterPick(props: { onClose: () => void }) {
  const setting = writer.value;
  const programs = setting ? (JSON.parse(writer_programs(JSON.stringify(setting))) as WriterProgram[]) : [];
  const used = programs.find((one) => one.on);
  /** 换过来换过去，各家选过的模型不丢 */
  const [picked, setPicked] = useState<Record<string, string>>(() => (used ? { [used.id]: used.model } : {}));
  const [models, setModels] = useState<Models>({ state: "loading" });
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (!used) return;
    let gone = false;
    setModels({ state: "loading" });
    call("chat.caps", { agent: used.id, command: used.command, refresh: round > 0 }).then(
      (caps) => !gone && setModels({ state: "ready", rows: JSON.parse(writer_models(JSON.stringify(caps), used.model)) as WriterModel[] }),
      (err) => !gone && setModels({ state: "failed", why: reason(err) }),
    );
    return () => {
      gone = true;
    };
  }, [used?.id, used?.command, round]);

  const pick = (program: string, model: string) => {
    setPicked((now) => ({ ...now, [program]: model }));
    void setWriter(program, model);
  };
  return (
    <>
      <ProgramGrid programs={programs} onPick={(id) => pick(id, picked[id] ?? "")} />
      <PickHead title={t("模型")} />
      {!used && <div class="pempty">{t("没有可用的程序")}</div>}
      {used && models.state === "loading" && <div class="pempty">{t("正在读取模型列表…")}</div>}
      {used && models.state === "failed" && (
        <div class="pempty">
          {tf("模型列表读取失败：{err}", { err: models.why })}{" "}
          <button class="lnk" onClick={() => setRound(round + 1)}>
            {t("重试")}
          </button>
        </div>
      )}
      {used && models.state === "ready" && (
        <ModelList
          key={used.id}
          models={models.rows}
          now={used.model}
          none={t("没有匹配的模型")}
          onPick={(model) => {
            pick(used.id, model);
            props.onClose();
          }}
        />
      )}
    </>
  );
}

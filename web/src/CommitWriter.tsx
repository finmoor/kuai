// 提交框里自动写说明的按钮、选程序和模型的弹层（写什么字由核心算，见 commitBox.ts）。
import { useEffect } from "preact/hooks";
import {
  clearWriting,
  type CommitBox,
  loadWriter,
  setWriter,
  undoMessage,
  type WritingAct,
  type WritingLook,
  writeMessage,
  writer,
} from "./commitBox";
import { oneshot_choice, oneshot_now, writing_look } from "./core/fr_web";
import { Icon } from "./icons";
import { t } from "./i18n";
import { type AiNow, OneshotPanel } from "./pick";
import { generation, go } from "./state";
import { Popup } from "./ui";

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
        float
        align="left"
        class="aipop"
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
        {() => <WriterPick />}
      </Popup>
    </span>
  );
}

function WriterPick() {
  const setting = writer.value ? JSON.stringify(writer.value) : "";
  if (!setting) return null;
  return <OneshotPanel setting={setting} now={JSON.parse(oneshot_now(setting)) as AiNow} onSet={(now) => setWriter(oneshot_choice(setting, JSON.stringify(now)))} />;
}

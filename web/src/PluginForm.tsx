// 插件要人填的几样画成表单（同电脑版 fr-ui/src/plugin_form.rs）：通知渠道、触发器的参数、插件的设置共用。
// 有哪几格、写什么由核心算（`form_cells`），存的时候交给 `form_submit`、`notify_build` 收。
import type { ComponentChildren } from "preact";
import { useState } from "preact/hooks";
import "./pluginForm.css";
import { form_cells, form_submit } from "./core/fr_web";
import { Icon } from "./icons";
import { menu, Switch } from "./ui";

/** 清单里声明的一个字段；内容只有核心认得，原样传。 */
export type FormField = Record<string, unknown> & { id: string };
/** 字段的编号 → 值（文字、数字、开关） */
export type FormValues = Record<string, unknown>;
/** 字段的编号 → 格里写着的（开关是 "true"、"false"） */
export type Typed = Record<string, string>;

/** 表单上的一格（同核心 `form::Cell`）。 */
export interface FormCell {
  id: string;
  label: string;
  kind: "text" | "secret" | "bool" | "choice" | "number";
  required: boolean;
  options: { value: string; label: string }[];
  text: string;
  placeholder: string;
  hint: string;
}

/** 字段和存着的值列成各格；`set` 是已经填了的密码类。 */
export function formCells(fields: FormField[], values: FormValues = {}, set: string[] = []): FormCell[] {
  return JSON.parse(form_cells(JSON.stringify(fields), JSON.stringify(values), JSON.stringify(set))) as FormCell[];
}

/** 打开时各格里写着的。 */
export function typedOf(cells: FormCell[]): Typed {
  return Object.fromEntries(cells.map((cell) => [cell.id, cell.text]));
}

/** 收成值；没填对的抛出，说明是哪一项。 */
export function formSubmit(fields: FormField[], typed: Typed, set: string[] = []): FormValues {
  const got = JSON.parse(form_submit(JSON.stringify(fields), JSON.stringify(typed), JSON.stringify(set))) as { ok?: FormValues; error?: string };
  if (!got.ok) throw new Error(got.error);
  return got.ok;
}

function Name(props: { label: string; required?: boolean }) {
  return (
    <span class="pfm-l">
      {props.label}
      {props.required && <i>*</i>}
    </span>
  );
}

/** 一行：左边名字，右边是框。「名称」这类不是插件声明的项也用它，和表单对齐。 */
export function FormRow(props: { label: string; required?: boolean; hint?: string; children: ComponentChildren }) {
  return (
    <div class="pfm-r">
      <Name label={props.label} required={props.required} />
      <div class="pfm-c">
        {props.children}
        {props.hint && <small>{props.hint}</small>}
      </div>
    </div>
  );
}

function Secret(props: { cell: FormCell; value: string; onInput: (value: string) => void }) {
  const [shown, setShown] = useState(false);
  return (
    <div class="pfm-s">
      <input
        class="field"
        type={(shown ? "text" : "password") as "text"}
        autoComplete="new-password"
        aria-label={props.cell.label}
        placeholder={props.cell.placeholder}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
      />
      <button type="button" class="ib" tabIndex={-1} onClick={() => setShown(!shown)}>
        <Icon name={shown ? "eyeOff" : "eye"} />
      </button>
    </div>
  );
}

function Control(props: { cell: FormCell; value: string; onChange: (value: string) => void }) {
  const { cell, value, onChange } = props;
  switch (cell.kind) {
    case "bool":
      return <Switch on={value === "true"} label={cell.label} onChange={(on) => onChange(String(on))} />;
    case "choice":
      return (
        <button
          type="button"
          class="btn pickb"
          aria-label={cell.label}
          onClick={(event) =>
            menu(
              event.currentTarget,
              cell.options.map((one) => ({ text: one.label, on: one.value === value, run: () => onChange(one.value) })),
              { min: 160 },
            )
          }
        >
          <span class="tx">{cell.options.find((one) => one.value === value)?.label ?? cell.placeholder}</span>
          <Icon name="down" />
        </button>
      );
    case "secret":
      return <Secret cell={cell} value={value} onInput={onChange} />;
    default:
      return (
        <input
          class="field"
          inputMode={cell.kind === "number" ? "decimal" : undefined}
          aria-label={cell.label}
          placeholder={cell.placeholder}
          value={value}
          onInput={(event) => onChange(event.currentTarget.value)}
        />
      );
  }
}

/** 整张表单。`above`：名字写在框的上面（任务编辑），默认在左边（对话框）。 */
export function PluginForm(props: { cells: FormCell[]; typed: Typed; onChange: (typed: Typed) => void; above?: boolean }) {
  return (
    <div class={`pfm ${props.above ? "above" : ""}`}>
      {props.cells.map((cell) => (
        <FormRow key={cell.id} label={cell.label} required={cell.required} hint={cell.hint}>
          <Control cell={cell} value={props.typed[cell.id] ?? ""} onChange={(value) => props.onChange({ ...props.typed, [cell.id]: value })} />
        </FormRow>
      ))}
    </div>
  );
}

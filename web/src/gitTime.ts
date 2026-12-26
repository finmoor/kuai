// 提交的时间怎么写。
import { tf } from "./i18n";

const two = (n: number) => String(n).padStart(2, "0");

/** 提交列表、找回提交里的一格（同电脑版 recover.rs 的 `when`）：今天、昨天写几点，今年写月日，更早的写年月日。 */
export function when(secs: number): string {
  const at = new Date(secs * 1000);
  const now = new Date();
  const hm = `${two(at.getHours())}:${two(at.getMinutes())}`;
  const day = (date: Date) => Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / 86400000;
  const days = day(now) - day(at);
  if (days === 0) return tf("今天 {hm}", { hm });
  if (days === 1) return tf("昨天 {hm}", { hm });
  const date = `${two(at.getMonth() + 1)}-${two(at.getDate())}`;
  return at.getFullYear() === now.getFullYear() ? `${date} ${hm}` : `${at.getFullYear()}-${date}`;
}

/** 年月日（同电脑版 `format_date`）。 */
export function dayOf(secs: number): string {
  const at = new Date(secs * 1000);
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
}

/** 写全的时间（同电脑版 `format_time`）：年月日、时分。 */
export function stamp(secs: number): string {
  const at = new Date(secs * 1000);
  return `${dayOf(secs)} ${two(at.getHours())}:${two(at.getMinutes())}`;
}

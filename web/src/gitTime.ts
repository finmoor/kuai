// 提交的时间怎么写。
import { tf } from "./i18n";
import { beside, two, wallAt, wallNow } from "./zone";

/** 提交列表、找回提交里的一格（同电脑版 recover.rs 的 `when`）：今天、昨天写几点，今年写月日，更早的写年月日。 */
export function when(secs: number): string {
  const at = wallAt(secs * 1000);
  const now = wallNow();
  const hm = at.hm;
  const days = now.days - at.days;
  if (days === 0) return tf("今天 {hm}", { hm });
  if (days === 1) return tf("昨天 {hm}", { hm });
  const date = `${two(at.month)}-${two(at.day)}`;
  return at.year === now.year ? `${date} ${hm}` : `${at.year}-${date}`;
}

/** 年月日（同电脑版 `format_date`）。 */
export function dayOf(secs: number): string {
  const at = wallAt(secs * 1000);
  return `${at.year}-${two(at.month)}-${two(at.day)}`;
}

/** 写全的时间（同电脑版 `format_time`）：年月日、时分。 */
export function stamp(secs: number): string {
  return `${dayOf(secs)} ${wallAt(secs * 1000).hm}`;
}

/** 同上，主机的钟不一样时附上。 */
export function bothStamp(secs: number): string {
  return beside(stamp(secs), secs);
}

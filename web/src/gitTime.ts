// 提交的时间怎么写（提交列表、详情、确认框里列的提交共用）。

/** 提交的时间：今天写几点，今年写月日，更早的写年月日。 */
export function when(secs: number): string {
  const at = new Date(secs * 1000);
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  const time = `${two(at.getHours())}:${two(at.getMinutes())}`;
  if (at.toDateString() === now.toDateString()) return time;
  const date = `${two(at.getMonth() + 1)}-${two(at.getDate())}`;
  return at.getFullYear() === now.getFullYear() ? `${date} ${time}` : `${at.getFullYear()}-${date}`;
}

/** 提交列表里的时间（同电脑版 `format_time`）：年月日、时分。 */
export function stamp(secs: number): string {
  const at = new Date(secs * 1000);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(at.getHours())}:${two(at.getMinutes())}`;
}

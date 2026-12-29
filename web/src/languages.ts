/** 按选择菜单顺序列出语言，界面和打包脚本共用。 */
export const languages = {
  en: "English",
  "zh-CN": "简体中文",
  "zh-TW": "繁體中文",
  ja: "日本語",
  ko: "한국어",
  es: "Español",
  fr: "Français",
  de: "Deutsch",
} as const;

export type Lang = keyof typeof languages;
export const languageOptions = Object.entries(languages) as [Lang, string][];

export function known(value: string | null): value is Lang {
  return value !== null && Object.hasOwn(languages, value);
}

/** 与 fr_core::i18n::Lang::parse 一致，中文的文字体系优先于地区。 */
export function browserLanguage(code: string): Lang {
  const [base, region] = code.trim().toLowerCase().split(/[-_.@]/);
  if (base === "zh") return ["hant", "tw", "hk", "mo"].includes(region) ? "zh-TW" : "zh-CN";
  return known(base) ? base : "en";
}

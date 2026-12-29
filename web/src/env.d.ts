declare module "virtual:translations" {
  const tables: Record<Exclude<import("./languages").Lang, "zh-CN">, Record<string, string>>;
  export default tables;
}

/** 版本号（工作区 Cargo.toml 里的），打包时写进来。 */
declare const __VERSION__: string;

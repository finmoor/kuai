declare module "virtual:english" {
  const table: Record<string, string>;
  export default table;
}

/** 版本号（工作区 Cargo.toml 里的），打包时写进来。 */
declare const __VERSION__: string;

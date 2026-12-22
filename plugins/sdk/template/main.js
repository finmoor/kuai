// 插件的代码。kuai.js 是 SDK，原样留着，不要改。
"use strict";

const { serve, settings } = require("./kuai.js");

serve({
  // 点了清单里的命令。target 是点的那个会话、文件或仓库；回 message 提示一句，回 copy 复制，回 url 打开网址
  "command.run"({ target }) {
    return { message: `${settings.greeting}，${target.name || target.path}` };
  },
});

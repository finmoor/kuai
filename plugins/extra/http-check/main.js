// 任务种类：看一个网址正不正常。这里只说运行什么；去访问的是 check.js，在任务自己的终端里运行，看得到经过。
"use strict";

const path = require("node:path");

const { codes, fail, serve } = require("./kuai.js");

serve({
  "job.plan"({ values, by }) {
    if (!URL.canParse(values.url) || !/^https?:$/.test(new URL(values.url).protocol)) {
      throw fail(`网址应以 http:// 或 https:// 开头：${values.url}`, { code: codes.BAD_PARAMS, en: `The URL must start with http:// or https://: ${values.url}` });
    }
    return {
      argv: [process.execPath, path.join(__dirname, "check.js")],
      // 不写在参数里：网址里可能带着口令，参数同一台主机上谁都看得到
      env: { HTTP_CHECK: JSON.stringify({ ...values, lang: by.lang }), NODE_USE_ENV_PROXY: "1" },
    };
  },
});

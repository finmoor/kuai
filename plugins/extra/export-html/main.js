// 导出：把对话写成一个网页文件（page.js）。
"use strict";

const { serve } = require("./kuai.js");
const { page } = require("./page.js");

serve({ "export.render": (ask) => ({ text: page(ask) }) });

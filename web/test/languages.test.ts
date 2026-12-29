import assert from "node:assert/strict";
import { test } from "node:test";
import { browserLanguage, known, languageOptions } from "../src/languages.ts";

test("saved language keys match the choices and resolve to themselves", () => {
  assert.equal(languageOptions[0][0], "en");
  for (const [code, label] of languageOptions) {
    assert.ok(label && known(code));
    assert.equal(browserLanguage(code), code);
  }
  for (const invalid of [null, "", "system", "toString", "fr-CA", "xx"]) {
    assert.equal(known(invalid), false);
  }
});

test("Chinese script takes precedence over region", () => {
  for (const code of ["zh", "zh-CN", "zh-SG", "zh-Hans-HK"]) {
    assert.equal(browserLanguage(code), "zh-CN", code);
  }
  for (const code of ["zh-TW", "zh-hk", "zh-MO", "zh-Hant", "zh-Hant-CN", "zh_TW.UTF-8"]) {
    assert.equal(browserLanguage(code), "zh-TW", code);
  }
});

test("regional variants use their base language and unsupported locales use English", () => {
  for (const [code, expected] of Object.entries({
    "en-GB": "en", "ja-JP": "ja", "ko-KR": "ko", "es-419": "es",
    "fr-CA": "fr", "de-AT": "de", "it-IT": "en", "esoteric": "en",
  })) {
    assert.equal(browserLanguage(code), expected, code);
  }
});

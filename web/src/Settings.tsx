// 网页端自己的设置：都存在这个浏览器里。主机上的设置（代理、预设这些）在电脑版里改。
import { signal } from "@preact/signals";
import { useState } from "preact/hooks";
import { logout, rename, type Me } from "./api";
import { core_version } from "./core/fr_web";
import { Icon } from "./icons";
import { lang, setLang, t, tf } from "./i18n";
import { canNotify, notifying, setNotifying } from "./notify";
import { go, handshake } from "./state";
import { setTheme, theme, type Theme } from "./theme";
import { clock, fail, Switch } from "./ui";

/** 浏览器说「可以装成应用」时给的事件：留着，点「安装」时用。 */
interface InstallPrompt extends Event {
  prompt(): Promise<void>;
}

const installer = signal<InstallPrompt | null>(null);
window.addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  installer.value = event as InstallPrompt;
});
window.addEventListener("appinstalled", () => (installer.value = null));

const SIZES = [12, 13, 14, 15, 16, 18, 20];

export function SettingsPage(props: { me: Me }) {
  const { me } = props;
  const [name, setName] = useState(me.browser.name);
  const [size, setSize] = useState(Number(localStorage.getItem("kuai.term.size")) || 14);
  const themes: [Theme, string][] = [
    ["system", t("跟随系统")],
    ["light", t("浅色")],
    ["dark", t("深色")],
  ];
  const shook = handshake();
  return (
    <div class="chat">
      <div class="list set">
        <h3>
          <button class="ib back" title={t("返回")} onClick={() => go("/")}>
            <Icon name="left" />
          </button>
          {t("设置")}
        </h3>
        <h5>{t("外观")}</h5>
        <div class="grp-c">
          <div class="it">
            <div class="tx">{t("主题")}</div>
            <span class="seg">
              {themes.map(([id, label]) => (
                <button key={id} class={theme.value === id ? "on" : ""} onClick={() => setTheme(id)}>
                  {label}
                </button>
              ))}
            </span>
          </div>
          <div class="it">
            <div class="tx">{t("界面语言")}</div>
            <span class="seg">
              <button class={lang.value === "zh-CN" ? "on" : ""} onClick={() => setLang("zh-CN")}>
                中文
              </button>
              <button class={lang.value === "en" ? "on" : ""} onClick={() => setLang("en")}>
                English
              </button>
            </span>
          </div>
          <div class="it">
            <div class="tx">
              {t("终端字号")}
              <span>{t("重新打开终端后生效。")}</span>
            </div>
            <select
              class="field sm"
              value={size}
              onChange={(event) => {
                const next = Number(event.currentTarget.value);
                setSize(next);
                localStorage.setItem("kuai.term.size", String(next));
              }}
            >
              {SIZES.map((one) => (
                <option key={one} value={one}>
                  {one}
                </option>
              ))}
            </select>
          </div>
        </div>

        <h5>{t("通知")}</h5>
        <div class="grp-c">
          <div class="it">
            <div class="tx">
              {t("会话待查看时发送浏览器通知")}
              <span>{t("等待确认、提问、出错时通知；此页面在前台时不通知。")}</span>
            </div>
            <Switch
              on={notifying.value}
              onChange={(on) =>
                void setNotifying(on).then((done) => {
                  if (!done) fail(canNotify() ? t("浏览器未允许此网站发送通知。") : t("此浏览器不支持通知。"));
                })
              }
            />
          </div>
        </div>

        <h5>{t("此浏览器")}</h5>
        <div class="grp-c">
          <div class="it">
            <div class="tx">
              {t("名称")}
              <span>{t("显示在主机的已登录浏览器列表中。")}</span>
            </div>
            <input
              class="field"
              value={name}
              maxLength={60}
              onInput={(event) => setName(event.currentTarget.value)}
              onBlur={() => name.trim() && name !== me.browser.name && void rename(name.trim())}
              onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()}
            />
          </div>
          <div class="it">
            <div class="tx">
              {`${me.user}@${me.host}`}
              <span>{tf("登录有效期至 {time}", { time: clock(me.browser.expires) })}</span>
            </div>
            <button
              class="btn"
              onClick={() => {
                void logout().then(() => location.reload());
              }}
            >
              <Icon name="logout" />
              {t("退出登录")}
            </button>
          </div>
          {installer.value && (
            <div class="it">
              <div class="tx">
                {t("安装为应用")}
                <span>{t("在独立窗口中打开，Ctrl+W、Ctrl+T 等按键可传入终端。")}</span>
              </div>
              <button class="btn" onClick={() => void installer.value?.prompt()}>
                {t("安装")}
              </button>
            </div>
          )}
        </div>

        <h5>{t("关于")}</h5>
        <div class="grp-c">
          <div class="it">
            <div class="tx">Kuai</div>
            <span class="v">{core_version()}</span>
          </div>
          <div class="it">
            <div class="tx">kuaid</div>
            <span class="v">{shook ? `${shook.version} · ${shook.os}` : me.version}</span>
          </div>
        </div>
      </div>
    </div>
  );
}

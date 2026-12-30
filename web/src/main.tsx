import { render } from "preact";
import "./styles.css";
import "./shell.css";
import "./app.css";
import "./chat.css";
import "./talk.css";
import "./lay.css";
import "./log.css";
import "./git.css";
import "./files.css";
import "./ssh.css";
import { startClock } from "./HostClock";
import { Login } from "./Login";
import { Shell } from "./Shell";
import { account, start } from "./state";
import { applyLook, applyTheme } from "./theme";

function App() {
  const state = account.value;
  if (state.phase === "loading") return <div class="login" />;
  if (state.phase === "guest") return <Login guest={state.guest} />;
  return <Shell me={state.me} />;
}

applyTheme();
applyLook();
render(<App />, document.getElementById("app")!);
void start().then(startClock);

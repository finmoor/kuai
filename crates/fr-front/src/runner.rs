//! 运行环境（插件清单里的 `[[runner]]`）在界面里怎么列、怎么选、怎么写：新建会话、预设、定时任务里选，会话、
//! 归档、一次运行上标出来。三端共用。
//!
//! 选到哪了是 `Option<Filling>`：没动过是 None，照预设的；编号空着是在主机上运行。存、发的时候才收成
//! [`Picked`]（[`Runners::pick`]）。

use std::collections::BTreeMap;

use fr_core::form::{self, Values};
use fr_core::i18n::{tr, trc};
use fr_core::offers::{self, Offer};
use fr_core::preset::{self, Preset};
use fr_core::program::Program;
use fr_core::runners::{self, Knot, Picked};
use fr_core::tf;
use serde::Serialize;

use crate::board::Board;
use crate::form::FormCell;
use crate::task_edit::{Filling, KindMark, named};

/// 运行环境的图标：插件没给的画它
const ICON: &str = "container";

/// 一台主机上有哪些运行环境。
pub struct Runners {
    kinds: runners::Kinds,
    /// 插件带来的图标：「插件/编号」→ SVG
    icons: BTreeMap<String, String>,
    /// 哪台主机：插件停用了的，名字从那里问
    machine: String,
}

/// 能选的一种。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RunnerChoice {
    /// 「插件/编号」；空的是主机
    pub key: String,
    pub name: String,
    pub mark: KindMark,
    /// 插件停用、卸载了
    pub gone: bool,
}

/// 「运行环境」这一项画什么。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RunnerLook {
    /// 有没有这一项：主机上没有运行环境、也没选着的没有
    pub shown: bool,
    pub choices: Vec<RunnerChoice>,
    /// 现在选着哪一种，同 [`RunnerChoice::key`]
    pub key: String,
    /// 预设选的是哪一种：改选回它，就是照预设（`now` 是 None）
    pub own: String,
    pub name: String,
    pub mark: KindMark,
    /// 这一个是哪个：`node:22-bookworm`；没填、没有要填的是空的
    pub label: String,
    /// 按钮上写的：「Docker 容器 · node:22-bookworm」
    pub text: String,
    /// 填了的都写上
    pub tip: String,
    pub cells: Vec<FormCell>,
    /// 只能在主机上运行的原因；空的能选
    pub blocked: String,
    /// 选着，但放不进去：在改好以前不能存、不能开始
    pub problem: String,
    /// 没填对的：哪里不对、哪一格。开始、保存时才说
    pub missing: String,
    pub missing_at: String,
    /// 里面看得到主机上的哪些地方；在主机上运行的是空的
    pub note: String,
    /// 带来它的插件
    pub plugin: String,
    /// 插件停用、卸载了
    pub gone: bool,
}

/// 标在会话、归档、预设、任务上的：在哪种运行环境里、哪一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RunnerMark {
    pub mark: KindMark,
    pub name: String,
    /// `node:22-bookworm`；没有的是空的
    pub label: String,
    pub tip: String,
    /// 「插件/编号」
    pub key: String,
    pub plugin: String,
}

/// 放进去运行的是什么。
#[derive(Debug, Clone, Copy)]
pub enum Runs<'a> {
    /// 只开 shell：只能在主机上
    Shell,
    /// 照这个预设
    Preset(&'a Preset),
    /// 正在编辑的命令和「继续上次的对话」的命令（没有的空着）
    Command { line: &'a str, resume: &'a str },
    /// 从右键菜单在后台运行的命令：不经终端，只能在主机上
    Background,
    /// 任务里的命令：在里面的 shell 中运行，怎么写都行
    Any,
}

impl Runs<'_> {
    /// 放不进去的：说的是哪条命令、为什么。
    fn knot(&self, windows: bool) -> Option<(String, Knot)> {
        match self {
            Runs::Shell | Runs::Background | Runs::Any => None,
            Runs::Preset(one) => {
                let (_, knot) = preset::knot(&one.run(), None, windows)?;
                let name = one.shown_name(false);
                Some((tf!("「{name}」的命令", name), knot))
            }
            Runs::Command { line, resume } => {
                let resume = Some(resume.trim()).filter(|line| !line.is_empty());
                preset::knot(line, resume, windows)
            }
        }
    }
}

/// 命令为什么只能在主机上运行；放得进去的是空的。
pub fn only_host(runs: &Runs, windows: bool) -> String {
    match (runs, runs.knot(windows)) {
        (Runs::Shell, _) => tr("未选预设时仅打开 shell，只能在主机上运行。").to_string(),
        (Runs::Background, _) => tr("在后台运行的命令只能在主机上运行。").to_string(),
        (_, Some((whose, knot))) => {
            tf!("{reason}，只能在主机上运行。", reason = knot.said(&whose))
        }
        _ => String::new(),
    }
}

/// 在主机上的哪个目录里运行。
#[derive(Debug, Clone, Copy)]
pub enum Spot<'a> {
    /// 现成的目录
    Dir(&'a str),
    /// 开始时新建的工作树
    Tree,
    /// 主机的临时目录
    Temp,
    /// 任务自己的目录
    Task,
    /// 任务选的仓库
    Repo,
    /// 还不知道是哪个（编辑预设时）
    Any,
}

impl Spot<'_> {
    fn text(&self) -> &str {
        match self {
            Spot::Dir(dir) => dir,
            Spot::Tree => trc("可访问", "新工作树"),
            Spot::Temp => trc("可访问", "临时目录"),
            Spot::Task => trc("可访问", "任务目录"),
            Spot::Repo => trc("可访问", "仓库目录"),
            Spot::Any => trc("可访问", "工作目录"),
        }
    }
}

/// 里面看得到主机上的哪些地方：工作目录、程序的配置目录（`config` 是预设填的，空的是默认的）。`home`：主机的
/// 主目录。
pub fn reach(
    spot: Spot,
    program: Option<Program>,
    config: &str,
    home: &str,
    windows: bool,
) -> String {
    let spell = |path: &str| fr_core::dir::spell(path, home, windows);
    let config = program.map(|program| match (config.trim(), program.config_dir) {
        ("", Some(dir)) => spell(&format!("~/{dir}")),
        ("", None) => tf!("{program} 的配置", program = program.name),
        (config, _) => spell(config),
    });
    let spot = match spot {
        Spot::Dir(dir) => spell(dir),
        spot => spot.text().to_string(),
    };
    let seen: Vec<String> = std::iter::once(spot).chain(config).collect();
    tf!("可访问 {places}", places = seen.join(tr("、")))
}

/// 新建会话页的「运行环境」：`preset` 是选着的预设（没有的只开 shell），`now` 是填到哪了，`dir` 是仓库、目录
/// （空的是临时目录），`tree`：开在新工作树里。
pub fn look_new(
    board: &Board,
    preset: Option<&Preset>,
    now: Option<&Filling>,
    dir: &str,
    tree: bool,
) -> RunnerLook {
    let (home, windows) = (board.home(), board.windows());
    let spot = match dir {
        _ if tree => Spot::Tree,
        "" => Spot::Temp,
        _ => Spot::Dir(dir),
    };
    let (runs, own, reach) = match preset {
        None => (Runs::Shell, None, String::new()),
        Some(preset) => (
            Runs::Preset(preset),
            preset.runner.as_ref(),
            reach(spot, preset.program(), &preset.home, home, windows),
        ),
    };
    Runners::of(board.machine()).look(now, own, &runs, &reach, windows)
}

/// 新建的会话开在哪个运行环境里：这次选的，没动过的照预设；只开 shell 的在主机上。没填对的说是哪一项。
pub fn pick_new(
    board: &Board,
    preset: Option<&Preset>,
    now: Option<&Filling>,
) -> Result<Option<Picked>, String> {
    let Some(preset) = preset else {
        return Ok(None);
    };
    let own = Runners::of(board.machine()).pick(now, preset.runner.as_ref())?;
    Ok(runners::chosen(own.as_ref(), preset.runner.as_ref()))
}

/// 换了预设，选过的还留不留：两边有一个自己定了运行环境，就照新的那个；都没有的留着。
pub fn kept(now: Option<Filling>, was: Option<&Picked>, new: Option<&Picked>) -> Option<Filling> {
    let set = |one: Option<&Picked>| runners::chosen(None, one).is_some();
    now.filter(|_| !set(was) && !set(new))
}

/// 任务上存着的 `old` 没动过：原样留着，不照预设重新算（「在主机上运行」在预设没选运行环境时也留着）。
pub fn untouched<'a>(now: Option<&Filling>, old: Option<&'a Picked>) -> Option<&'a Picked> {
    old.filter(|old| now == Some(&Filling::from(*old)))
}

impl Runners {
    /// 主机 `machine`（机器标识）上的。
    pub fn of(machine: &str) -> Runners {
        Runners {
            machine: machine.to_string(),
            ..Runners::with(offers::anywhere(machine, "runner"))
        }
    }

    pub fn with(offers: Vec<Offer>) -> Runners {
        let icons = (offers.iter())
            .filter(|one| !one.icon.is_empty())
            .map(|one| (one.key(), one.icon.clone()))
            .collect();
        let kind = |one: Offer| runners::Kind {
            key: one.key(),
            name: one.shown().to_string(),
            fields: one.fields,
        };
        Runners {
            kinds: runners::Kinds {
                runners: offers.into_iter().map(kind).collect(),
            },
            icons,
            machine: String::new(),
        }
    }

    /// 主机上现在有没有 `key`（「插件/编号」）。
    pub fn has(&self, key: &str) -> bool {
        self.kinds.get(key).is_some()
    }

    fn icon(&self, key: &str) -> KindMark {
        match (key, self.icons.get(key)) {
            ("", _) => named("monitor"),
            (_, None) => named(ICON),
            (_, Some(svg)) => KindMark {
                name: String::new(),
                svg: svg.clone(),
            },
        }
    }

    fn name(&self, key: &str) -> String {
        if key.is_empty() {
            return tr("主机").to_string();
        }
        (self.kinds.get(key).map(|kind| kind.name.clone()))
            .or_else(|| offers::name_of(&self.machine, "runner", key))
            .unwrap_or_else(|| key.to_string())
    }

    /// 是哪一个：插件包好以后给的那句；还没包过的写必填的几样。
    fn label(&self, picked: &Picked) -> String {
        if !picked.label.is_empty() {
            return picked.label.clone();
        }
        let kind = self.kinds.get(&picked.runner);
        (kind.into_iter().flat_map(|kind| &kind.fields))
            .filter(|field| field.required)
            .map(|field| form::value_text(field, picked.values.get(&field.id)))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// 标在会话、预设这些上的；在主机上运行的没有。
    pub fn mark(&self, picked: Option<&Picked>) -> Option<RunnerMark> {
        let picked = runners::chosen(None, picked)?;
        let name = self.name(&picked.runner);
        let label = self.label(&picked);
        let tip = match self.kinds.get(&picked.runner) {
            Some(_) if !picked.values.is_empty() => self.kinds.text(&picked),
            _ if label.is_empty() || label == name => name.clone(),
            _ => format!("{name} · {label}"),
        };
        Some(RunnerMark {
            mark: self.icon(&picked.runner),
            // 插件没给别的，写的就是名字
            label: match label == name {
                true => String::new(),
                false => label,
            },
            name,
            tip,
            plugin: picked.plugin().to_string(),
            key: picked.runner,
        })
    }

    /// 「运行环境」这一项。`now` 是填到哪了，`preset` 是预设选的；`runs` 是要放进去的，`reach` 是里面看得到
    /// 主机上的哪些地方（[`reach`]）。
    pub fn look(
        &self,
        now: Option<&Filling>,
        preset: Option<&Picked>,
        runs: &Runs,
        reach: &str,
        windows: bool,
    ) -> RunnerLook {
        let own = (preset.map(|preset| preset.runner.clone())).unwrap_or_default();
        let now = match (runs, now) {
            (Runs::Shell, _) => Filling::default(),
            (_, Some(now)) => now.clone(),
            (_, None) => preset.map(Filling::from).unwrap_or_default(),
        };
        let kind = self.kinds.get(&now.key);
        let fields = kind.map(|kind| kind.fields.as_slice()).unwrap_or_default();
        let cells: Vec<FormCell> = (form::cells(fields, &now.values, &[]).into_iter())
            .map(FormCell::from)
            .collect();
        let inside = !now.key.is_empty();
        let picked = Picked {
            runner: now.key.clone(),
            values: now.now(&cells),
            label: String::new(),
        };
        let mark = self.mark(Some(&picked)).unwrap_or_else(|| RunnerMark {
            mark: self.icon(""),
            name: self.name(""),
            tip: self.name(""),
            ..RunnerMark::default()
        });
        let gone = inside && kind.is_none();
        let wrong = (fields.iter()).find_map(|field| {
            let one = std::slice::from_ref(field);
            let err = match &now.typed {
                Some(typed) => form::submit(one, typed, &[]).err(),
                None => form::check(one, &form::declared(one, &now.values)).err(),
            };
            err.map(|err| (err, field.id.clone()))
        });
        let (missing, missing_at) = wrong.unwrap_or_default();
        let known = (self.kinds.runners.iter()).map(|kind| kind.key.as_str());
        let choices = std::iter::once("")
            .chain(known)
            .chain(gone.then_some(now.key.as_str()))
            .map(|key| RunnerChoice {
                name: self.name(key),
                mark: self.icon(key),
                gone: gone && key == now.key,
                key: key.to_string(),
            })
            .collect();
        let problem = match (runs, runs.knot(windows)) {
            _ if !inside => String::new(),
            (Runs::Background, _) => only_host(runs, windows),
            (_, Some((whose, knot))) => knot.refused(&whose),
            _ => String::new(),
        };
        RunnerLook {
            shown: inside || !self.kinds.runners.is_empty(),
            choices,
            text: match mark.label.is_empty() {
                true => mark.name.clone(),
                false => format!("{} · {}", mark.name, mark.label),
            },
            name: mark.name,
            mark: mark.mark,
            label: mark.label,
            tip: mark.tip,
            cells,
            blocked: only_host(runs, windows),
            problem,
            missing,
            missing_at,
            note: match inside {
                true => reach.to_string(),
                false => String::new(),
            },
            plugin: mark.plugin,
            gone,
            own,
            key: now.key,
        }
    }

    /// 收成要存、要发的。没动过、和预设一样的是 None；预设选了、这里改成主机的，是编号空着的那一个。没填对的
    /// 说是哪一项。插件不在的原样留着。
    pub fn pick(
        &self,
        now: Option<&Filling>,
        preset: Option<&Picked>,
    ) -> Result<Option<Picked>, String> {
        let preset = runners::chosen(None, preset);
        let Some(now) = now else {
            return Ok(None);
        };
        if now.key.is_empty() {
            return Ok(preset.map(|_| Picked::none()));
        }
        let values: Values = match (self.kinds.get(&now.key), &now.typed) {
            (Some(kind), Some(typed)) => form::submit(&kind.fields, typed, &[])?,
            (kind, _) => {
                kind.map_or(Ok(()), |kind| form::check(&kind.fields, &now.values))?;
                now.values.clone()
            }
        };
        let same = (preset.as_ref())
            .is_some_and(|preset| preset.runner == now.key && preset.values == values);
        Ok((!same).then(|| Picked {
            runner: now.key.clone(),
            values,
            label: String::new(),
        }))
    }
}

/// 程序 `program` 在运行环境里能不能开成对话；不能的说为什么。
pub fn no_chat(program: Option<Program>) -> String {
    match program {
        Some(program) if program.chat.as_ref().is_some_and(|chat| !chat.inside) => {
            tf!(
                "{program} 在运行环境中只能在终端里使用",
                program = program.name
            )
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::i18n::{Lang, scoped};

    fn runners() -> Runners {
        let offer = |text: &str| serde_json::from_str::<Offer>(text).unwrap();
        Runners::with(vec![
            offer(
                r#"{"plugin":"docker-runner","id":"docker","name":"Docker 容器","name_en":"Docker container",
                "icon":"<svg/>","kind":"runner","fields":[
                {"id":"image","label":"镜像","kind":"text","required":true,"example":"node:22"},
                {"id":"network","label":"网络","kind":"text"}]}"#,
            ),
            offer(r#"{"plugin":"limits","id":"mem","name":"内存上限","kind":"runner"}"#),
        ])
    }

    fn picked(runner: &str, image: &str) -> Picked {
        Picked {
            runner: runner.into(),
            values: match image {
                "" => Values::new(),
                image => [("image".to_string(), image.into())].into(),
            },
            label: String::new(),
        }
    }

    const CLAUDE: Runs = Runs::Command {
        line: "claude",
        resume: "",
    };

    fn typed(key: &str, cells: &[(&str, &str)]) -> Filling {
        Filling {
            key: key.into(),
            values: Values::new(),
            typed: Some(
                (cells.iter())
                    .map(|(id, text)| (id.to_string(), text.to_string()))
                    .collect(),
            ),
        }
    }

    #[test]
    fn 没动过照预设_改成主机_改成别的() {
        let _zh = scoped(Some(Lang::Zh));
        let all = runners();
        let preset = picked("docker-runner/docker", "node:22");
        let look = |now: Option<&Filling>, preset: Option<&Picked>| {
            all.look(now, preset, &CLAUDE, "可访问 ~/a", false)
        };
        // 照预设
        let one = look(None, Some(&preset));
        assert!(one.shown);
        assert_eq!(one.text, "Docker 容器 · node:22");
        assert_eq!(one.tip, "Docker 容器 · 镜像 node:22");
        assert_eq!((one.note.as_str(), one.gone), ("可访问 ~/a", false));
        assert_eq!(one.mark.svg, "<svg/>");
        assert_eq!(one.cells.len(), 2);
        assert_eq!(all.pick(None, Some(&preset)), Ok(None));
        // 改成主机：说明了不用
        let host = Filling::default();
        let one = look(Some(&host), Some(&preset));
        assert_eq!((one.key.as_str(), one.text.as_str()), ("", "主机"));
        assert_eq!((one.mark.name.as_str(), one.note.as_str()), ("monitor", ""));
        assert_eq!(
            all.pick(Some(&host), Some(&preset)),
            Ok(Some(Picked::none()))
        );
        assert_eq!(all.pick(Some(&host), None), Ok(None));
        // 换镜像；换回来和预设一样
        let other = typed(
            "docker-runner/docker",
            &[("image", "node:24"), ("network", "")],
        );
        assert_eq!(look(Some(&other), Some(&preset)).label, "node:24");
        assert_eq!(
            all.pick(Some(&other), Some(&preset)),
            Ok(Some(picked("docker-runner/docker", "node:24")))
        );
        let same = typed("docker-runner/docker", &[("image", "node:22")]);
        assert_eq!(all.pick(Some(&same), Some(&preset)), Ok(None));
        assert_eq!(all.pick(Some(&same), None), Ok(Some(preset)));
        // 必填的没填
        let empty = typed("docker-runner/docker", &[]);
        let one = look(Some(&empty), None);
        assert_eq!(one.text, "Docker 容器");
        assert_eq!(
            (one.missing.as_str(), one.missing_at.as_str()),
            ("请填写「镜像」", "image")
        );
        assert_eq!(all.pick(Some(&empty), None), Err("请填写「镜像」".into()));
        // 没有要填的
        let bare = typed("limits/mem", &[]);
        let one = look(Some(&bare), None);
        assert_eq!(
            (one.text.as_str(), one.mark.name.as_str()),
            ("内存上限", ICON)
        );
        assert_eq!(
            all.pick(Some(&bare), None),
            Ok(Some(picked("limits/mem", "")))
        );
    }

    #[test]
    fn 放不进去的写明原因() {
        let _zh = scoped(Some(Lang::Zh));
        let all = runners();
        let inside = typed("docker-runner/docker", &[("image", "node:22")]);
        let look = |now: Option<&Filling>, runs: Runs| all.look(now, None, &runs, "", false);
        let knotted = Runs::Command {
            line: "npm ci && npm test",
            resume: "",
        };
        let one = look(None, knotted);
        assert_eq!(one.blocked, "命令含「&&」，只能在主机上运行。");
        assert_eq!(one.problem, "");
        assert_eq!(
            look(Some(&inside), knotted).problem,
            "命令含「&&」，无法在运行环境中运行。可将命令写入脚本。"
        );
        let resume = Runs::Command {
            line: "claude",
            resume: "claude -c | tee x",
        };
        assert_eq!(
            look(None, resume).blocked,
            "「继续上次的对话」中的命令含「|」，只能在主机上运行。"
        );
        // 只开 shell：选过的不算
        let one = look(Some(&inside), Runs::Shell);
        assert_eq!((one.key.as_str(), one.problem.as_str()), ("", ""));
        assert_eq!(one.blocked, "未选预设时仅打开 shell，只能在主机上运行。");
        assert_eq!(look(Some(&inside), Runs::Any).blocked, "");
        let preset: Preset = serde_json::from_value(serde_json::json!({
            "id": "custom-dev", "name": "开发服务器", "command": "npm run db; npm run dev"
        }))
        .unwrap();
        assert_eq!(
            only_host(&Runs::Preset(&preset), false),
            "「开发服务器」的命令含「;」，只能在主机上运行。"
        );
    }

    #[test]
    fn 插件不在了的照样列着_标得出来() {
        let _zh = scoped(Some(Lang::Zh));
        let all = runners();
        let gone = picked("old-box/vm", "x");
        let one = all.look(None, Some(&gone), &CLAUDE, "", false);
        assert!(one.shown && one.gone);
        assert_eq!(
            (one.name.as_str(), one.plugin.as_str()),
            ("old-box/vm", "old-box")
        );
        assert_eq!(one.choices.len(), 4);
        assert!(one.choices[3].gone);
        let kept = Filling::from(&gone);
        assert_eq!(all.pick(Some(&kept), None), Ok(Some(gone.clone())));
        // 会话上：写插件给过的那句
        let ran = Picked {
            label: "x:1".into(),
            ..gone
        };
        let mark = all.mark(Some(&ran)).unwrap();
        assert_eq!(
            (mark.label.as_str(), mark.tip.as_str()),
            ("x:1", "old-box/vm · x:1")
        );
        assert_eq!(all.mark(Some(&Picked::none())), None);
        assert_eq!(all.mark(None), None);
        // 一种也没有、没选着的没有这一项
        let none = Runners::with(Vec::new());
        assert!(!none.look(None, None, &CLAUDE, "", false).shown);
    }

    #[test]
    fn 换了预设_选过的留不留() {
        let now = || Some(typed("limits/mem", &[]));
        let set = picked("docker-runner/docker", "node:22");
        assert_eq!(kept(now(), None, None), now());
        assert_eq!(kept(now(), None, Some(&set)), None);
        assert_eq!(kept(now(), Some(&set), None), None);
        assert_eq!(kept(now(), Some(&Picked::none()), None), now());
    }

    #[test]
    fn 看得到哪些地方() {
        let _zh = scoped(Some(Lang::Zh));
        let claude = Program::by_id("claude");
        let at = |spot, program, config| reach(spot, program, config, "/home/me", false);
        let here = Spot::Dir("/home/me/webapp");
        assert_eq!(at(here, claude, ""), "可访问 ~/webapp、~/.claude");
        assert_eq!(
            at(Spot::Tree, claude, "~/.claude-two"),
            "可访问 新工作树、~/.claude-two"
        );
        assert_eq!(
            at(here, Program::by_id("opencode"), ""),
            "可访问 ~/webapp、OpenCode 的配置"
        );
        assert_eq!(at(here, None, ""), "可访问 ~/webapp");
        // Windows 主机：几处写法一样
        let here = Spot::Dir("C:/Users/me/webapp");
        assert_eq!(
            reach(here, claude, "c:/users/me/work", r"C:\Users\me", true),
            r"可访问 ~\webapp、~\work"
        );
    }

    #[test]
    fn 里面能不能开成对话() {
        let _zh = scoped(Some(Lang::Zh));
        assert_eq!(no_chat(Program::by_id("claude")), "");
        assert_eq!(
            no_chat(Program::by_id("opencode")),
            "OpenCode 在运行环境中只能在终端里使用"
        );
        assert_eq!(no_chat(None), "");
    }
}

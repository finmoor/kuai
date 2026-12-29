//! 模型的编号和名字。程序把思考深度写在模型的编号里（`gemini-4-neon-low`），画面和设置里写的是名字
//! （`Gemini Neon (Low)`、`Gemini Neon · low`）：这里拆开、对上。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];
const THREE: &[&str] = &["low", "medium", "high"];
const FOUR: &[&str] = &["low", "medium", "high", "xhigh"];

/// 1.6.4 列出来的。问不到时用它；问到过的（`models.json`）在它前面。
const BUILTIN: [(&str, &str, &[&str]); 8] = [
    ("gemini-4-neon", "Gemini Neon", FOUR),
    ("gemini-4-carbon", "Gemini Carbon", THREE),
    ("gemini-helium", "Gemini Helium", FOUR),
    ("gemini-4-hydrogen", "Gemini Hydrogen", FOUR),
    ("gemini-pro-orchestrator-neon", "Orchestrator (Neon)", &[]),
    ("gemini-pro-orchestrator", "Orchestrator (Carbon)", &[]),
    ("claude-opus-5-5", "Claude Opus 5.5", THREE),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5", THREE),
];

/// 一个模型，和它能选的几档思考深度。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub efforts: Vec<String>,
}

fn builtin() -> Vec<Known> {
    BUILTIN
        .map(|(id, name, efforts)| Known {
            id: id.into(),
            name: name.into(),
            efforts: efforts.iter().map(|one| one.to_string()).collect(),
        })
        .to_vec()
}

fn rank(effort: &str) -> Option<usize> {
    EFFORTS.iter().position(|one| *one == effort)
}

/// `gemini-4-neon-low` → `("gemini-4-neon", "low")`；没写深度的后一个是空的。
pub fn split(id: &str) -> (&str, &str) {
    match id.rsplit_once('-') {
        Some((model, effort)) if !model.is_empty() && rank(effort).is_some() => (model, effort),
        _ => (id, ""),
    }
}

/// `Gemini Neon (Low)` → `("Gemini Neon", "low")`；括号里不是深度的（`Orchestrator (Neon)`）整个是名字。
pub fn split_name(text: &str) -> (&str, String) {
    let found = (text.strip_suffix(')'))
        .and_then(|text| text.rsplit_once(" ("))
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, effort)| (name, effort.to_ascii_lowercase()));
    match found {
        Some((name, effort)) if rank(&effort).is_some() => (name, effort),
        _ => (text, String::new()),
    }
}

/// 一档一个的清单（`agy models`）→ 一个模型一项，带着能选的几档。
pub fn group(listed: &Value) -> Vec<Known> {
    let mut found: Vec<Known> = Vec::new();
    for one in listed.as_array().into_iter().flatten() {
        let id = one["id"].as_str().unwrap_or_default();
        let (model, effort) = split(id);
        if model.is_empty() {
            continue;
        }
        let at = match found.iter().position(|known| known.id == model) {
            Some(at) => at,
            None => {
                let name = (one["name"].as_str()).filter(|name| !name.is_empty());
                found.push(Known {
                    id: model.into(),
                    name: split_name(name.unwrap_or(model)).0.into(),
                    efforts: Vec::new(),
                });
                found.len() - 1
            }
        };
        if !effort.is_empty() {
            found[at].efforts.push(effort.into());
        }
    }
    for one in &mut found {
        one.efforts.sort_by_key(|effort| rank(effort));
    }
    found
}

/// 知道的模型：问到过的，没问到过的是内置的那份。
#[derive(Default)]
pub struct Models {
    asked: Mutex<Option<Arc<Vec<Known>>>>,
}

/// 上次问到的存在插件的数据目录里：重起以后画面上的名字还对得上编号。
fn store() -> Option<PathBuf> {
    Some(crate::data()?.join("models.json"))
}

fn load(path: &Path) -> Vec<Known> {
    let kept = (std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok());
    (kept.into_iter().flatten())
        .filter_map(|one| serde_json::from_value(one).ok())
        .collect()
}

impl Models {
    /// 问到过的；没问到过的是空的。
    fn asked(&self) -> Arc<Vec<Known>> {
        let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        (asked.get_or_insert_with(|| Arc::new(store().map_or(Vec::new(), |path| load(&path)))))
            .clone()
    }

    pub fn known(&self) -> Vec<Known> {
        let asked = self.asked();
        match asked.is_empty() {
            true => builtin(),
            false => asked.to_vec(),
        }
    }

    /// 记下问到的。
    pub fn learn(&self, models: &[Known]) {
        if models.is_empty() || *self.asked() == models {
            return;
        }
        *self.asked.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(models.to_vec()));
        let Some(path) = store() else {
            return;
        };
        let text = serde_json::to_vec(models).map_err(std::io::Error::from);
        if let Err(err) = text.and_then(|text| std::fs::write(path, text)) {
            eprintln!("Could not save model list: {err}");
        }
    }

    /// 照现在知道的对编号。
    pub fn names(&self) -> Names {
        Names(self.asked())
    }
}

/// 画面上的名字 → 编号。
#[derive(Default)]
pub struct Names(Arc<Vec<Known>>);

impl Names {
    fn find(&self, wanted: impl Fn(&str) -> bool) -> Option<&str> {
        let asked = self.0.iter().map(|one| (&*one.id, &*one.name));
        let kept = BUILTIN.iter().map(|(id, name, _)| (*id, *name));
        (asked.chain(kept))
            .find(|(_, name)| wanted(name))
            .map(|(id, _)| id)
    }

    /// 对不上的照画面上的字。
    pub fn id(&self, name: &str) -> String {
        // 编排模式里没写做计划的是哪个
        if name == "Orchestrator" {
            return self.orchestrator("");
        }
        self.find(|one| one == name).unwrap_or(name).to_string()
    }

    /// 编排模式。`plans` 是里面做计划的那个模型的名字。
    pub fn orchestrator(&self, plans: &str) -> String {
        let short = plans.rsplit(' ').next().unwrap_or_default();
        let whole = format!("Orchestrator ({short})");
        (self.find(|name| name == whole))
            .or_else(|| self.find(|name| name.starts_with("Orchestrator")))
            .unwrap_or("Orchestrator")
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 编号和名字_思考深度拆开_画面上的名字对得上() {
        let listed = json!([
            { "id": "gemini-4-neon-low", "name": "Gemini Neon (Low)" },
            { "id": "gemini-4-neon-high", "name": "Gemini Neon (High)" },
            { "id": "gemini-4-neon-medium", "name": "Gemini Neon (Medium)" },
            { "id": "gemini-pro-orchestrator", "name": "Orchestrator (Carbon)" },
            { "id": "" },
        ]);
        let one = |id: &str, name: &str, efforts: &[&str]| Known {
            id: id.into(),
            name: name.into(),
            efforts: efforts.iter().map(|one| one.to_string()).collect(),
        };
        assert_eq!(
            group(&listed),
            [
                one("gemini-4-neon", "Gemini Neon", THREE),
                one("gemini-pro-orchestrator", "Orchestrator (Carbon)", &[]),
            ]
        );
        assert_eq!(split("gemini-4-neon-low"), ("gemini-4-neon", "low"));
        assert_eq!(split("claude-opus-5-5"), ("claude-opus-5-5", ""));
        assert_eq!(split("-low"), ("-low", ""));
        assert_eq!(
            split_name("Gemini Neon (Low)"),
            ("Gemini Neon", "low".into())
        );
        let whole = "Orchestrator (Neon)";
        assert_eq!(split_name(whole), (whole, String::new()));

        // 画面上的名字：问到过的在前，内置的在后，对不上的照原样
        let names = Names(Arc::new(vec![one("gemini-5-neon", "Gemini Neon", &[])]));
        assert_eq!(names.id("Gemini Neon"), "gemini-5-neon");
        assert_eq!(names.id("Claude Opus 5.5"), "claude-opus-5-5");
        assert_eq!(names.id("Gemini Xenon"), "Gemini Xenon");
        let plans = |name: &str| names.orchestrator(name);
        assert_eq!(plans("Gemini Neon"), "gemini-pro-orchestrator-neon");
        assert_eq!(plans("Gemini Carbon"), "gemini-pro-orchestrator");
        assert_eq!(plans("Gemini Xenon"), "gemini-pro-orchestrator-neon");
    }

    #[test]
    fn 存着的名单里写坏了的那几条不要() {
        let path = std::env::temp_dir().join(format!("agy-models-{}.json", std::process::id()));
        let text = r#"[{"id":"a","name":"A","efforts":["low"]},{"id":1},{"id":"b","name":"B"}]"#;
        std::fs::write(&path, text).unwrap();
        let kept = load(&path);
        let ids: Vec<_> = kept.iter().map(|one| &*one.id).collect();
        assert_eq!(ids, ["a", "b"]);
        std::fs::write(&path, "[").unwrap();
        assert!(load(&path).is_empty());
        let _ = std::fs::remove_file(&path);
    }
}

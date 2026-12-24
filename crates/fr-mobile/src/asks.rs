//! 插件做到一半要人填的（插件的 `host.ask`：验证码、确认证书、选一样）：一个个交给界面弹出来，写明是哪个插件
//! 在问。引起提问的那件事结束了（做完、取消、断线），名下还没答的跟着收起来。同电脑版的 `plugin_asks.rs`。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, Once, Weak};

use fr_channel::{FormAsk, FormEvent, FormOwner};
use fr_core::i18n::tr;
use fr_core::protocol::AskForm;
use fr_core::{form, tf};
use fr_front::form::FormCell;

use crate::app::{Core, CoreError, Inner};

/// 弹出来的一张。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FormView {
    /// 回答时带上（[`Core::answer_form`]）
    pub id: u64,
    /// 「主机 · 插件 …」：替登录哪台 SSH 主机问的，前面写主机
    pub who: String,
    pub title: String,
    /// 几行纯文字
    pub text: String,
    /// 没有的只要人确认
    pub cells: Vec<FormCell>,
    /// 一开始各格里的字
    pub typed: HashMap<String, String>,
    /// 上次填的哪一格不对
    pub errors: HashMap<String, String>,
    /// 按钮上的字
    pub confirm: String,
}

type Typed = BTreeMap<String, String>;

/// 等着填的；`T` 是交回答的地方（测试里换掉）。
struct Asks<T> {
    serial: u64,
    /// 头一个正弹着
    queue: VecDeque<(u64, FormOwner, T)>,
    /// 同一件事里上次填的：再问一遍时留着
    last: Option<(FormOwner, Typed)>,
}

impl<T> Asks<T> {
    const fn new() -> Asks<T> {
        Asks {
            serial: 0,
            queue: VecDeque::new(),
            last: None,
        }
    }

    fn push(&mut self, owner: FormOwner, ask: T) {
        self.serial += 1;
        self.queue.push_back((self.serial, owner, ask));
    }

    fn end(&mut self, owner: FormOwner) {
        self.queue.retain(|(_, of, _)| *of != owner);
    }

    fn take(&mut self, id: u64) -> Option<(FormOwner, T)> {
        let at = self.queue.iter().position(|(one, _, _)| *one == id)?;
        self.queue.remove(at).map(|(_, owner, ask)| (owner, ask))
    }

    fn kept(&self, owner: FormOwner) -> Option<&Typed> {
        // 0 号不是哪件事引起的，不算同一件
        (self.last.as_ref())
            .filter(|(of, _)| *of == owner && owner.request != 0)
            .map(|(_, typed)| typed)
    }
}

static ASKS: Mutex<Asks<FormAsk>> = Mutex::new(Asks::new());
/// 交给哪个界面：处理函数一个进程只能登记一次
static UI: Mutex<Weak<Inner>> = Mutex::new(Weak::new());
/// 该弹哪张，算和交在同一把锁里：读连接的线程和答的线程同时来时，旧的不会排到新的后面
static OUT: Mutex<()> = Mutex::new(());

/// 程序启动时设一次：插件要人填的交给 `inner` 的界面。
pub(crate) fn install(inner: &Arc<Inner>) {
    static ONCE: Once = Once::new();
    *UI.lock().unwrap() = Arc::downgrade(inner);
    ONCE.call_once(|| {
        // 在读连接的线程里调：只排上队
        fr_channel::init_forms(|event| {
            {
                let mut asks = ASKS.lock().unwrap();
                match event {
                    FormEvent::Ask(ask) => asks.push(ask.owner, ask),
                    FormEvent::End(owner) => asks.end(owner),
                }
            }
            let ui = UI.lock().unwrap().upgrade();
            if let Some(inner) = ui {
                inner.publish_asks();
            }
        });
    });
}

/// 一开始各格里的字：插件先填上的，再是同一件事里上次填的（密码除外）。
fn typed(form: &AskForm, cells: &[FormCell], kept: Option<&Typed>) -> HashMap<String, String> {
    (cells.iter())
        .map(|cell| {
            let kept = (kept.and_then(|kept| kept.get(&cell.id)))
                .filter(|_| cell.kind != "secret" && !form.values.contains_key(&cell.id));
            (cell.id.clone(), kept.unwrap_or(&cell.text).clone())
        })
        .collect()
}

fn view(id: u64, form: &AskForm, host: Option<String>, kept: Option<&Typed>) -> FormView {
    let cells: Vec<FormCell> = (form::cells(&form.fields, &form.values, &[]).into_iter())
        .map(FormCell::from)
        .collect();
    let plugin = tf!("插件 {name}", name = form.plugin.as_str());
    FormView {
        id,
        who: match host {
            Some(host) => format!("{host} · {plugin}"),
            None => plugin,
        },
        title: form.title.clone(),
        text: form.text.clone(),
        typed: typed(form, &cells, kept),
        cells,
        errors: form.errors.clone().into_iter().collect(),
        confirm: match form.confirm.is_empty() {
            true => tr("确定").to_string(),
            false => form.confirm.clone(),
        },
    }
}

impl Inner {
    /// 该弹的那张交给界面（没有的收起来）；正等着人填的那几件不出卡片。
    fn publish_asks(&self) {
        let _out = OUT.lock().unwrap();
        let front = {
            let asks = ASKS.lock().unwrap();
            self.asking(asks.queue.iter().map(|(_, owner, _)| *owner).collect());
            asks.queue.front().map(|(id, owner, ask)| {
                let form = ask.form.clone();
                let kept = asks.kept(*owner).cloned();
                (*id, form, ask.machine.clone(), ask.server.clone(), kept)
            })
        };
        let view = front.map(|(id, form, machine, server, kept)| {
            let host = (!server.is_empty())
                .then(|| self.ssh_name(&machine, &server))
                .flatten();
            view(id, &form, host, kept.as_ref())
        });
        self.listener.form_asked(view);
    }
}

#[uniffi::export]
impl Core {
    /// 答 `id`：`typed` 是各格里写着的，空的是取消。没填对的回原因，那张还开着；已经不等着的再交一遍该弹的，
    /// 界面照着收起来。
    pub fn answer_form(
        &self,
        id: u64,
        typed: Option<HashMap<String, String>>,
    ) -> Result<(), CoreError> {
        let mut asks = ASKS.lock().unwrap();
        let Some((_, _, ask)) = asks.queue.iter().find(|(one, _, _)| *one == id) else {
            drop(asks);
            self.inner.publish_asks();
            return Ok(());
        };
        let typed = typed.map(|typed| typed.into_iter().collect::<Typed>());
        let answer = match &typed {
            None => None,
            Some(typed) => {
                let values = form::submit(&ask.form.fields, typed, &[])
                    .map_err(|reason| CoreError::Failed { reason })?;
                Some(serde_json::to_string(&values).unwrap_or_default())
            }
        };
        if let Some((owner, ask)) = asks.take(id) {
            asks.last = typed.map(|typed| (owner, typed));
            drop(asks);
            ask.answer(answer);
        }
        self.inner.publish_asks();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::app::tests::Seen;

    fn asked() -> AskForm {
        serde_json::from_value(serde_json::json!({
            "plugin": "vault",
            "title": "登录",
            "fields": [
                {"id": "user", "label": "用户名"},
                {"id": "code", "label": "验证码", "kind": "secret"},
                {"id": "zone", "label": "区域"},
            ],
            "values": {"zone": "east"},
        }))
        .unwrap()
    }

    #[test]
    fn 再问一遍留着上次填的_密码和另给了的除外() {
        let owner = FormOwner {
            conn: 1,
            request: 7,
        };
        let mut asks = Asks::new();
        asks.last = Some((
            owner,
            Typed::from([
                ("user".into(), "root".into()),
                ("code".into(), "123".into()),
                ("zone".into(), "west".into()),
            ]),
        ));
        asks.push(owner, ());
        let one = view(1, &asked(), Some("web-1".into()), asks.kept(owner));
        assert_eq!(one.who, "web-1 · 插件 vault");
        assert_eq!(one.confirm, "确定");
        assert_eq!(one.typed["user"], "root");
        assert_eq!(one.typed["code"], "");
        assert_eq!(one.typed["zone"], "east");
        let other = FormOwner {
            request: 8,
            ..owner
        };
        assert!(asks.kept(other).is_none());
    }

    #[test]
    fn 答的那张已经不等着了_界面收到收起来() {
        static SHUT: AtomicU32 = AtomicU32::new(0);
        let seen = Seen::asking(|form| {
            // 交着的时候锁着：另一个线程算好的插不到前面
            assert!(OUT.try_lock().is_err());
            SHUT.fetch_add(form.is_none().into(), Ordering::Relaxed);
        });
        let core = Core::new(String::new(), "zh".into(), Arc::new(seen));
        let before = SHUT.load(Ordering::Relaxed);
        core.answer_form(9999, None).unwrap();
        core.answer_form(9999, Some(HashMap::new())).unwrap();
        assert_eq!(SHUT.load(Ordering::Relaxed), before + 2);
    }

    #[test]
    fn 那件事结束了_名下的都收起来() {
        let of = |request| FormOwner { conn: 1, request };
        let mut asks = Asks::new();
        asks.push(of(1), "a");
        asks.push(of(2), "b");
        asks.push(of(1), "c");
        asks.end(of(1));
        assert_eq!(asks.queue.len(), 1);
        assert!(asks.take(1).is_none());
        assert_eq!(asks.take(2), Some((of(2), "b")));
    }
}

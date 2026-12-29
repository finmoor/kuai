//! Kuai 从外面在网页里跑的几小段脚本。系统的浏览器控件关着网页自己的脚本时也能跑这些，页面的安全策略不拦。

// Windows 以外不嵌网页，只有测试用到
#![cfg_attr(not(windows), allow(dead_code))]

use gpui_kit::SharedString;

/// 元素的顶边离网页顶上这么近就算滚到了（三端的大纲同一个数）。
const REACH: u32 = 72;

/// 滚到元素 `id`。
pub(crate) fn scroll_to(id: &str) -> String {
    let id = serde_json::json!(id);
    format!("document.getElementById({id})?.scrollIntoView({{block:'start'}})")
}

/// 按一下 Ctrl+`key`。
pub(crate) fn press_ctrl(key: &str) -> String {
    let key = serde_json::json!(key);
    format!(
        "dispatchEvent(new KeyboardEvent('keydown',{{key:{key},ctrlKey:true,cancelable:true}}))"
    )
}

/// 滚到 `ids`（照先后）里的哪一个了，滚下去多远：`[第几个, 多远]`，还没到头一个是 -1。
pub(crate) fn reached(ids: &[SharedString]) -> String {
    let ids: Vec<&str> = ids.iter().map(SharedString::as_ref).collect();
    let ids = serde_json::json!(ids);
    format!(
        "(()=>{{let at=-1,n=0;for(const id of {ids}){{const it=document.getElementById(id);\
         if(it){{if(it.getBoundingClientRect().top>{REACH})break;at=n}}n++}}return[at,scrollY]}})()"
    )
}

pub(crate) fn read_reached(json: &str) -> Option<(Option<usize>, f32)> {
    let (at, top): (i64, f32) = serde_json::from_str(json).ok()?;
    Some((usize::try_from(at).ok(), top))
}

#[cfg(test)]
mod tests {
    use super::{read_reached, scroll_to};

    #[test]
    fn 元素的名字写进脚本不会跑出去() {
        let script = scroll_to("a\");alert(1)//");
        assert!(
            script.contains(r#"getElementById("a\");alert(1)//")"#),
            "{script}"
        );
    }

    #[test]
    fn 读滚到哪了() {
        assert_eq!(read_reached("[-1,0]"), Some((None, 0.)));
        assert_eq!(read_reached("[3,120.5]"), Some((Some(3), 120.5)));
        assert_eq!(read_reached("null"), None);
    }
}

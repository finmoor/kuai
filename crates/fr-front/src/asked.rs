//! 回答提问：每题勾了什么、自己写了什么，合成交给程序的答案；还差什么说清楚。三端共用。
//!
//! 「其他」、没有选项的题，在那一题下面的输入框里写。底下的输入框也能直接写答案：只差一题时算它的，几题都没答时说不清给谁，不猜。

use fr_core::i18n::tr;
use serde::{Deserialize, Serialize};

/// 一题答了什么。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AskPick {
    /// 勾了的选项
    pub labels: Vec<String>,
    /// 勾了「其他」
    pub other: bool,
    /// 这一题没有选项，只能自己写
    pub open: bool,
    /// 这一题下面的输入框里写的
    pub own: String,
}

impl AskPick {
    fn writes(&self) -> bool {
        self.other || self.open
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AskSaid {
    /// 一题一份，交给 `chat.answer`
    pub answers: Vec<Vec<String>>,
    /// 底下输入框里的字用掉了
    pub used: bool,
    /// 还不能交：差什么
    pub why: String,
    /// 差的是第几题自己写的：光标放过去
    pub at: Option<u32>,
}

/// 合成答案。`typed` 是底下输入框里的字；`later` 是程序没停下来等的：能只答几题，底下的输入框照常发消息，不算答案。
pub fn said(picks: &[AskPick], typed: &str, later: bool) -> AskSaid {
    let typed = typed.trim();
    let blank = |pick: &AskPick| match pick.own.trim().is_empty() {
        true => pick.other || !later && pick.labels.is_empty(),
        false => !later && !pick.writes() && pick.labels.is_empty(),
    };
    let mut lacks: Vec<usize> = (0..picks.len()).filter(|at| blank(&picks[*at])).collect();
    let mut answers: Vec<Vec<String>> = (picks.iter())
        .map(|pick| {
            let own = Some(pick.own.trim()).filter(|own| pick.writes() && !own.is_empty());
            (pick.labels.iter().cloned())
                .chain(own.map(str::to_string))
                .collect()
        })
        .collect();
    let used = !later && !typed.is_empty() && lacks.len() == 1;
    if used {
        answers[lacks.remove(0)].push(typed.into());
    }
    let at = lacks
        .iter()
        .find(|at| picks[**at].writes())
        .map(|at| *at as u32);
    let why = match lacks.first() {
        Some(_) if at.is_some() && lacks.len() == 1 => tr("请填写答案。"),
        Some(_) => tr("请先回答全部问题。"),
        None if answers.iter().all(Vec::is_empty) => tr("请至少回答一个问题。"),
        None => "",
    };
    AskSaid {
        answers,
        used,
        why: why.into(),
        at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(labels: &[&str], own: Option<&str>) -> AskPick {
        AskPick {
            labels: labels.iter().map(|label| label.to_string()).collect(),
            other: own.is_some(),
            own: own.unwrap_or_default().into(),
            open: false,
        }
    }

    /// 没有选项的一题。
    fn open(own: &str) -> AskPick {
        AskPick {
            open: true,
            own: own.into(),
            ..AskPick::default()
        }
    }

    fn told(picks: &[AskPick], typed: &str) -> (String, bool, String) {
        let said = said(picks, typed, false);
        let answers: Vec<String> = said.answers.iter().map(|one| one.join("+")).collect();
        (answers.join("|"), said.used, said.why)
    }

    fn ok(answers: &str, used: bool) -> (String, bool, String) {
        (answers.into(), used, String::new())
    }

    #[test]
    fn 其他写在那一题下面_可以和选项一起交() {
        assert_eq!(told(&[pick(&["甲"], None)], ""), ok("甲", false));
        assert_eq!(told(&[pick(&["甲"], Some(" 丙 "))], ""), ok("甲+丙", false));
        // 几题各写各的，能换行
        let both = [pick(&[], Some("一\n二")), pick(&[], Some("三"))];
        assert_eq!(told(&both, ""), ok("一\n二|三", false));
        assert_eq!(told(&[open("七天")], ""), ok("七天", false));
        // 勾了又去掉：写着的不算
        let off = AskPick {
            own: "写过".into(),
            ..pick(&["甲"], None)
        };
        assert_eq!(told(&[off], ""), ok("甲", false));
    }

    #[test]
    fn 勾了其他没写_说清楚_光标放过去() {
        let said = said(&[pick(&["甲"], None), pick(&["乙"], Some(" "))], "", false);
        assert_eq!((&*said.why, said.at), ("请填写答案。", Some(1)));
        assert_eq!(told(&[pick(&[], None)], "").2, "请先回答全部问题。");
        assert_eq!(told(&[open("")], "").2, "请填写答案。");
    }

    #[test]
    fn 直接在底下写的_只差一题时算它的() {
        assert_eq!(told(&[pick(&[], None)], "都删"), ok("都删", true));
        assert_eq!(told(&[pick(&["甲"], Some(""))], "丙"), ok("甲+丙", true));
        let last = [pick(&["甲"], None), pick(&[], None)];
        assert_eq!(told(&last, "乙"), ok("甲|乙", true));
        // 说不清给谁的不猜；都答好了的留在输入框里
        let none = [pick(&[], None), pick(&[], None)];
        assert_eq!(told(&none, "乙").2, "请先回答全部问题。");
        assert_eq!(told(&[pick(&["甲"], None)], "再说一句"), ok("甲", false));
    }

    #[test]
    fn 没停下来等的_能只答几题_底下的字不算() {
        let part = [pick(&["甲"], None), pick(&[], None), open("")];
        let part = said(&part, "先别删旧的", true);
        assert_eq!(part.answers, [vec!["甲".to_string()], vec![], vec![]]);
        assert_eq!((part.used, &*part.why), (false, ""));
        let none = said(&[pick(&[], None)], "先别删旧的", true);
        assert_eq!(none.why, "请至少回答一个问题。");
        let blank = said(&[pick(&[], Some("")), open("")], "", true);
        assert_eq!((&*blank.why, blank.at), ("请填写答案。", Some(0)));
    }
}

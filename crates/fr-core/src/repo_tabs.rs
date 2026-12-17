//! 仓库标签行（Git、文件页标题栏下面那一行，照 Fork）的先后、拖动排序、放不下时收哪些、当前的是哪个。
//! 电脑版和网页共用；仓库怎么认是同一个、谁在谁下面由调用方给（[`TabRepo`]）。
//!
//! 先后：固定的在前，按固定的先后；后面没固定的，拖动排过的按排过的先后，没排过的照这一组里的先后。
//! 拖着排，落进固定的那一段就固定，落进没固定的那一段就取消固定。

/// 标签上的一个仓库。
pub trait TabRepo: Clone + PartialEq {
    /// 是同一个仓库
    fn same_repo(&self, other: &Self) -> bool;
    /// `other` 在这个仓库的目录下面（子仓库、仓库里的目录）
    fn contains(&self, other: &Self) -> bool;
    /// 路径多长：包含当前仓库的有几个时取最里面的
    fn depth(&self) -> usize;
}

/// 两个仓库路径是不是同一个。Windows 上的路径不分大小写、正反斜杠：同一个目录有几种写法（kuaid 报上来
/// 的是小写、正斜杠的，见 [`crate::dir::windows_key`]）。
pub fn same_path(a: &str, b: &str) -> bool {
    let windows = |path: &str| path.as_bytes().get(1) == Some(&b':');
    a == b || (windows(a) && windows(b) && crate::dir::windows_key(a) == crate::dir::windows_key(b))
}

/// `inner` 是不是在仓库 `root` 的目录下面（路径以它加一个斜杠开头）；Windows 路径同 [`same_path`]。
pub fn path_contains(root: &str, inner: &str) -> bool {
    let windows = |path: &str| path.as_bytes().get(1) == Some(&b':');
    let (root, path) = match windows(root) && windows(inner) {
        true => (
            crate::dir::windows_key(root),
            crate::dir::windows_key(inner),
        ),
        false => (root.to_string(), inner.to_string()),
    };
    let root = root.trim_end_matches(['/', '\\']);
    path.strip_prefix(root)
        .is_some_and(|rest| rest.len() > 1 && rest.starts_with(['/', '\\']))
}

/// 同一台主机上按路径认的仓库（网页用）。
impl TabRepo for String {
    fn same_repo(&self, other: &Self) -> bool {
        same_path(self, other)
    }

    fn contains(&self, other: &Self) -> bool {
        path_contains(self, other)
    }

    fn depth(&self) -> usize {
        self.len()
    }
}

/// 标签行上的一个标签：哪个仓库（固定的子仓库也是一个），固定了没有。
#[derive(Clone, Debug, PartialEq)]
pub struct TabSpot<R> {
    pub entry: R,
    pub pinned: bool,
}

/// 一组标签记下的先后。
#[derive(Clone, Debug, PartialEq)]
pub struct Order<R> {
    /// 固定的，按固定的先后排在最前；子仓库固定了才有标签
    pub pinned: Vec<R>,
    /// 没固定的拖动排过的先后；没排过的跟在后面，照这一组里的先后
    pub order: Vec<R>,
}

impl<R> Default for Order<R> {
    fn default() -> Self {
        Self {
            pinned: Vec::new(),
            order: Vec::new(),
        }
    }
}

/// 标签行上的标签：固定的在前，按固定的先后（子仓库固定了才有，它所在的仓库还在这一组里才留）；
/// 后面这一组里没固定的，拖动排过的按排过的先后，没排过的照这一组里的先后跟在后面。
pub fn tab_list<R: TabRepo>(repos: &[R], pinned: &[R], order: &[R]) -> Vec<TabSpot<R>> {
    let member = |entry: &R| {
        repos
            .iter()
            .any(|repo| repo.same_repo(entry) || repo.contains(entry))
    };
    let mut tabs: Vec<TabSpot<R>> = Vec::new();
    for entry in pinned {
        if member(entry) && !tabs.iter().any(|tab| tab.entry.same_repo(entry)) {
            tabs.push(TabSpot {
                entry: entry.clone(),
                pinned: true,
            });
        }
    }
    let mut rest: Vec<(usize, usize, &R)> = (repos.iter().enumerate())
        .filter(|(_, repo)| !tabs.iter().any(|tab| tab.entry.same_repo(repo)))
        .map(|(ix, repo)| {
            let rank = (order.iter())
                .position(|sorted| sorted.same_repo(repo))
                .unwrap_or(usize::MAX);
            (rank, ix, repo)
        })
        .collect();
    rest.sort_by_key(|(rank, ix, _)| (*rank, *ix));
    tabs.extend(rest.into_iter().map(|(_, _, repo)| TabSpot {
        entry: repo.clone(),
        pinned: false,
    }));
    tabs
}

/// 标签行末尾再加上开着、却不在这台主机仓库清单（`known`）里的（单独打开的工作树、按目录开的
/// 仓库）：不然正看着它时标签行没有选中的，切走以后也点不回来。别的工作区的仓库在清单里，不加。
pub fn with_loose<R: TabRepo>(
    mut tabs: Vec<TabSpot<R>>,
    open: &[R],
    known: &[R],
) -> Vec<TabSpot<R>> {
    for entry in open {
        let covers = |repo: &R| repo.same_repo(entry) || repo.contains(entry);
        if known.iter().any(covers) || tabs.iter().any(|tab| covers(&tab.entry)) {
            continue;
        }
        tabs.push(TabSpot {
            entry: entry.clone(),
            pinned: false,
        });
    }
    tabs
}

/// 拖动排序：把 `dragged` 放到 `target` 的前面（`after` 是后面）。落在固定的标签上就固定，落在没固定
/// 的上就取消固定；固定的子仓库只能在固定的那一段里挪（取消固定它就没有标签了，右键里做）。返回新的
/// 先后；落回原处、挪不了的是 None。`repos` 是这一组的仓库。
pub fn move_tab<R: TabRepo>(
    tabs: &[TabSpot<R>],
    repos: &[R],
    dragged: &R,
    target: &R,
    after: bool,
) -> Option<Order<R>> {
    let from = tabs.iter().position(|tab| tab.entry.same_repo(dragged))?;
    let to = tabs.iter().position(|tab| tab.entry.same_repo(target))?;
    let pinned = tabs[to].pinned;
    let member = repos.iter().any(|repo| repo.same_repo(dragged));
    if !pinned && !member {
        return None;
    }
    let mut list = tabs.to_vec();
    let mut moved = list.remove(from);
    moved.pinned = pinned;
    let at = list.iter().position(|tab| tab.entry.same_repo(target))? + usize::from(after);
    list.insert(at, moved);
    if list == tabs {
        return None;
    }
    let pick = |pinned: bool| -> Vec<R> {
        (list.iter())
            .filter(|tab| tab.pinned == pinned)
            .map(|tab| tab.entry.clone())
            .collect()
    };
    Some(Order {
        pinned: pick(true),
        order: pick(false),
    })
}

/// 放得下哪些标签（下标从小到大）：放得下的按先后放，当前的（`active`）一定放，放不下的进下拉。
/// `widths` 是各个标签的宽，`room` 是不画下拉按钮时放标签的地方有多宽，`more` 是下拉按钮占的宽。
pub fn fit_tabs(
    widths: &[f32],
    active: Option<usize>,
    room: f32,
    more: f32,
    gap: f32,
) -> Vec<usize> {
    let width = |shown: &[usize]| -> f32 {
        let gaps = shown.len().saturating_sub(1) as f32 * gap;
        shown.iter().map(|ix| widths[*ix]).sum::<f32>() + gaps
    };
    let all: Vec<usize> = (0..widths.len()).collect();
    if width(&all) <= room {
        return all;
    }
    let room = room - more;
    let mut shown: Vec<usize> = Vec::new();
    for ix in 0..widths.len() {
        shown.push(ix);
        if width(&shown) > room {
            shown.pop();
            break;
        }
    }
    if let Some(active) = active.filter(|active| !shown.contains(active)) {
        shown.push(active);
        while shown.len() > 1 && width(&shown) > room {
            shown.remove(shown.len() - 2);
        }
    }
    shown.sort_unstable();
    shown
}

/// 当前标签：正看着的仓库是哪个标签的；固定的子仓库正是它时是它，不然是包含它的（最里面的那个）。
pub fn active_index<R: TabRepo>(tabs: &[TabSpot<R>], current: Option<&R>) -> Option<usize> {
    let current = current?;
    tabs.iter()
        .position(|tab| tab.entry.same_repo(current))
        .or_else(|| {
            (tabs.iter().enumerate())
                .filter(|(_, tab)| tab.entry.contains(current))
                .max_by_key(|(_, tab)| tab.entry.depth())
                .map(|(ix, _)| ix)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(path: &str) -> String {
        path.to_string()
    }

    fn paths(tabs: &[TabSpot<String>]) -> Vec<(String, bool)> {
        tabs.iter()
            .map(|tab| (tab.entry.clone(), tab.pinned))
            .collect()
    }

    #[test]
    fn 单独开着的工作树也有标签_选得中_点得回来() {
        let repos = [repo("/a"), repo("/b")];
        // /c 在别的工作区里（清单里有），/a/sub 是 /a 的子仓库，/a.worktrees/x 是单独打开的工作树
        let known = [repo("/a"), repo("/b"), repo("/c")];
        let open = [
            repo("/a"),
            repo("/c"),
            repo("/a/sub"),
            repo("/a.worktrees/x"),
        ];
        let tabs = with_loose(tab_list(&repos, &[], &[]), &open, &known);
        assert_eq!(
            paths(&tabs),
            [
                ("/a".into(), false),
                ("/b".into(), false),
                ("/a.worktrees/x".into(), false),
            ]
        );
        assert_eq!(active_index(&tabs, Some(&repo("/a.worktrees/x"))), Some(2));
    }

    #[test]
    fn 固定的在前_排过的按排过的先后_新加的跟在后面() {
        let repos = [repo("/a"), repo("/b"), repo("/c"), repo("/d")];
        let pinned = [repo("/c"), repo("/a/sub"), repo("/gone/sub")];
        let order = [repo("/d"), repo("/b")];
        let tabs = tab_list(&repos, &pinned, &order);
        assert_eq!(
            paths(&tabs),
            [
                ("/c".into(), true),
                ("/a/sub".into(), true),
                ("/d".into(), false),
                ("/b".into(), false),
                ("/a".into(), false),
            ],
            "所在的仓库不在这一组里的子仓库不留，没排过的跟在后面"
        );
        assert_eq!(paths(&tab_list(&repos, &[], &[]))[0].0, "/a");
    }

    #[test]
    fn 拖动排序_落进固定的那一段就固定_子仓库只能在固定的那一段里挪() {
        let repos = [repo("/a"), repo("/b"), repo("/c")];
        let tabs = tab_list(&repos, &[repo("/c"), repo("/a/sub")], &[]);
        // /b 放到 /c 后面：落在固定的上，固定
        let moved = move_tab(&tabs, &repos, &repo("/b"), &repo("/c"), true).unwrap();
        assert_eq!(moved.pinned, [repo("/c"), repo("/b"), repo("/a/sub")]);
        assert_eq!(moved.order, [repo("/a")]);
        // /c 放到 /a 前面：落在没固定的上，取消固定
        let moved = move_tab(&tabs, &repos, &repo("/c"), &repo("/a"), false).unwrap();
        assert_eq!(moved.pinned, [repo("/a/sub")]);
        assert_eq!(moved.order, [repo("/c"), repo("/a"), repo("/b")]);
        // 子仓库拖到没固定的那一段：挪不了；落回原处也不算
        assert_eq!(
            move_tab(&tabs, &repos, &repo("/a/sub"), &repo("/a"), false),
            None
        );
        assert_eq!(
            move_tab(&tabs, &repos, &repo("/a"), &repo("/b"), false),
            None
        );
        assert_eq!(
            move_tab(&tabs, &repos, &repo("/a"), &repo("/a"), true),
            None
        );
    }

    #[test]
    fn 放不下的收进下拉_当前的一定放() {
        let widths = [100., 100., 100., 100., 100.];
        // 都放得下：不画下拉
        assert_eq!(fit_tabs(&widths, Some(4), 520., 50., 5.), [0, 1, 2, 3, 4]);
        // 放不下：留出下拉按钮的宽，按先后放
        assert_eq!(fit_tabs(&widths, Some(0), 400., 50., 5.), [0, 1, 2]);
        // 当前的在后面：挤掉前面放得下的最后一个
        assert_eq!(fit_tabs(&widths, Some(4), 400., 50., 5.), [0, 1, 4]);
        // 一个都放不下也留着当前的
        assert_eq!(fit_tabs(&widths, Some(3), 60., 50., 5.), [3]);
        assert_eq!(fit_tabs(&[], None, 100., 50., 5.), Vec::<usize>::new());
    }

    #[test]
    fn 当前标签_正是固定的子仓库时是它_不然是包含它的() {
        let tabs = tab_list(&[repo("/a"), repo("/b")], &[repo("/a/sub")], &[]);
        assert_eq!(active_index(&tabs, Some(&repo("/a/sub"))), Some(0));
        assert_eq!(active_index(&tabs, Some(&repo("/a/sub/deep"))), Some(0));
        assert_eq!(active_index(&tabs, Some(&repo("/a/other"))), Some(1));
        assert_eq!(active_index(&tabs, Some(&repo("/b"))), Some(2));
        assert_eq!(active_index(&tabs, None), None);
    }

    #[test]
    fn windows_路径不分大小写和斜杠() {
        assert!(same_path("C:\\Work\\App", "c:/work/app"));
        assert!(!same_path("/srv/App", "/srv/app"), "Linux 分大小写");
        assert!(path_contains("C:\\Work\\App", "c:/work/app/sub"));
        assert!(!path_contains("/srv/app", "/srv/app2"));
        assert!(!path_contains("/srv/app", "/srv/app"));
    }
}

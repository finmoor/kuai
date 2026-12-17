//! 主机上的预设：改了整份写回（`SetPresets`），同电脑版 `fr-ui/src/presets.rs` 的 `edit`。

use fr_core::preset::{self, Preset};
use fr_core::protocol::SessionStart;
use fr_core::store::Op;

use crate::board::Board;

impl Board {
    /// 改预设：`f` 改列表和「默认运行」，算出写回主机的那一步。默认运行指着的预设没了就改回只开 shell。
    pub(crate) fn presets_edit(&self, f: impl FnOnce(&mut Vec<Preset>, &mut String)) -> Vec<Op> {
        let store = self.store();
        let mut list = preset::resolved(store);
        let mut default = store.preset_default.clone();
        f(&mut list, &mut default);
        if !list.iter().any(|preset| preset.id == default) {
            default.clear();
        }
        vec![Op::SetPresets {
            presets: preset::stored(&list),
            default,
        }]
    }

    /// 「运行命令…」勾了「同时存为预设」：把这条命令存成一个自己的预设（名字、图标同运行时的会话）。
    pub fn preset_add_command(&self, command: &str) -> Vec<Op> {
        let start = SessionStart::command(command.trim());
        let preset = Preset {
            id: String::new(),
            name: start.name.clone(),
            command: command.trim().to_string(),
            resume: String::new(),
            acp: String::new(),
            icon: start.icon.clone(),
            hue: None,
            shown: true,
            places: Vec::new(),
            background: false,
            program: String::new(),
            home: String::new(),
        };
        self.presets_edit(move |list, _| {
            let mut preset = preset;
            preset.id = preset::new_id(list);
            list.push(preset);
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::board::Board;
    use fr_core::store::{Op, Store};

    #[test]
    fn 运行的命令存成预设_排在最后() {
        let mut board = Board::default();
        board.set_store(Store::default());
        let ops = board.preset_add_command("  npm run dev ");
        let [Op::SetPresets { presets, default }] = ops.as_slice() else {
            panic!("{ops:?}");
        };
        let list = presets.as_ref().expect("加了一个，不再是内置的那几个");
        let last = list.last().unwrap();
        assert_eq!(last.command, "npm run dev");
        assert_eq!(last.icon, "play");
        assert!(last.id.starts_with("custom-"), "{}", last.id);
        assert!(default.is_empty());
    }
}

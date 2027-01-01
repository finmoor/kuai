//! `kuai sync …`：各台主机共用的设置传到了没有。和「主机」页是同一份（[`fr_core::sync_view`]）。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::method as m;
use fr_core::store::Store;
use fr_core::sync::Status;
use fr_core::sync_view;
use fr_core::tf;
use serde_json::{Value, json};

use super::args::SyncCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};

pub fn run(ctx: &Ctx, cmd: SyncCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let now = matches!(cmd, SyncCmd::Now);
    let status = client.call(m::SYNC_STATUS, json!({ "now": now }))?;
    let status: Status = serde_json::from_value(status)?;
    let store: Store = client.store()?;
    let rows = sync_view::rows(&store, &status);
    if ctx.json {
        let hosts: Vec<Value> = (rows.iter())
            .map(|row| {
                json!({
                    "machine": row.machine,
                    "name": row.name,
                    "me": row.me,
                    "synced": row.synced,
                    "at": (row.at > 0).then(|| out::rfc3339(row.at / 1000)),
                    "outdated": row.old,
                    "error": (!row.why.is_empty()).then_some(&row.why),
                })
            })
            .collect();
        let mut all = json!({ "hosts": hosts, "items": status.items });
        out::times(&mut all, &[], &["items[].at.at"]);
        return out::json(&all);
    }
    if now {
        errln!("{}", tr("已开始同步"));
    }
    let when = |at: u64| out::ago(fr_core::store::now_ms().saturating_sub(at) / 1000);
    let mut table = Table::new(&[tr("名称"), tr("状态")]);
    for row in &rows {
        table.row(vec![row.name.clone(), sync_view::sub(row, when)]);
    }
    table.print()?;
    // 上次没连上的、没换上的写原因
    for row in rows.iter().filter(|row| !row.why.is_empty()) {
        let (name, err) = (row.name.as_str(), row.why.as_str());
        errln!("{}", tf!("{name}：{err}", name, err));
    }
    for item in &status.items {
        let (name, text) = (sync_view::called(&status, item), sync_view::told(item));
        errln!("{}", tf!("{name}：{text}", name, text));
    }
    Ok(())
}

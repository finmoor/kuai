//! 读一个真实的记录文件，打出条目的种类和数目、用时（不打内容）。开发时核对用：
//! `cargo run -p agent-claude --example records -- <记录文件>`

use std::collections::BTreeMap;
use std::time::Instant;

use fr_core::agent::Body;
use fr_plugin::proto::{ReadMode, RecordsAsk};

fn main() {
    let path = std::env::args().nth(1).expect("要给记录文件的路径");
    let books = agent_claude::records::Books::default();
    let started = Instant::now();
    let ask = RecordsAsk {
        limit: 2000,
        ..RecordsAsk::default()
    };
    let mut page = books.read(Some(path.as_ref()), &ask);
    let first = started.elapsed();
    let mut kinds: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut total = 0;
    let (generation, through, open_turn, info) = (
        page.r#gen.clone(),
        page.through,
        page.open_turn,
        page.info.clone(),
    );
    loop {
        for rec in &page.items {
            total += 1;
            let kind = match &rec.item.body {
                Body::User { .. } => "user",
                Body::Assistant { .. } => "assistant",
                Body::Reasoning { .. } => "reasoning",
                Body::Command { .. } => "command",
                Body::Edit { .. } => "edit",
                Body::Tool { .. } => "tool",
                Body::Todo { .. } => "todo",
                Body::Plan { .. } => "plan",
                Body::Notice { .. } => "notice",
                Body::Error { .. } => "error",
                Body::Turn { .. } => "turn",
                Body::Unknown => "unknown",
            };
            *kinds.entry(kind).or_default() += 1;
            if rec.item.running() {
                *kinds.entry("(running)").or_default() += 1;
            }
        }
        if !page.more_before {
            break;
        }
        let ask = RecordsAsk {
            mode: ReadMode::Before,
            r#gen: Some(generation.clone()),
            head: Some(page.head.clone()),
            limit: 2000,
            ..RecordsAsk::default()
        };
        page = books.read(Some(path.as_ref()), &ask);
    }
    let again = Instant::now();
    books.read(Some(path.as_ref()), &RecordsAsk::default());
    println!("第一次读 {first:?}，再读一次 {:?}", again.elapsed());
    println!("{total} 条：{kinds:?}");
    println!("读到第 {through} 轮，最后一轮没写完整：{open_turn}");
    if let Some(info) = info {
        println!(
            "模型 {:?}，思考深度 {:?}，模式 {:?}，上下文 {:?}，版本 {:?}，有标题 {}",
            info.model,
            info.effort,
            info.mode,
            info.context,
            info.version,
            info.title.is_some()
        );
    }
}

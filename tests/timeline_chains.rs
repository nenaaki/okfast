//! search: 時系列の一覧を切るとき、変更のつながりを優先して残す（`chain_rows`・`chain_depth`・
//! `chain_from`・`order`）。

use okfast::aliases::Dictionary;
use okfast::bundle::Bundle;
use okfast::command::{self, Command, Context, SearchOptions};
use okfast::config::{ChainFrom, Config, Limit, Order};
use serde_json::Value;
use std::path::{Path, PathBuf};

const CFG: &str = r#"
[search.recent]
date_sources = ["table_row", "heading"]

[search.timeline]
kinds = [
  { name = "decision",   pattern = "【決定】" },
  { name = "conclusion", pattern = "【結論】" },
]
superseded = ["【結論・{date}に変更】"]
"#;

/// 9/1 未定 → 10/1 据え置き → 11/20 5% 上げる のつながりと、新しい決定の行 5 つ。
fn bundle(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("okfast-chains-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("records.md"),
        "---\ntype: Log\ngenerated: { by: human:someone, at: 2026-11-30T09:00:00Z }\n---\n\
# 価格の記録\n\
| 日 | 内容 |\n\
|---|---|\n\
| 9/1 | 【結論・10/1に変更】未定 |\n\
| 10/1 | 【結論・11/20に変更】据え置き |\n\
| 11/20 | 【結論】5% 上げる |\n\
| 11/21 | 【決定】価格の告知 A |\n\
| 11/22 | 【決定】価格の告知 B |\n\
| 11/23 | 【決定】価格の告知 C |\n\
| 11/24 | 【決定】価格の告知 D |\n\
| 11/25 | 【決定】価格の告知 E |\n",
    )
    .unwrap();
    root
}

fn run(root: &Path, opts: SearchOptions) -> String {
    let bundle = Bundle::load(root).unwrap();
    let config = Config::parse(CFG, None).unwrap();
    let dict = Dictionary::build(&bundle, &config.aliases).unwrap();
    let cx = Context {
        bundle: &bundle,
        dict: &dict,
        config: &config,
        has_config: true,
    };
    let mut out = Vec::new();
    let cmd = Command::Search {
        terms: vec!["価格".into()],
        opts,
    };
    command::run(&cmd, &cx, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

/// 一覧の行の日付（月/日）。
fn days(root: &Path, opts: SearchOptions) -> Vec<String> {
    let v: Value = serde_json::from_str(&run(root, SearchOptions { json: true, ..opts })).unwrap();
    v["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let d = e["date"].as_str().unwrap();
            let (m, day) = (&d[5..7], &d[8..10]);
            format!(
                "{}/{}",
                m.trim_start_matches('0'),
                day.trim_start_matches('0')
            )
        })
        .collect()
}

fn opts(max: usize) -> SearchOptions {
    SearchOptions {
        timeline: Some(max),
        ..SearchOptions::default()
    }
}

#[test]
fn chains_fill_their_rows_first() {
    let root = bundle("first");
    // 枠に余裕があれば全部（新しい順）
    assert_eq!(
        days(&root, SearchOptions::default()),
        [
            "11/25", "11/24", "11/23", "11/22", "11/21", "11/20", "10/1", "9/1"
        ]
    );
    // 4 行に切っても、つながり（検索語に当たらない行も）は先に残る
    assert_eq!(days(&root, opts(4)), ["11/25", "11/20", "10/1", "9/1"]);
    // chain_rows = 0 は日付の新しい順だけで切る
    let o = SearchOptions {
        timeline_chain: Some(Limit::Rows(0)),
        ..opts(4)
    };
    assert_eq!(days(&root, o), ["11/25", "11/24", "11/23", "11/22"]);
    // 枠に入らなかったつながりの行は、残りの枠で日付の順に比べる
    let o = SearchOptions {
        timeline_chain: Some(Limit::Rows(2)),
        ..opts(4)
    };
    assert_eq!(days(&root, o), ["11/25", "11/24", "11/20", "10/1"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn depth_from_and_order() {
    let root = bundle("depth");
    // 最新の結論だけ（前の行は ← 前 で分かる。落とした行は残りの枠にも入れない）
    let o = SearchOptions {
        timeline_depth: Some(Limit::Rows(1)),
        ..opts(4)
    };
    assert_eq!(days(&root, o.clone()), ["11/25", "11/24", "11/23", "11/20"]);
    let text = run(&root, o);
    assert!(
        text.contains("2026-11-20｜records.md:10｜conclusion｜| 11/20 | 【結論】5% 上げる |｜← 前: records.md:9（2026-10-01「"),
        "{text}"
    );
    // 最初の結論から
    let o = SearchOptions {
        timeline_depth: Some(Limit::Rows(1)),
        timeline_from: Some(ChainFrom::Earliest),
        ..opts(4)
    };
    assert_eq!(days(&root, o), ["11/25", "11/24", "11/23", "9/1"]);
    let o = SearchOptions {
        timeline_depth: Some(Limit::Rows(2)),
        timeline_from: Some(ChainFrom::Earliest),
        timeline_chain: Some(Limit::Rows(1)),
        ..opts(3)
    };
    // 枠の 1 行は最初の結論。取った 2 行目（10/1）は残りの枠で比べる
    assert_eq!(days(&root, o), ["11/25", "11/24", "9/1"]);
    // 古い順
    let o = SearchOptions {
        timeline_order: Some(Order::Asc),
        ..opts(4)
    };
    assert_eq!(days(&root, o.clone()), ["9/1", "10/1", "11/20", "11/25"]);
    assert!(
        run(&root, o)
            .contains("## 時系列（返した範囲の日付つきの行と、変更のつながりの行。古い順）"),
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn config_sets_the_defaults() {
    let c = Config::parse(
        "[search.timeline]\nchain_rows = \"all\"\nchain_depth = 1\nchain_from = \"earliest\"\norder = \"asc\"\n",
        None,
    )
    .unwrap();
    let tl = &c.search.timeline;
    assert_eq!(tl.chain_rows, Limit::All);
    assert_eq!(tl.chain_depth, Limit::Rows(1));
    assert_eq!(tl.chain_from, ChainFrom::Earliest);
    assert_eq!(tl.order, Order::Asc);
    let d = Config::parse("", None).unwrap();
    assert_eq!(d.search.timeline.chain_rows, Limit::Rows(10));
    assert_eq!(d.search.timeline.chain_depth, Limit::All);
    assert!(Config::parse("[search.timeline]\nchain_rows = \"many\"\n", None).is_err());
}

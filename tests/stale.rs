//! `okfast stale`: 最新の結論に追いついていない記述の候補と、連鎖の不備（tests/fixtures/stale）。

use okfast::aliases::Dictionary;
use okfast::bundle::Bundle;
use okfast::command::{self, Command, Context, StaleOptions};
use okfast::config::Config;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stale")
}

fn run_with(config: &Config, opts: StaleOptions) -> (u8, String) {
    let bundle = Bundle::load(&fixture()).unwrap();
    let dict = Dictionary::build(&bundle, &config.aliases).unwrap();
    let cx = Context {
        bundle: &bundle,
        dict: &dict,
        config,
        has_config: true,
    };
    let mut out = Vec::new();
    let code = command::run(&Command::Stale { opts }, &cx, &mut out).unwrap();
    (code, String::from_utf8(out).unwrap())
}

fn config() -> Config {
    Config::discover(&fixture(), None).unwrap().0
}

fn run(opts: StaleOptions) -> (u8, String) {
    run_with(&config(), opts)
}

fn json(opts: StaleOptions) -> Value {
    let (_, out) = run(StaleOptions { json: true, ..opts });
    serde_json::from_str(&out).unwrap()
}

fn rows(v: &Value) -> Vec<(String, u64)> {
    v["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["rel"].as_str().unwrap().to_string(),
                c["line"].as_u64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn finds_unmarked_copies_of_a_changed_conclusion() {
    let v = json(StaleOptions::default());
    assert_eq!(v["marks"], 3);
    // 会議の記録の行（印の行と同じ日付）と、脚注の書き方は違うが id と日付が同じ出典を引く行。
    // 種類の付いた行が先。出典のつながりのない行（notes/other.md）と、変更より後の日付の行
    // （meetings/0401.md。印の行のページへのリンクはある）は候補にしない
    assert_eq!(
        rows(&v),
        vec![
            ("meetings/0302.md".to_string(), 7),
            ("notes/widget.md".to_string(), 7)
        ]
    );
    let c = &v["candidates"][0];
    assert_eq!(c["kind"], "conclusion");
    assert_eq!(c["date"], "2026-03-02");
    assert!(c["score"].as_f64().unwrap() > 0.7, "{c}");
    assert_eq!(
        c["superseded"],
        serde_json::json!({
            "rel": "decisions.md", "line": 9, "date": "2026-03-02", "changed": "2026-03-16",
            "text": "| 3/2 | 【結論・3/16に変更】Widget Pro の価格は据え置き（→ [3/16 の結論](/meetings/0316.md)） | [^m0302] |"
        })
    );
    assert_eq!(
        c["latest"],
        serde_json::json!({
            "date": "2026-03-16", "rel": "meetings/0316.md", "line": 7, "kind": "conclusion",
            "text": "【結論】Widget Pro の価格は 5% 上げる"
        })
    );
    // 連鎖の不備: リンク切れと、リンクも同じページの変更先の日付の行もない印
    assert_eq!(
        v["problems"],
        serde_json::json!([
            {"rel": "decisions.md", "line": 10,
             "text": "| 3/5 | 【結論・3/20に変更】Widget Pro の色は青（→ [3/20](/meetings/0320.md)） | - |",
             "problem": "broken_link",
             "chain": [{"date": "2026-03-20", "rel": "meetings/0320.md", "line": null}]},
            {"rel": "decisions.md", "line": 11,
             "text": "| 3/6 | 【結論・3/30に変更】Widget Pro の箱は白い紙で作る | - |",
             "problem": "no_link", "chain": []}
        ])
    );

    let (code, text) = run(StaleOptions::default());
    // 候補の有無で終了コードを変えない
    assert_eq!(code, 0);
    assert!(
        text.starts_with("# stale: 印の行 3（連鎖の不備 2）・候補 2（似ている度合い 0.30 以上）\n"),
        "{text}"
    );
    assert!(
        text.contains("\nmeetings/0302.md:7｜conclusion｜【結論】Widget Pro の価格は据え置き｜0.77 ≒ decisions.md:9（2026-03-16 に変更）｜最新: meetings/0316.md:7（2026-03-16）「【結論】Widget Pro の価格は 5% 上げる」\n"),
        "{text}"
    );
    assert!(
        text.contains("decisions.md:10｜| 3/5 | 【結論・3/20に変更】Widget Pro の色は青（→ [3/20](/meetings/0320.md)） | - |｜リンク先のページがない（meetings/0320.md）\n"),
        "{text}"
    );
    assert!(
        text.contains("decisions.md:11｜| 3/6 | 【結論・3/30に変更】Widget Pro の箱は白い紙で作る | - |｜変更先へのリンクがなく、同じページにも変更先の日付の行がない\n"),
        "{text}"
    );
}

#[test]
fn options_narrow_the_candidates() {
    // --path は候補のページだけを絞る（印の行はバンドル全体から）
    let v = json(StaleOptions {
        paths: vec!["notes/**".into()],
        ..StaleOptions::default()
    });
    assert_eq!(rows(&v), vec![("notes/widget.md".to_string(), 7)]);
    assert_eq!(v["marks"], 3);
    // 下限
    let v = json(StaleOptions {
        min_score: Some("0.75".into()),
        ..StaleOptions::default()
    });
    assert_eq!(rows(&v), vec![("meetings/0302.md".to_string(), 7)]);
    // 出す数の上限（合計は total_candidates）
    let v = json(StaleOptions {
        max: Some(1),
        ..StaleOptions::default()
    });
    assert_eq!(v["candidates"].as_array().unwrap().len(), 1);
    assert_eq!(v["total_candidates"], 2);
    let (_, text) = run(StaleOptions {
        max: Some(1),
        ..StaleOptions::default()
    });
    assert!(text.contains("# ほかの候補 1（--max で増やす"), "{text}");
    // 設定の下限
    let mut cfg = config();
    cfg.stale.min_score = 0.75;
    let (_, out) = run_with(
        &cfg,
        StaleOptions {
            json: true,
            ..StaleOptions::default()
        },
    );
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["min_score"], 0.75);
    assert_eq!(v["total_candidates"], 1);

    // 読めない下限はエラー
    let bundle = Bundle::load(&fixture()).unwrap();
    let cfg = config();
    let dict = Dictionary::build(&bundle, &cfg.aliases).unwrap();
    let cx = Context {
        bundle: &bundle,
        dict: &dict,
        config: &cfg,
        has_config: true,
    };
    for bad in ["1.5", "x", "-0.1"] {
        let cmd = Command::Stale {
            opts: StaleOptions {
                min_score: Some(bad.into()),
                ..StaleOptions::default()
            },
        };
        assert!(command::run(&cmd, &cx, &mut Vec::new()).is_err(), "{bad}");
    }
}

#[test]
fn without_marks_declared_nothing_is_searched() {
    let cfg = Config::parse("", None).unwrap();
    let (code, text) = run_with(&cfg, StaleOptions::default());
    assert_eq!(code, 0);
    assert!(
        text.contains("変更の印が設定にないため、候補は探さない（[search.timeline] superseded）"),
        "{text}"
    );
}

#[test]
fn stale_config_is_validated() {
    assert!(Config::parse("[stale]\nmin_score = 1.5\n", None).is_err());
    assert!(Config::parse("[stale]\nunknown = 1\n", None).is_err());
    let c = Config::parse("[stale]\nmin_score = 0.4\nmax = 0\n", None).unwrap();
    assert_eq!(c.stale.min_score, 0.4);
    assert_eq!(c.stale.max, 0);
}

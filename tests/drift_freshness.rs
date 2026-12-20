//! `okfast drift` の `conclusions`（結論の節の時点）と `deps`（ページ間の依存）。

use okfast::aliases::Dictionary;
use okfast::bundle::Bundle;
use okfast::command::{self, Command, Context, DriftOptions};
use okfast::config::Config;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn bundle_dir(name: &str, pages: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("okfast-fresh-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (rel, text) in pages {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn run(root: &Path, config: &str, opts: DriftOptions) -> command_result::R {
    let bundle = Bundle::load(root).unwrap();
    let config = Config::parse(config, None).unwrap();
    let dict = Dictionary::build(&bundle, &config.aliases).unwrap();
    let cx = Context {
        bundle: &bundle,
        dict: &dict,
        config: &config,
        has_config: true,
    };
    let mut out = Vec::new();
    let r = command::run(&Command::Drift { opts }, &cx, &mut out);
    r.map(|code| (code, String::from_utf8(out).unwrap()))
        .map_err(|e| e.to_string())
}

mod command_result {
    pub type R = Result<(u8, String), String>;
}

fn json(root: &Path, config: &str, kinds: &[&str]) -> Value {
    let (_, out) = run(
        root,
        config,
        DriftOptions {
            json: true,
            kinds: kinds.iter().map(|s| s.to_string()).collect(),
            ..DriftOptions::default()
        },
    )
    .unwrap();
    serde_json::from_str(&out).unwrap()
}

const CONCLUSIONS: &str = "[drift.conclusions]\nheading = \"現在の結論\"\nas_of = [\"（{date} 時点）\", { column = \"時点\" }]\nskip_headings = [\"予定\"]\npaths = [\"req/**\"]\n";

fn conclusion_bundle(name: &str) -> PathBuf {
    let fm = "---\ntype: Requirement\ngenerated: { by: x, at: 2026-12-01 }\n---\n";
    bundle_dir(
        name,
        &[
            // 説明の文の時点。後ろの節に新しい日付。予定の見出しは見ない
            (
                "req/price.md",
                &format!(
                    "{fm}# 価格\n\n## 現在の結論\n価格の結論（2026-11-01 時点）。\n\n| 論点 | 結論 |\n|---|---|\n| 上限 | 1 万円 |\n\n## 11/20 の確認会\n上限を見直した。\n\n## 12/24 の確認会（予定）\n"
                ),
            ),
            // 表の「時点」の列。後ろの節は古い
            (
                "req/term.md",
                &format!(
                    "{fm}# 現在の結論\n\n| 論点 | 結論 | 時点 |\n|---|---|---|\n| 納期 | 3 か月 | 11/10 |\n| 支払 | 月末 | 2026-11-15 |\n\n## 11/12 の会\n"
                ),
            ),
            // 経緯のページ（家族）の見出しが新しい
            (
                "req/delivery.md",
                &format!("{fm}# 現在の結論\n納期の結論（2026-10-01 時点）。\n"),
            ),
            (
                "req/delivery_経緯.md",
                &format!("{fm}# 経緯\n\n## 2026-10-20 の打ち合わせ\n納期の話。\n"),
            ),
            // 時点が読めない
            (
                "req/unknown.md",
                &format!("{fm}# 現在の結論\n時点の書いていない結論。\n"),
            ),
            // 範囲の外
            (
                "notes/memo.md",
                &format!("{fm}# 現在の結論\n（2026-01-01 時点）\n\n## 2026-12-01 の会\n"),
            ),
        ],
    )
}

#[test]
fn conclusions_newer_than_the_table() {
    let root = conclusion_bundle("conclusions");
    let cfg = format!("{CONCLUSIONS}[families]\nsuffix = [\"_経緯\"]\n");
    let v = json(&root, &cfg, &["conclusions"]);
    assert_eq!(v["kinds"], serde_json::json!(["conclusions"]));
    let got: Vec<(String, String, String, String, u64)> = v["conclusions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["rel"].as_str().unwrap().to_string(),
                x["as_of"].as_str().unwrap().to_string(),
                x["newer"].as_str().unwrap().to_string(),
                x["newer_rel"].as_str().unwrap().to_string(),
                x["newer_line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (
                "req/price.md".into(),
                "2026-11-01".into(),
                "2026-11-20".into(),
                "req/price.md".into(),
                14
            ),
            (
                "req/delivery.md".into(),
                "2026-10-01".into(),
                "2026-10-20".into(),
                "req/delivery_経緯.md".into(),
                7
            ),
        ],
        "{v}"
    );
    assert_eq!(
        v["undated"],
        serde_json::json!([{"rel": "req/unknown.md", "line": 5}])
    );
    // 印の検査と依存の検査はしていない
    assert_eq!(v["deps"], Value::Null);
    assert_eq!(v["marks"], 0);

    // 家族を宣言しなければ、経緯のページは別のページ（時点が読めない結論はない）
    let v = json(&root, CONCLUSIONS, &["conclusions"]);
    assert!(
        !v["conclusions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["rel"] == "req/delivery.md"),
        "{v}"
    );

    // テキスト
    let (_, out) = run(
        &root,
        &cfg,
        DriftOptions {
            kinds: vec!["conclusions".into()],
            ..DriftOptions::default()
        },
    )
    .unwrap();
    assert!(
        out.contains("req/price.md:7｜2026-11-01 時点｜14 行目「11/20 の確認会」が 2026-11-20"),
        "{out}"
    );
    assert!(
        out.contains("req/delivery.md:5｜2026-10-01 時点｜req/delivery_経緯.md:7「2026-10-20 の打ち合わせ」が 2026-10-20"),
        "{out}"
    );
    assert!(out.contains("req/unknown.md:5｜時点が読めない"), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn deps_whose_premise_changed_later() {
    let page = |at: &str, extra: &str| {
        format!("---\ntype: Note\n{extra}generated: {{ by: x, at: \"{at}\" }}\n---\n# 本文\n")
    };
    let root = bundle_dir(
        "deps",
        &[
            // keys: a は b を前提にする。b が 3 日後に更新
            (
                "a.md",
                &page("2026-11-01T00:00:00Z", "x-depends-on: [/b.md, /gone.md]\n"),
            ),
            ("b.md", &page("2026-11-04T00:00:00Z", "")),
            // reverse: c の affects が d を指す（d は c を前提にする）。差は 1 日以内なので見逃す
            ("c.md", &page("2026-11-02T12:00:00Z", "affects: [d.md]\n")),
            ("d.md", &page("2026-11-02T00:00:00Z", "")),
            // sources: e は会議の記録を出典にする
            (
                "e.md",
                &page(
                    "2026-10-01T00:00:00Z",
                    "sources:\n  - resource: /meetings/m1.md\n  - resource: https://example.com/x\n",
                ),
            ),
            ("meetings/m1.md", &page("2026-10-10T00:00:00Z", "")),
            // exclude に当たる前提
            (
                "f.md",
                &page("2026-10-01T00:00:00Z", "x-depends-on: [raw/t1.md]\n"),
            ),
            ("raw/t1.md", &page("2026-12-01T00:00:00Z", "")),
            // deprecated のページは見直さない
            (
                "g.md",
                &page(
                    "2026-10-01T00:00:00Z",
                    "status: deprecated\nx-depends-on: [b.md]\n",
                ),
            ),
        ],
    );
    let cfg = "[drift.deps]\nkeys = [\"x-depends-on\"]\nreverse = [\"affects\"]\nsources = true\nexclude = [\"raw/**\"]\n";
    let v = json(&root, cfg, &["deps"]);
    let got: Vec<(String, String, String, f64)> = v["deps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["from"].as_str().unwrap().to_string(),
                x["to"].as_str().unwrap().to_string(),
                x["via"].as_str().unwrap().to_string(),
                x["days"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("e.md".into(), "meetings/m1.md".into(), "出典".into(), 9.0),
            ("a.md".into(), "b.md".into(), "x-depends-on".into(), 3.0),
        ],
        "{v}"
    );
    assert_eq!(
        v["missing"],
        serde_json::json!([{"rel": "a.md", "target": "gone.md", "via": "x-depends-on"}])
    );
    // 猶予を 0 にすると reverse の依存も出る
    let v = json(
        &root,
        &cfg.replace("exclude", "grace_days = 0\nexclude"),
        &["deps"],
    );
    assert!(
        v["deps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["from"] == "d.md"
                && x["to"] == "c.md"
                && x["via"] == "affects（c.md から）"),
        "{v}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn kinds_are_chosen_and_checked() {
    let root = conclusion_bundle("kinds");
    // 種類を挙げなければ、宣言のあるものをすべて
    let v = json(&root, CONCLUSIONS, &[]);
    assert_eq!(
        v["kinds"],
        serde_json::json!(["marks", "conclusions", "deps"])
    );
    assert!(v["conclusions"].is_array());
    assert_eq!(v["deps"], Value::Null);
    // 宣言のない種類を挙げたら、その旨を出す
    let (_, out) = run(
        &root,
        "",
        DriftOptions {
            kinds: vec!["deps,conclusions".into()],
            ..DriftOptions::default()
        },
    )
    .unwrap();
    assert!(out.contains("[drift.conclusions]"), "{out}");
    assert!(out.contains("[drift.deps]"), "{out}");
    assert!(!out.contains("印の行"), "{out}");
    // 知らない種類
    let e = run(
        &root,
        "",
        DriftOptions {
            kinds: vec!["stale".into()],
            ..DriftOptions::default()
        },
    )
    .unwrap_err();
    assert!(e.contains("stale"), "{e}");
    let _ = std::fs::remove_dir_all(&root);
}

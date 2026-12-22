//! search: 主題のページの並びの内訳（`--explain`）、ページの種類ごとの重み（`[search.topic] weights`）、
//! 当たった節の見出しの一覧（`[search.outline]`）。

use okfast::aliases::Dictionary;
use okfast::bundle::Bundle;
use okfast::command::{self, Command, Context, SearchOptions};
use okfast::config::Config;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn bundle_dir(name: &str, pages: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("okfast-topics-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (rel, text) in pages {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn run(root: &Path, config: &str, terms: &[&str], opts: SearchOptions) -> String {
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
    let cmd = Command::Search {
        terms: terms.iter().map(|s| s.to_string()).collect(),
        opts,
    };
    command::run(&cmd, &cx, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

fn json(root: &Path, config: &str, terms: &[&str], opts: SearchOptions) -> Value {
    serde_json::from_str(&run(
        root,
        config,
        terms,
        SearchOptions { json: true, ..opts },
    ))
    .unwrap()
}

fn rels(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["rel"].as_str().unwrap().to_string())
        .collect()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.002
}

/// 結論のページと経緯のページ（家族）、辞書の boost、説明に語のある会議の記録、置き換えられたページ。
fn explain_bundle() -> PathBuf {
    let mut hist = "---\ntype: Req\ntitle: 保守契約の経緯\n---\n# 経緯\n".to_string();
    for d in 1..=4 {
        hist.push_str(&format!("## 2026-01-0{d} 定例\n保守の話 {d}。\n"));
    }
    bundle_dir(
        "explain",
        &[
            (
                "glossary.md",
                "---\ntype: Glossary\n---\n| 概念 | 呼び名 | 主題のページ |\n|---|---|---|\n| 保守 | サポート枠 | [保守契約](req/credit.md) |\n",
            ),
            (
                "req/credit.md",
                "---\ntype: Req\ntitle: 保守契約\n---\n# 現在の結論\n保守の上限は 100 万円。\n",
            ),
            ("req/credit_経緯.md", &hist),
            (
                "meet/m1.md",
                "---\ntype: Meeting\ntitle: 定例\ndescription: 上限の話\n---\n# 議事\n保守の上限を話した。\n",
            ),
            (
                "old.md",
                "---\ntype: Req\ntitle: 保守の上限\nstatus: deprecated\nsuperseded_by: req/credit.md\n---\n# 結論\n保守の上限は 50 万円。\n",
            ),
        ],
    )
}

const EXPLAIN_CFG: &str = r#"
[[aliases.table]]
pages = { path = "glossary.md" }
concept = "概念"
names = "呼び名"
boost = "主題のページ"

[search]
exclude = ["glossary.md"]
topic_keys = ["title", "description"]

[families]
suffix = ["_経緯"]
"#;

#[test]
fn explain_breaks_down_the_topic_order() {
    let root = explain_bundle();
    let terms = ["保守", "上限"];
    let plain = json(&root, EXPLAIN_CFG, &terms, SearchOptions::default());
    assert_eq!(plain["explain"], Value::Null, "{plain}");
    let v = json(
        &root,
        EXPLAIN_CFG,
        &terms,
        SearchOptions {
            explain: true,
            ..SearchOptions::default()
        },
    );
    // 内訳を足しても、ほかの出力は変わらない
    let mut without = v.clone();
    without["explain"] = Value::Null;
    assert_eq!(without, plain);

    let x = &v["explain"];
    assert_eq!(x["topic_idf"], "lines");
    let topics = x["topics"].as_array().unwrap();
    assert_eq!(rels(x, "topics"), rels(&v, "topics"), "{v}");
    let sum: f64 = topics[0]["terms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| f(&t["weight"]))
        .sum();
    assert!(close(sum, f(&x["weight_sum"])), "{x}");

    let by = |rel: &str| topics.iter().find(|t| t["rel"] == rel).unwrap().clone();
    for (i, t) in topics.iter().enumerate() {
        assert_eq!(t["rank"], i + 1);
        // 度合いの計算をし直せる: 当たった語の重さ ÷ 全部の重さ
        let got: f64 = t["terms"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["matched"] == true)
            .map(|e| f(&e["weight"]))
            .sum();
        assert!(close(f(&t["raw"]), got / f(&x["weight_sum"])), "{t}");
        assert!(
            f(&t["share"]) + 0.002 >= f(&t["raw"]) * f(&t["status"]),
            "{t}"
        );
        assert!(
            close(f(&t["order"]), f(&t["share"]) * f(&t["weight"])),
            "{t}"
        );
        assert!(
            close(f(&t["mult"]), (1.0 + f(&t["share"])) * f(&t["status"])),
            "{t}"
        );
        // JSON の topics の度合いと同じ
        assert_eq!(t["share"], v["topics"][i]["topic"], "{t}");
    }

    // 結論のページ: 「保守」は題名と辞書の boost、「上限」は当たらない
    let credit = by("req/credit.md");
    assert_eq!(credit["terms"][0]["boost"], true, "{credit}");
    assert_eq!(credit["terms"][0]["keys"], serde_json::json!(["title"]));
    assert_eq!(credit["terms"][1]["matched"], false);
    assert_eq!(credit["family"], "req/credit.md");
    // 経緯のページ: 題名の「保守」と、家族の代表が指された boost
    let hist = by("req/credit_経緯.md");
    assert_eq!(
        hist["terms"][0]["keys"],
        serde_json::json!(["title"]),
        "{hist}"
    );
    assert_eq!(hist["terms"][0]["boost"], true);
    assert_eq!(hist["family"], "req/credit.md");
    // 家族の当たった行の数は合計（代表と付随するページで同じ）
    assert_eq!(credit["hits"], hist["hits"]);
    // 会議の記録: 「上限」は説明に当たる
    let m1 = by("meet/m1.md");
    assert_eq!(
        m1["terms"][1]["keys"],
        serde_json::json!(["description"]),
        "{m1}"
    );
    assert_eq!(m1["terms"][0]["matched"], false);
    assert_eq!(m1["family"], Value::Null);
    // 置き換えられたページは status の倍率で下がる
    let old = by("old.md");
    assert_eq!(old["status"], 0.5, "{old}");
    assert_eq!(old["raw"], 1.0);
    assert_eq!(old["share"], 0.5);
    assert_eq!(old["mult"], 0.75);

    // テキスト
    let text = run(
        &root,
        EXPLAIN_CFG,
        &terms,
        SearchOptions {
            explain: true,
            ..SearchOptions::default()
        },
    );
    assert!(text.contains("## 主題のページの内訳"), "{text}");
    assert!(text.contains("「保守」"), "{text}");
    assert!(text.contains("← title・辞書の boost"), "{text}");
    assert!(text.contains("（家族: req/credit.md）"), "{text}");
    assert!(text.contains("status 0.5"), "{text}");
    assert!(
        !run(&root, EXPLAIN_CFG, &terms, SearchOptions::default())
            .contains("## 主題のページの内訳")
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 同じ題名の語を持つ、まとめのページと会議の記録（会議の記録の方が当たる行が多い）。
fn weight_bundle() -> PathBuf {
    bundle_dir(
        "weights",
        &[
            (
                "req/credit.md",
                "---\ntype: Req\ntitle: 保守契約\n---\n# 現在の結論\n保守契約の上限は 100 万円。\n",
            ),
            (
                "meet/2026-01-10.md",
                "---\ntype: Meeting\ntitle: 保守契約の定例\n---\n# 議事\n保守契約の話 1。\n保守契約の話 2。\n保守契約の話 3。\n保守契約の話 4。\n\n# 現在の結論\n保守契約は継続。\n",
            ),
            (
                "references/memo.md",
                "---\ntype: Memo\ntitle: 保守契約のメモ\n---\n# メモ\n保守契約の話 A。\n保守契約の話 B。\n保守契約の話 C。\n保守契約の話 D。\n",
            ),
        ],
    )
}

const MUST: &str = "[search.must_read]\nheadings = [\"現在の結論\"]\ntopics = 1\n";

#[test]
fn topic_weights_change_only_the_order() {
    let root = weight_bundle();
    let terms = ["保守契約"];
    let must_of = |v: &Value| -> Vec<String> {
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["must"] == true)
            .map(|r| r["rel"].as_str().unwrap().to_string())
            .collect()
    };
    let scores = |v: &Value| -> Vec<(String, u64, f64)> {
        let mut x: Vec<(String, u64, f64)> = ["ranges", "rest"]
            .iter()
            .flat_map(|k| v[*k].as_array().unwrap().iter())
            .map(|r| {
                (
                    r["rel"].as_str().unwrap().to_string(),
                    r["from"].as_u64().unwrap(),
                    f(&r["score"]),
                )
            })
            .collect();
        x.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        x
    };
    // 重みなし: 度合いが同じなので、当たった行の多いページから
    let v = json(&root, MUST, &terms, SearchOptions::default());
    assert_eq!(
        rels(&v, "topics"),
        ["meet/2026-01-10.md", "references/memo.md", "req/credit.md"],
        "{v}"
    );
    assert_eq!(must_of(&v), ["meet/2026-01-10.md"]);
    let empty = json(
        &root,
        &format!("{MUST}[search.topic]\nweights = []\n"),
        &terms,
        SearchOptions::default(),
    );
    assert_eq!(empty, v);

    // 会議の記録（type）とメモ（path）を下げる
    let cfg = format!(
        "{MUST}[search.topic]\nweights = [\n  {{ pages = {{ type = \"Meeting\" }}, weight = 0.5 }},\n  {{ pages = {{ path = \"references/**\" }}, weight = 0.7 }},\n]\n"
    );
    let w = json(&root, &cfg, &terms, SearchOptions::default());
    assert_eq!(
        rels(&w, "topics"),
        ["req/credit.md", "references/memo.md", "meet/2026-01-10.md"],
        "{w}"
    );
    // 必ず読む範囲は並びの上位から
    assert_eq!(must_of(&w), ["req/credit.md"], "{w}");
    // 表示する度合い（topic）は重みを掛ける前のまま
    for t in w["topics"].as_array().unwrap() {
        assert_eq!(t["topic"], 1.0, "{t}");
    }
    // 行の点は変えない（必ず読む範囲の入れ替わりで候補の顔ぶれは変わるので、両方にある範囲で比べる）
    let (a, b) = (scores(&v), scores(&w));
    let mut common = 0;
    for x in &a {
        if let Some(y) = b.iter().find(|y| y.0 == x.0 && y.1 == x.1) {
            assert!(close(x.2, y.2), "{x:?} {y:?}");
            common += 1;
        }
    }
    assert!(common >= 3, "{a:?} {b:?}");

    // 内訳に重みと並べる値が出る
    let e = json(
        &root,
        &cfg,
        &terms,
        SearchOptions {
            explain: true,
            ..SearchOptions::default()
        },
    );
    let ts = e["explain"]["topics"].as_array().unwrap();
    assert_eq!(ts[0]["weight"], 1.0);
    assert_eq!(ts[1]["weight"], 0.7);
    assert_eq!(ts[1]["order"], 0.7);
    assert_eq!(ts[2]["weight"], 0.5);

    // 複数に当たるページは掛け合わせる
    let both = format!(
        "{MUST}[search.topic]\nweights = [\n  {{ pages = {{ type = \"Meeting\" }}, weight = 0.5 }},\n  {{ pages = {{ path = \"meet/**\" }}, weight = 0.5 }},\n]\n"
    );
    let e = json(
        &root,
        &both,
        &terms,
        SearchOptions {
            explain: true,
            ..SearchOptions::default()
        },
    );
    let m = e["explain"]["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["rel"] == "meet/2026-01-10.md")
        .unwrap()
        .clone();
    assert_eq!(m["weight"], 0.25, "{m}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn topic_weights_are_validated() {
    for bad in [
        "[search.topic]\nweights = [{ pages = { type = \"Meeting\" }, weight = -1 }]\n",
        "[search.topic]\nweights = [{ pages = { type = \"Meeting\" } }]\n",
        "[search.topic]\nweights = [{ pages = { path = \"[\" }, weight = 1 }]\n",
        "[search.topic]\nother = 1\n",
    ] {
        assert!(Config::parse(bad, None).is_err(), "{bad}");
    }
    let ok = Config::parse(
        "[search.topic]\nweights = [{ pages = { type = [\"Meeting\", \"Log\"], path = \"meet/**\" }, weight = 2 }]\n",
        None,
    )
    .unwrap();
    assert_eq!(ok.search.topic.weights.len(), 1);
}

/// 日付ごとの節が 10 ある経緯のページ（1 つの節だけ 2 語に当たる）と、結論のページ。
fn outline_bundle() -> PathBuf {
    let mut hist = "---\ntype: Req\ntitle: 保守契約の経緯\n---\n# 経緯\n".to_string();
    for d in 1..=10 {
        hist.push_str(&format!("\n## 2026-01-{d:02} 定例\n保守契約の話 {d}。\n"));
        if d == 7 {
            hist.push_str("保守契約の上限を決めた。\n");
        }
    }
    bundle_dir(
        "outline",
        &[
            (
                "req/credit.md",
                "---\ntype: Req\ntitle: 保守契約\n---\n# 現在の結論\n保守契約の上限は 100 万円。\n",
            ),
            ("req/credit_経緯.md", &hist),
            (
                "notes/other.md",
                "---\ntype: Note\n---\n# 雑記\n保守契約の話。\n",
            ),
        ],
    )
}

const OUTLINE_CFG: &str = r#"
[search.recent]
date_sources = ["heading"]

[families]
suffix = ["_経緯"]
"#;

#[test]
fn outline_lists_hit_sections_of_topic_pages() {
    let root = outline_bundle();
    let terms = ["保守契約", "上限"];
    let v = json(&root, OUTLINE_CFG, &terms, SearchOptions::default());
    let o = v["outline"].as_array().unwrap();
    // 当たった節が 8 以上のページだけ（結論のページは 1 節）
    assert_eq!(rels(&v, "outline"), ["req/credit_経緯.md"], "{v}");
    let pg = &o[0];
    assert_eq!(pg["total"], 10);
    let secs = pg["sections"].as_array().unwrap();
    assert_eq!(secs.len(), 10);
    // ページの中の順。見出しの階層・日付・当たった語の数
    let froms: Vec<u64> = secs.iter().map(|s| s["from"].as_u64().unwrap()).collect();
    assert!(froms.windows(2).all(|w| w[0] < w[1]), "{froms:?}");
    assert_eq!(
        secs[0]["headings"],
        serde_json::json!(["経緯", "2026-01-01 定例"])
    );
    assert_eq!(secs[0]["heading"], "2026-01-01 定例");
    assert_eq!(secs[0]["date"], "2026-01-01");
    assert_eq!(secs[6]["groups"], 2);
    assert_eq!(secs[6]["hits"], 2);
    assert_eq!(secs[0]["groups"], 1);
    // 返した範囲に入った節には印
    let returned: Vec<(u64, u64)> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["rel"] == "req/credit_経緯.md")
        .map(|r| (r["from"].as_u64().unwrap(), r["to"].as_u64().unwrap()))
        .collect();
    assert!(!returned.is_empty(), "{v}");
    for s in secs {
        let (a, b) = (s["from"].as_u64().unwrap(), s["to"].as_u64().unwrap());
        let hit = returned.iter().any(|&(x, y)| x <= b && a <= y);
        assert_eq!(s["returned"], hit, "{s}");
    }
    // 一覧を足しても範囲・順位は変わらない
    let off = json(
        &root,
        OUTLINE_CFG,
        &terms,
        SearchOptions {
            outline: Some(false),
            ..SearchOptions::default()
        },
    );
    assert_eq!(off["outline"], serde_json::json!([]));
    assert_eq!(off["ranges"], v["ranges"]);
    assert_eq!(off["rest"], v["rest"]);

    // 上限を超えたら、当たった語の多い節から残し、ページの中の順に並べる
    let few = json(
        &root,
        OUTLINE_CFG,
        &terms,
        SearchOptions {
            outline_max: Some(3),
            ..SearchOptions::default()
        },
    );
    let pg = &few["outline"][0];
    assert_eq!(pg["total"], 10);
    let s = pg["sections"].as_array().unwrap();
    assert_eq!(s.len(), 3);
    assert!(s.iter().any(|x| x["groups"] == 2), "{pg}");
    let froms: Vec<u64> = s.iter().map(|x| x["from"].as_u64().unwrap()).collect();
    assert!(froms.windows(2).all(|w| w[0] < w[1]), "{froms:?}");
    let zero = json(
        &root,
        OUTLINE_CFG,
        &terms,
        SearchOptions {
            outline_max: Some(0),
            ..SearchOptions::default()
        },
    );
    assert_eq!(zero["outline"], serde_json::json!([]));

    // 設定: 下限・止める・対象の主題のページの数
    let cfg = |extra: &str| format!("{OUTLINE_CFG}[search.outline]\n{extra}\n");
    let v = json(
        &root,
        &cfg("min_sections = 11"),
        &terms,
        SearchOptions::default(),
    );
    assert_eq!(v["outline"], serde_json::json!([]));
    let v = json(
        &root,
        &cfg("enabled = false"),
        &terms,
        SearchOptions::default(),
    );
    assert_eq!(v["outline"], serde_json::json!([]));
    let v = json(
        &root,
        &cfg("enabled = false"),
        &terms,
        SearchOptions {
            outline: Some(true),
            ..SearchOptions::default()
        },
    );
    assert_eq!(rels(&v, "outline"), ["req/credit_経緯.md"]);
    let v = json(&root, &cfg("topics = 0"), &terms, SearchOptions::default());
    assert_eq!(v["outline"], serde_json::json!([]));
    let v = json(&root, &cfg("max = 2"), &terms, SearchOptions::default());
    assert_eq!(v["outline"][0]["sections"].as_array().unwrap().len(), 2);
    // 家族がなく、経緯のページを重みで下げると、主題のページの 2 位になる（topics = 1 なら対象外）
    let v = json(
        &root,
        "[search.recent]\ndate_sources = [\"heading\"]\n[search.outline]\ntopics = 1\n[search.topic]\nweights = [{ pages = { path = \"**/*_経緯.md\" }, weight = 0.5 }]\n",
        &terms,
        SearchOptions::default(),
    );
    assert_eq!(v["topics"][0]["rel"], "req/credit.md", "{v}");
    assert_eq!(v["outline"], serde_json::json!([]), "{v}");
    // 家族があれば、付随するページも代表のページと 1 つと数える
    let v = json(&root, &cfg("topics = 1"), &terms, SearchOptions::default());
    assert_eq!(rels(&v, "outline"), ["req/credit_経緯.md"], "{v}");

    // テキスト
    let text = run(&root, OUTLINE_CFG, &terms, SearchOptions::default());
    assert!(text.contains("## 節の見出しの一覧"), "{text}");
    assert!(
        text.contains("### req/credit_経緯.md（当たった節 10）"),
        "{text}"
    );
    assert!(
        text.contains("［2026-01-07｜§経緯 > 2026-01-07 定例］ 語 2・行 2"),
        "{text}"
    );
    let text = run(
        &root,
        OUTLINE_CFG,
        &terms,
        SearchOptions {
            outline_max: Some(3),
            ..SearchOptions::default()
        },
    );
    assert!(
        text.contains("### req/credit_経緯.md（当たった節 10。当たった語の多い 3 節）"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

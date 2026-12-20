//! search: 新しい結論から、置き換えた前の結論へさかのぼる（`superseded_by` の逆引き・変更の印の逆引き）。

use okfast::aliases::Dictionary;
use okfast::bundle::Bundle;
use okfast::command::{self, Command, Context, SearchOptions};
use okfast::config::Config;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn bundle_dir(name: &str, pages: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("okfast-back-{name}-{}", std::process::id()));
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

fn json(root: &Path, config: &str, terms: &[&str]) -> Value {
    let out = run(
        root,
        config,
        terms,
        SearchOptions {
            json: true,
            ..SearchOptions::default()
        },
    );
    serde_json::from_str(&out).unwrap()
}

fn range<'v>(v: &'v Value, rel: &str) -> &'v Value {
    v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rel"] == rel)
        .unwrap_or_else(|| panic!("{rel}: {v}"))
}

fn backs(r: &Value) -> Vec<(String, u64, String)> {
    r["supersedes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["rel"].as_str().unwrap().to_string(),
                b["depth"].as_u64().unwrap(),
                b["via"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn decision(status: Option<&str>, superseded_by: Option<&str>, extra: &str, body: &str) -> String {
    let mut fm = String::from("---\ntype: Decision\n");
    if let Some(s) = status {
        fm.push_str(&format!("status: {s}\n"));
    }
    if let Some(s) = superseded_by {
        fm.push_str(&format!("superseded_by: {s}\n"));
    }
    fm.push_str(extra);
    format!(
        "{fm}generated: {{ by: human:someone, at: 2026-10-01T00:00:00Z }}\n---\n# 決定\n\n## 決定\n{body}\n"
    )
}

#[test]
fn ranges_list_the_pages_they_replaced() {
    let d1 = decision(
        Some("deprecated"),
        Some("d-1002.md"),
        "",
        "Widget Pro の価格は据え置き。",
    );
    let d2 = decision(
        Some("deprecated"),
        Some("/decisions/d-1003.md"),
        "",
        "Widget Pro の価格は未定。",
    );
    let d3 = decision(None, None, "", "Widget Pro の価格は改定。");
    // deprecated でないページの superseded_by は使わない（§5.4）
    let stray = decision(None, Some("d-1003.md"), "", "Widget Pro の箱。");
    // 輪
    let x = decision(
        Some("deprecated"),
        Some("y.md"),
        "",
        "Widget Pro の色は青。",
    );
    let y = decision(
        Some("deprecated"),
        Some("x.md"),
        "",
        "Widget Pro の色は赤。",
    );
    // バンドル独自の前を指すキー
    let o = decision(None, None, "", "Widget Pro の名前は旧名。");
    let n = decision(
        None,
        None,
        "x-supersedes: o.md\n",
        "Widget Pro の名前は新名。",
    );
    let root = bundle_dir(
        "pages",
        &[
            ("decisions/d-1001.md", &d1),
            ("decisions/d-1002.md", &d2),
            ("decisions/d-1003.md", &d3),
            ("decisions/stray.md", &stray),
            ("decisions/x.md", &x),
            ("decisions/y.md", &y),
            ("decisions/o.md", &o),
            ("decisions/n.md", &n),
        ],
    );

    let v = json(&root, "", &["改定"]);
    let r = range(&v, "decisions/d-1003.md");
    assert_eq!(
        backs(r),
        vec![
            ("decisions/d-1002.md".into(), 1, "superseded_by".into()),
            ("decisions/d-1001.md".into(), 2, "superseded_by".into()),
        ],
        "{v}"
    );
    assert_eq!(r["supersedes_more"], false);
    let b = &r["supersedes"][0];
    assert_eq!(b["status"], "deprecated");
    // 結果に範囲がなければページの冒頭。日付は generated.at
    assert_eq!(b["date"], "2026-10-01");
    assert_eq!(b["heading"], "決定");

    // chain_max で止める
    let v = json(&root, "[search.timeline]\nchain_max = 1\n", &["改定"]);
    let r = range(&v, "decisions/d-1003.md");
    assert_eq!(backs(r).len(), 1, "{v}");
    assert_eq!(r["supersedes_more"], true);
    let text = run(
        &root,
        "[search.timeline]\nchain_max = 1\n",
        &["改定"],
        SearchOptions::default(),
    );
    assert!(
        text.contains("  ← 置き換えた前（superseded_by の逆）: decisions/d-1002.md:"),
        "{text}"
    );
    assert!(
        text.contains("［2026-10-01｜§決定］（status: deprecated）"),
        "{text}"
    );
    assert!(
        text.contains("  ← さらに前がある（1 段までで止めた"),
        "{text}"
    );

    // 2 段前は矢印を重ねる
    let text = run(&root, "", &["改定"], SearchOptions::default());
    assert!(
        text.contains("  ←← 置き換えた前（superseded_by の逆・2 段前）: decisions/d-1001.md:"),
        "{text}"
    );

    // 輪は 1 度だけ
    let v = json(&root, "", &["赤"]);
    assert_eq!(
        backs(range(&v, "decisions/y.md")),
        vec![("decisions/x.md".into(), 1, "superseded_by".into())],
        "{v}"
    );

    // 独自のキー
    let cfg = "[search.status]\nsupersedes_keys = [\"x-supersedes\"]\n";
    let v = json(&root, cfg, &["新名"]);
    assert_eq!(
        backs(range(&v, "decisions/n.md")),
        vec![("decisions/o.md".into(), 1, "x-supersedes".into())],
        "{v}"
    );
    let v = json(&root, "", &["新名"]);
    assert!(backs(range(&v, "decisions/n.md")).is_empty(), "{v}");

    // back = false なら添えない
    let v = json(&root, "[search.status]\nback = false\n", &["改定"]);
    assert!(backs(range(&v, "decisions/d-1003.md")).is_empty(), "{v}");

    // back_ranges: 1 段前のページを必ず読む範囲に足す
    let v = json(&root, "[search.status]\nback_ranges = true\n", &["改定"]);
    let r = range(&v, "decisions/d-1002.md");
    assert_eq!(r["must"], true, "{v}");
    assert_eq!(r["back_of"], "decisions/d-1003.md");
    assert!(
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["rel"] != "decisions/d-1001.md"),
        "{v}"
    );
    let text = run(
        &root,
        "[search.status]\nback_ranges = true\n",
        &["改定"],
        SearchOptions::default(),
    );
    assert!(
        text.contains("置き換えた前: decisions/d-1003.md の前"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

const TL_CFG: &str = r#"
[search.recent]
date_sources = ["table_row", "frontmatter:date"]

[search.timeline]
kinds = [{ name = "conclusion", pattern = "【結論】" }]
superseded = ["【結論・{date}に変更】"]
"#;

fn timeline_bundle(name: &str) -> PathBuf {
    bundle_dir(
        name,
        &[
            (
                "notes/decisions.md",
                "---
type: Log
generated: { by: human:someone, at: 2026-11-25T00:00:00Z }
---
# 決定の一覧
| 日 | 内容 |
|---|---|
| 11/20 | 【結論】Widget Pro の価格は改定 |
",
            ),
            (
                "meetings/1001.md",
                "---
type: Meeting
date: 2026-10-01
---
# 10/1 の会議
【結論・11/20に変更】Widget Pro の価格は据え置き（→ [11/20](/notes/decisions.md)）
",
            ),
            (
                "meetings/0901.md",
                "---
type: Meeting
date: 2026-09-01
---
# 9/1 の会議
【結論・10/1に変更】Widget Pro の価格は未定（→ [10/1](/meetings/1001.md)）
",
            ),
            (
                "meetings/other.md",
                "---
type: Meeting
date: 2026-08-01
---
# 8/1 の会議
【結論・8/2に変更】Widget Pro の色は青
【結論】Widget Pro の色は赤
",
            ),
        ],
    )
}

#[test]
fn timeline_lists_the_lines_that_were_replaced() {
    let root = timeline_bundle("timeline");
    let v = json(&root, TL_CFG, &["改定"]);
    let tl = v["timeline"].as_array().unwrap();
    let at = |rel: &str| -> &Value {
        tl.iter()
            .find(|e| e["rel"] == rel)
            .unwrap_or_else(|| panic!("{rel}: {v}"))
    };
    // 最新の行に前の行
    let latest = at("notes/decisions.md");
    assert_eq!(latest["back"], false);
    assert_eq!(
        latest["previous"],
        serde_json::json!([{
            "date": "2026-10-01",
            "rel": "meetings/1001.md",
            "line": 6,
            "text": "【結論・11/20に変更】Widget Pro の価格は据え置き（→ [11/20](/notes/decisions.md)）"
        }]),
        "{v}"
    );
    // 範囲の外の前の行を足す。その前の行も（chain_max 段まで）
    let prev = at("meetings/1001.md");
    assert_eq!(prev["back"], true);
    assert_eq!(prev["chain_end"], "latest");
    assert_eq!(prev["latest"]["rel"], "notes/decisions.md");
    assert_eq!(prev["previous"][0]["rel"], "meetings/0901.md");
    let older = at("meetings/0901.md");
    assert_eq!(older["back"], true);
    // 関係のない印の行は足さない
    assert!(tl.iter().all(|e| e["rel"] != "meetings/other.md"), "{v}");
    // 新しい順
    let dates: Vec<&str> = tl.iter().map(|e| e["date"].as_str().unwrap()).collect();
    let mut sorted = dates.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(dates, sorted);

    let text = run(&root, TL_CFG, &["改定"], SearchOptions::default());
    assert!(
        text.contains("｜← 前: meetings/1001.md:6（2026-10-01「【結論・11/20に変更】Widget Pro の価格は据え置き"),
        "{text}"
    );
    assert!(text.contains("｜（前の行として足した行）"), "{text}");

    // chain_max = 1 なら 1 段だけ
    let v = json(&root, &format!("{TL_CFG}chain_max = 1\n"), &["改定"]);
    let tl = v["timeline"].as_array().unwrap();
    assert!(tl.iter().any(|e| e["rel"] == "meetings/1001.md"), "{v}");
    assert!(tl.iter().all(|e| e["rel"] != "meetings/0901.md"), "{v}");

    // exclude のページの印の行は探さない
    let v = json(
        &root,
        &format!("[search]\nexclude = [\"meetings/**\"]\n{TL_CFG}"),
        &["改定"],
    );
    let tl = v["timeline"].as_array().unwrap();
    assert!(
        tl.iter()
            .all(|e| e["previous"].as_array().unwrap().is_empty()),
        "{v}"
    );

    // back = false なら今までどおり
    let v = json(&root, &format!("{TL_CFG}back = false\n"), &["改定"]);
    let tl = v["timeline"].as_array().unwrap();
    assert_eq!(tl.len(), 1, "{v}");
    assert!(tl[0]["previous"].as_array().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

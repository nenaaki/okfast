//! search（読む範囲）: 節の単位、長い節の切り出し、BM25 の順位、新しい記録、必ず読む範囲、JSON。

use okfast::aliases::Dictionary;
use okfast::bundle::Bundle;
use okfast::command::{self, Command, Context, SearchOptions};
use okfast::config::Config;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn bundle_dir(name: &str, pages: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("okfast-ranges-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (rel, text) in pages {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn run(root: &Path, config: &str, terms: &[&str], opts: SearchOptions) -> (u8, String) {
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
    let code = command::run(&cmd, &cx, &mut out).unwrap();
    (code, String::from_utf8(out).unwrap())
}

fn json(root: &Path, config: &str, terms: &[&str], opts: SearchOptions) -> Value {
    let (_, out) = run(root, config, terms, SearchOptions { json: true, ..opts });
    serde_json::from_str(&out).unwrap()
}

fn spans(v: &Value) -> Vec<(String, u64, u64)> {
    v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["rel"].as_str().unwrap().to_string(),
                r["from"].as_u64().unwrap(),
                r["to"].as_u64().unwrap(),
            )
        })
        .collect()
}

const FM: &str = "---\ntype: Note\n---\n";

#[test]
fn section_is_the_unit() {
    // 答えの行（1.2 万円）には語がないが、同じ節に当たりがあるので範囲に入る
    let body = format!(
        "{FM}# 概要\nWidget の説明。\n\n## 価格\n価格は次のとおり。\n\n- 1 台 1.2 万円\n\n## 保守\n別の話。\n"
    );
    let root = bundle_dir("unit", &[("a.md", &body)]);
    let v = json(&root, "", &["価格"], SearchOptions::default());
    // ファイル上の行: 4 # 概要 / 7 ## 価格 / 10 - 1 台 1.2 万円 / 12 ## 保守
    assert_eq!(spans(&v), vec![("a.md".into(), 7, 10)]);
    let r = &v["ranges"][0];
    assert_eq!(r["heading"], "価格");
    assert_eq!(r["headings"], serde_json::json!(["概要", "価格"]));
    assert_eq!(r["partial"], false);
    assert_eq!(r["hits"].as_array().unwrap().len(), 2);

    let (code, text) = run(&root, "", &["価格"], SearchOptions::default());
    assert_eq!(code, 0);
    assert!(text.contains("a.md:7-10［§概要 > 価格］"), "{text}");
    let (code, _) = run(&root, "", &["存在しない"], SearchOptions::default());
    assert_eq!(code, 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn long_section_is_windowed() {
    let mut body = format!("{FM}# 長い節\n");
    for i in 0..60 {
        if i == 10 || i == 13 || i == 50 {
            body.push_str(&format!("行 {i} 価格\n"));
        } else {
            body.push_str(&format!("行 {i}\n"));
        }
    }
    let root = bundle_dir("long", &[("a.md", &body)]);
    let cfg = "[search.sections]\nmax_lines = 40\nwindow = 2\n";
    let v = json(
        &root,
        cfg,
        &["価格"],
        SearchOptions {
            per_page: 0,
            ..SearchOptions::default()
        },
    );
    // 見出しは 4 行目、「行 i」は 5 + i 行目。10 と 13 の切り出しはつながる
    let mut got = spans(&v);
    got.sort();
    assert_eq!(got, vec![("a.md".into(), 13, 20), ("a.md".into(), 53, 57)]);
    assert!(
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["partial"] == true)
    );
    assert_eq!(v["ranges"][0]["section"], serde_json::json!([4, 64]));
    let (_, text) = run(&root, cfg, &["価格"], SearchOptions::default());
    assert!(text.contains("節 4-64 の一部"), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn rare_terms_weigh_more() {
    // 「部品」はどこにでもある、「保守」は 1 行だけ。保守の節が上に来る
    let mut common = format!("{FM}# 一覧\n");
    for i in 0..20 {
        common.push_str(&format!("部品 {i}\n"));
    }
    let root = bundle_dir(
        "bm25",
        &[
            ("a.md", &common),
            ("b.md", &format!("{FM}# 保守\n保守の契約は年単位。\n")),
        ],
    );
    let v = json(&root, "", &["部品", "保守"], SearchOptions::default());
    assert_eq!(v["ranges"][0]["rel"], "b.md");
    let s0 = v["ranges"][0]["score"].as_f64().unwrap();
    let s1 = v["ranges"][1]["score"].as_f64().unwrap();
    assert!(s0 > s1, "{s0} {s1}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn per_page_and_top() {
    let body = format!("{FM}# A\n価格 a\n# B\n価格 b\n# C\n価格 c\n");
    let root = bundle_dir(
        "limits",
        &[("a.md", &body), ("b.md", &format!("{FM}# X\n価格 x\n"))],
    );
    let v = json(&root, "", &["価格"], SearchOptions::default());
    let rels: Vec<String> = spans(&v).into_iter().map(|s| s.0).collect();
    assert_eq!(rels.iter().filter(|r| *r == "a.md").count(), 2);
    assert_eq!(v["rest"].as_array().unwrap().len(), 1);
    let v = json(
        &root,
        "",
        &["価格"],
        SearchOptions {
            top: 1,
            per_page: 0,
            ..SearchOptions::default()
        },
    );
    assert_eq!(v["ranges"].as_array().unwrap().len(), 1);
    assert_eq!(v["total_ranges"], 4);
    let _ = std::fs::remove_dir_all(&root);
}

const DATED: &str = "[search.recent]\ncount = 1\ndate_sources = [\"table_row\", \"heading\"]\n";

fn dated_bundle(name: &str) -> PathBuf {
    let mut log = format!("{FM}# 一覧\n");
    for i in 0..10 {
        log.push_str(&format!("価格 価格 価格 {i}\n"));
    }
    bundle_dir(
        name,
        &[
            ("a.md", &log),
            (
                "m.md",
                &format!(
                    "{FM}# 2026-04-01 定例\n価格の話が少し出た、ほかは長い議題ばかりだった\n\
# 2025-01-01 定例\n価格の話が少し出た、ほかは長い議題ばかりだった\n"
                ),
            ),
            (
                "t.md",
                &format!(
                    "{FM}# 記録\n| 日付 | 内容 |\n|---|---|\n| 2026-02-01 | 価格の改定、ほかにもいろいろな事情があって長い |\n"
                ),
            ),
        ],
    )
}

#[test]
fn recent_ranges_are_added() {
    let root = dated_bundle("recent");
    let v = json(
        &root,
        DATED,
        &["価格"],
        SearchOptions {
            top: 1,
            ..SearchOptions::default()
        },
    );
    let ranges = v["ranges"].as_array().unwrap();
    assert_eq!(ranges.len(), 2, "{v}");
    assert_eq!(ranges[0]["rel"], "a.md");
    assert_eq!(ranges[0]["date"], Value::Null);
    assert_eq!(ranges[1]["rel"], "m.md");
    assert_eq!(ranges[1]["recent"], true);
    assert_eq!(ranges[1]["date"], "2026-04-01");

    let v = json(
        &root,
        DATED,
        &["価格"],
        SearchOptions {
            since: Some("2026-01-15".into()),
            ..SearchOptions::default()
        },
    );
    let mut got: Vec<(String, String)> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["rel"].as_str().unwrap().into(),
                r["date"].as_str().unwrap().into(),
            )
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            ("m.md".into(), "2026-04-01".into()),
            ("t.md".into(), "2026-02-01".into())
        ]
    );

    let v = json(
        &root,
        DATED,
        &["価格"],
        SearchOptions {
            sort_date: true,
            ..SearchOptions::default()
        },
    );
    let dates: Vec<&Value> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["date"])
        .collect();
    assert_eq!(dates[0], "2026-04-01");
    assert_eq!(dates[1], "2026-02-01");
    assert!(
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["recent"] == false)
    );

    // 日付の取り方がなければ足さない。--since はエラー
    let (_, text) = run(&root, "", &["価格"], SearchOptions::default());
    assert!(text.contains("新しい記録は足さない"), "{text}");
    let bundle = Bundle::load(&root).unwrap();
    let config = Config::default();
    let dict = Dictionary::build(&bundle, &config.aliases).unwrap();
    let cx = Context {
        bundle: &bundle,
        dict: &dict,
        config: &config,
        has_config: false,
    };
    let cmd = Command::Search {
        terms: vec!["価格".into()],
        opts: SearchOptions {
            since: Some("2026-01-01".into()),
            ..SearchOptions::default()
        },
    };
    assert!(command::run(&cmd, &cx, &mut Vec::new()).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn must_read_sections_and_pages() {
    let widget = "---\ntype: Product\ntitle: Widget\ncredibility: A\n---\n# 概要\nWidget の説明。\n## 未決事項\n- 保守の扱い\n## 価格\n1 万円\n";
    let root = bundle_dir(
        "must",
        &[
            ("notes/widget.md", widget),
            (
                "decisions/list.md",
                &format!("{FM}| 日付 | 決定 |\n|---|---|\n| 2026-03-02 | Widget を出す |\n"),
            ),
        ],
    );
    let cfg = "[search]\nexclude = [\"decisions/**\"]\nshow_keys = [\"credibility\"]\n\
[search.must_read]\nheadings = [\"未決\"]\npages = [{ path = \"decisions/*.md\", top = 1 }]\n";
    let v = json(&root, cfg, &["Widget"], SearchOptions::default());
    let ranges = v["ranges"].as_array().unwrap();
    // 題名に当たったページの「未決事項」の節（語の当たりなし）と、exclude にある決まったページ
    assert_eq!(ranges[0]["rel"], "notes/widget.md");
    assert_eq!(ranges[0]["heading"], "未決事項");
    assert_eq!(ranges[0]["must"], true);
    assert_eq!(ranges[0]["hits"].as_array().unwrap().len(), 0);
    assert_eq!(ranges[0]["meta"]["credibility"], "A");
    assert_eq!(ranges[1]["rel"], "decisions/list.md");
    assert_eq!(ranges[1]["must"], true);
    assert_eq!(ranges[2]["heading"], "概要");
    assert_eq!(ranges[2]["must"], false);
    // exclude のページは候補にはならない
    assert!(ranges[2..].iter().all(|r| r["rel"] != "decisions/list.md"));
    assert_eq!(v["excluded"], 1);

    let (_, text) = run(&root, cfg, &["Widget"], SearchOptions::default());
    assert!(text.contains("## 必ず読む範囲"), "{text}");
    assert!(
        text.contains("notes/widget.md:8-9［§概要 > 未決事項｜credibility: A］"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn min_chars_ignores_short_lines() {
    let root = bundle_dir(
        "minchars",
        &[(
            "a.md",
            &format!("{FM}# 一\n- 価格\n# 二\n価格の決め方は原価に利益を足す。\n# 価格\n本文\n"),
        )],
    );
    let cfg = "[search.sections]\nmin_chars = 6\n";
    let v = json(&root, cfg, &["価格"], SearchOptions::default());
    let headings: Vec<&str> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["heading"].as_str().unwrap())
        .collect();
    // 「- 価格」は短いので数えない。見出しの行は短くても数える
    assert!(!headings.contains(&"一"), "{headings:?}");
    assert!(
        headings.contains(&"二") && headings.contains(&"価格"),
        "{headings:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn config_rejects_unknown_date_source() {
    let e = Config::parse("[search.recent]\ndate_sources = [\"tablerow\"]\n", None).unwrap_err();
    assert!(e.to_string().contains("tablerow"), "{e}");
    assert!(
        Config::parse(
            "[search.recent]\ndate_sources = [\"frontmatter:date\"]\n",
            None
        )
        .is_ok()
    );
}

#[test]
fn topic_pages_raise_scores_instead_of_coming_first() {
    // 「Widget」はありふれた語で、題名に当たるページは widget.md だけ。3 語すべてが当たる節が上に来る
    let mut widget = "---\ntype: Product\ntitle: Widget\n---\n".to_string();
    for i in 0..6 {
        widget.push_str(&format!("# 節 {i}\nWidget の説明 {i}。\n"));
    }
    let mut pages = vec![("widget.md".to_string(), widget)];
    for i in 0..10 {
        pages.push((
            format!("other{i}.md"),
            format!("{FM}# 雑記\nWidget の話 {i}。\n"),
        ));
    }
    pages.push((
        "deal.md".into(),
        format!("{FM}# 商談\nWidget の保守契約の更新期限は月末。\n"),
    ));
    let refs: Vec<(&str, &str)> = pages
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let root = bundle_dir("topic", &refs);
    let v = json(
        &root,
        "",
        &["Widget", "保守契約", "更新期限"],
        SearchOptions::default(),
    );
    assert_eq!(v["ranges"][0]["rel"], "deal.md", "{v}");
    assert_eq!(v["topics"][0]["rel"], "widget.md");
    let share = v["topics"][0]["topic"].as_f64().unwrap();
    assert!(share > 0.0 && share < 0.5, "{share}");
    // 題名の当たりは点を上げる: 本文が同じなら主題のページの範囲が上
    let o = json(&root, "", &["Widget"], SearchOptions::default());
    assert_eq!(o["ranges"][0]["rel"], "widget.md", "{o}");
    assert_eq!(o["ranges"][0]["topic"], 1.0);
    assert_eq!(o["topics"][0]["topic"], 1.0);

    // topic_keys で説明・タグのキーも主題の判定に使う
    let root2 = bundle_dir(
        "topickeys",
        &[
            (
                "a.md",
                "---\ntype: Note\ndescription: 保守契約のまとめ\ntags: [契約]\n---\n# 本文\n保守契約の話。\n",
            ),
            ("b.md", &format!("{FM}# 本文\n保守契約の話。\n")),
        ],
    );
    let v = json(&root2, "", &["保守契約"], SearchOptions::default());
    assert_eq!(v["topics"].as_array().unwrap().len(), 0, "{v}");
    let cfg = "[search]\ntopic_keys = [\"title\", \"description\", \"tags\"]\n";
    let v = json(&root2, cfg, &["保守契約"], SearchOptions::default());
    assert_eq!(v["topics"][0]["rel"], "a.md", "{v}");
    assert_eq!(v["ranges"][0]["rel"], "a.md");
    let v = json(&root2, cfg, &["契約"], SearchOptions::default());
    assert_eq!(v["topics"][0]["rel"], "a.md", "{v}");
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&root2);
}

#[test]
fn topic_idf_pages_weighs_terms_by_topic_pages() {
    // 「保守」は本文の多くの行に出る（行の idf は軽い）が、題名に入るのは 1 ページだけ。
    // 「経緯」は本文に 1 行だけ（行の idf は重い）だが、多くのページの説明に入る
    let credit = "---\ntype: Note\ntitle: 保守契約\n---\n# 概要\n保守の枠。\n保守の審査。\n保守の見直し。\n保守の上限。\n\n## 経緯\n保守の枠を決めた。\n";
    let meeting = |n: u32| {
        format!(
            "---\ntype: Meeting\ntitle: 定例 {n}\ndescription: 経緯の記録\n---\n# 議事\n保守の話。\n"
        )
    };
    let filler = format!("{FM}# 本文\n別の話。\n");
    let (m1, m2, m3) = (meeting(1), meeting(2), meeting(3));
    let root = bundle_dir(
        "topicidf",
        &[
            ("credit.md", credit),
            ("m1.md", &m1),
            ("m2.md", &m2),
            ("m3.md", &m3),
            ("f1.md", &filler),
            ("f2.md", &filler),
            ("f3.md", &filler),
            ("f4.md", &filler),
        ],
    );
    let keys = "[search]\ntopic_keys = [\"title\", \"description\"]\n";
    let first = |v: &Value| v["topics"][0]["rel"].as_str().unwrap().to_string();
    // 既定（lines）では、説明に「経緯」と書いただけのページが主題のページの 1 位になる
    let v = json(&root, keys, &["保守", "経緯"], SearchOptions::default());
    assert!(first(&v).starts_with('m'), "{v}");
    let lines = json(
        &root,
        &format!("{keys}topic_idf = \"lines\"\n"),
        &["保守", "経緯"],
        SearchOptions::default(),
    );
    assert_eq!(v, lines);
    // pages なら、題名が主題の語のページが 1 位
    let v = json(
        &root,
        &format!("{keys}topic_idf = \"pages\"\n"),
        &["保守", "経緯"],
        SearchOptions::default(),
    );
    assert_eq!(first(&v), "credit.md", "{v}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn footnote_definitions_and_link_targets_are_not_hits() {
    let body = format!(
        "{FM}# 本文\n導入の時期は未定[^m1]。\n\n# 関連\n- [議事録](/meetings/price-review.md)\n- [価格表](/price.md)\n\n\
[^m1]: meetings/2026-01-15 価格の検討会.md\n"
    );
    let root = bundle_dir("footnote", &[("a.md", &body)]);
    let v = json(&root, "", &["価格"], SearchOptions::default());
    let hits: Vec<u64> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["hits"].as_array().unwrap().iter())
        .map(|h| h["line"].as_u64().unwrap())
        .collect();
    // 9 行目（[価格表]）の表示の文字だけが当たる。脚注の定義（11 行目）は当たらない
    assert_eq!(hits, vec![9], "{v}");
    // 行き先（/price.md・price-review）だけに当たる語は数えない
    let v = json(&root, "", &["price"], SearchOptions::default());
    assert_eq!(v["ranges"].as_array().unwrap().len(), 0, "{v}");
    // skip_footnotes = false なら脚注の定義も数える
    let v = json(
        &root,
        "[search.sections]\nskip_footnotes = false\n",
        &["価格"],
        SearchOptions::default(),
    );
    assert_eq!(v["total_lines"], 2, "{v}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn decay_rewards_sections_with_many_hits() {
    // a.md は語が 3 行に当たる節、b.md は 1 行だけ当たる短い節（1 行の点は b.md が高い）
    let root = bundle_dir(
        "decay",
        &[
            (
                "a.md",
                &format!(
                    "{FM}# 手順\n変更の申請を出す。\n\
変更の承認を受ける。\n変更を反映する。\n"
                ),
            ),
            ("b.md", &format!("{FM}# 雑記\n変更あり\n")),
        ],
    );
    let v = json(&root, "", &["変更"], SearchOptions::default());
    assert_eq!(v["ranges"][0]["rel"], "a.md", "{v}");
    let v = json(
        &root,
        "[search.sections]\nscore = \"max\"\n",
        &["変更"],
        SearchOptions::default(),
    );
    assert_eq!(v["ranges"][0]["rel"], "b.md", "{v}");
    assert!(Config::parse("[search.sections]\nscore = \"sum\"\n", None).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn must_read_page_window() {
    let mut log = format!("{FM}# 決定\n| 日付 | 決定 |\n|---|---|\n");
    for i in 0..8 {
        log.push_str(&format!("| 2026-03-0{} | Widget の決定 {i} |\n", i + 1));
    }
    let root = bundle_dir("mustwindow", &[("decisions/list.md", &log)]);
    let cfg = "[search.must_read]\npages = [{ path = \"decisions/*.md\", top = 3, window = 0 }]\n";
    let v = json(&root, cfg, &["Widget"], SearchOptions::default());
    let must: Vec<(u64, u64)> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["must"] == true)
        .map(|r| (r["from"].as_u64().unwrap(), r["to"].as_u64().unwrap()))
        .collect();
    // 隣り合う行もつながず、1 行ずつ 3 件
    assert_eq!(must.len(), 3, "{v}");
    assert!(must.iter().all(|(a, b)| a == b), "{must:?}");
    // window を省くと [search.sections] の切り方（短い節は節全体）
    let cfg = "[search.must_read]\npages = [{ path = \"decisions/*.md\", top = 3 }]\n";
    let v = json(&root, cfg, &["Widget"], SearchOptions::default());
    assert_eq!(v["ranges"][0]["from"], 4);
    assert_eq!(v["ranges"][0]["to"], 14);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn path_limits_pages_and_includes_excluded() {
    let root = bundle_dir(
        "path",
        &[
            ("notes/a.md", &format!("{FM}# A\n価格 a\n")),
            ("meetings/m.md", &format!("{FM}# M\n価格 m\n")),
            ("transcripts/t.md", &format!("{FM}# T\n価格 t\n")),
        ],
    );
    let cfg = "[search]\nexclude = [\"transcripts/**\"]\n";
    let rels = |v: &Value| {
        let mut r: Vec<String> = spans(v).into_iter().map(|s| s.0).collect();
        r.sort();
        r
    };
    let v = json(&root, cfg, &["価格"], SearchOptions::default());
    assert_eq!(rels(&v), vec!["meetings/m.md", "notes/a.md"]);
    let v = json(
        &root,
        cfg,
        &["価格"],
        SearchOptions {
            paths: vec!["meetings/**".into(), "transcripts/**".into()],
            ..SearchOptions::default()
        },
    );
    assert_eq!(rels(&v), vec!["meetings/m.md", "transcripts/t.md"]);
    assert_eq!(v["searched"], 2);
    assert_eq!(
        v["paths"],
        serde_json::json!(["meetings/**", "transcripts/**"])
    );
    let (_, text) = run(
        &root,
        cfg,
        &["価格"],
        SearchOptions {
            paths: vec!["meetings/**".into()],
            ..SearchOptions::default()
        },
    );
    assert!(text.contains("--path meetings/**"), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn year_less_table_dates_use_generated_at() {
    let page = "---\ntype: Log\ngenerated: { by: human:someone, at: 2027-01-10T09:00:00Z }\n---\n\
# 記録\n| 日 | 内容 |\n|---|---|\n| 12-20 | 価格の話、ほかにも長い説明が続いている |\n\
| 01-05 | 価格の話、ほかにも長い説明が続いている |\n";
    let root = bundle_dir("yearless", &[("history.md", page)]);
    let cfg = "[search.recent]\ndate_sources = [\"table_row\"]\n";
    let v = json(&root, cfg, &["価格"], SearchOptions::default());
    let dates: Vec<&str> = v["ranges"][0]["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["date"].as_str().unwrap())
        .collect();
    assert_eq!(dates, vec!["2026-12-20", "2027-01-05"], "{v}");
    assert_eq!(v["ranges"][0]["date"], "2027-01-05");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn term_counts_raise_lines_that_repeat_terms() {
    // 担当の一覧の行には二人の名前と WG 名が並ぶ。会議の行は名前を 1 回出すだけ（同じ長さ）
    let root = bundle_dir(
        "tf",
        &[
            (
                "people.md",
                &format!("{FM}# 担当\n| 山田・佐藤 | 生産 WG、山田が主担当 |\n"),
            ),
            (
                "meeting.md",
                &format!("{FM}# 議事\n| 報告 | 山田から生産の進み具合 |\n"),
            ),
        ],
    );
    let terms = ["山田|佐藤", "生産"];
    let v = json(&root, "", &terms, SearchOptions::default());
    assert_eq!(v["ranges"][0]["rel"], "people.md", "{v}");
    let s0 = v["ranges"][0]["score"].as_f64().unwrap();
    let s1 = v["ranges"][1]["score"].as_f64().unwrap();
    assert!(s0 > s1, "{s0} {s1}");
    let gap_count = s0 - s1;
    // binary なら回数を数えないので、差は長さの違いの分だけになる
    let v = json(
        &root,
        "[search.sections]\ntf = \"binary\"\n",
        &terms,
        SearchOptions::default(),
    );
    let gap_binary =
        v["ranges"][0]["score"].as_f64().unwrap() - v["ranges"][1]["score"].as_f64().unwrap();
    assert!(
        gap_count > gap_binary.abs() * 2.0,
        "{gap_count} {gap_binary}"
    );
    // リンクの行き先の出現は数えない: 行き先だけが違う同じ長さの行は同じ点
    let root2 = bundle_dir(
        "tflink",
        &[
            (
                "a.md",
                &format!(
                    "{FM}# A
山田の担当 [山田](/p/山田.md)
"
                ),
            ),
            (
                "b.md",
                &format!(
                    "{FM}# B
山田の担当 [山田](/p/田中.md)
"
                ),
            ),
        ],
    );
    let v = json(&root2, "", &["山田"], SearchOptions::default());
    let scores: Vec<f64> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["score"].as_f64().unwrap())
        .collect();
    assert_eq!(scores.len(), 2, "{v}");
    assert!((scores[0] - scores[1]).abs() < 1e-9, "{scores:?}");
    for bad in ["k1 = -1.0", "b = 1.5"] {
        assert!(Config::parse(&format!("[search.sections]\n{bad}\n"), None).is_err());
    }
    assert!(Config::parse("[search.sections]\ntf = \"often\"\n", None).is_err());
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&root2);
}

#[test]
fn recent_comes_from_the_pool_below_the_top() {
    // 関連度の高い範囲が並び、いちばん下に日付だけ新しい「関連」の節がある
    let mut pages: Vec<(String, String)> = Vec::new();
    for i in 0..6 {
        pages.push((
            format!("p{i}.md"),
            format!(
                "{FM}# 記録 2026-01-0{}\n価格の改定 価格の決め方 {i}\n",
                i + 1
            ),
        ));
    }
    pages.push((
        "plan.md".into(),
        format!(
            "{FM}# 2027-06-14 予定\nこの回では、ほかにも多くの議題を扱う予定で、価格の話も少し出るかもしれない。\n"
        ),
    ));
    let refs: Vec<(&str, &str)> = pages
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let root = bundle_dir("pool", &refs);
    let recent = |cfg: &str| -> Vec<String> {
        let v = json(
            &root,
            cfg,
            &["価格"],
            SearchOptions {
                top: 2,
                ..SearchOptions::default()
            },
        );
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["recent"] == true)
            .map(|r| r["rel"].as_str().unwrap().to_string())
            .collect()
    };
    let base = "[search.recent]\ncount = 1\ndate_sources = [\"heading\"]\n";
    // 上位の次の 2 範囲（p? の 2 つ）から選ぶので、いちばん下の plan.md は選ばない
    let got = recent(&format!("{base}pool = 2\n"));
    assert_eq!(got.len(), 1);
    assert_ne!(got[0], "plan.md");
    // pool = 0 は全範囲から（従来の動き）
    assert_eq!(recent(&format!("{base}pool = 0\n")), vec!["plan.md"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn table_row_uses_only_a_leading_date() {
    let page = format!(
        "{FM}# 一覧\n| 内容 | 備考 |\n|---|---|\n| 2026-03-02 価格の改定、ほかにも長い説明 | 済 |\n\
| 価格の会議、第 6 回は 2027/6/14、ほかにも長い説明 | 予定 |\n"
    );
    let root = bundle_dir("celldate", &[("t.md", &page)]);
    let cfg = "[search.recent]\ndate_sources = [\"table_row\"]\n";
    let v = json(&root, cfg, &["価格"], SearchOptions::default());
    let dates: Vec<Value> = v["ranges"][0]["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["date"].clone())
        .collect();
    assert_eq!(dates, vec![Value::from("2026-03-02"), Value::Null], "{v}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn body_returns_range_lines() {
    // ファイル上の行: 4 # 概要 / 7 ## 価格 / 8 価格は次のとおり。 / 10 - 1 台 1.2 万円 / 12 ## 保守
    let body = format!(
        "{FM}# 概要\nWidget の説明。\n\n## 価格\n価格は次のとおり。\n\n- 1 台 1.2 万円\n\n## 保守\n別の話。価格はなし\n"
    );
    let root = bundle_dir("body", &[("a.md", &body)]);
    let opts = SearchOptions {
        body: 1,
        ..SearchOptions::default()
    };
    let v = json(&root, "", &["価格"], opts.clone());
    let r = &v["ranges"];
    assert_eq!(r[0]["from"], 7);
    assert_eq!(
        r[0]["body"],
        serde_json::json!([
            {"line": 7, "text": "## 価格"},
            {"line": 8, "text": "価格は次のとおり。"},
            {"line": 9, "text": ""},
            {"line": 10, "text": "- 1 台 1.2 万円"},
        ])
    );
    assert_eq!(r[0]["body_over_limit"], false);
    // 上位 1 範囲だけ
    assert_eq!(r[1]["body"], Value::Null);
    assert_eq!(r[1]["body_over_limit"], false);

    let (_, text) = run(&root, "", &["価格"], opts.clone());
    assert!(
        text.contains(
            "a.md:7-10［§概要 > 価格］\n  7: ## 価格\n  8: 価格は次のとおり。\n  9: \n  10: - 1 台 1.2 万円\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("# 本文を出していない範囲は Read で読む"),
        "{text}"
    );

    // 合計行数の上限を超えた範囲から下は抜粋だけ
    let opts = SearchOptions {
        body: 2,
        body_lines: 3,
        ..SearchOptions::default()
    };
    let v = json(&root, "", &["価格"], opts.clone());
    assert_eq!(v["ranges"][0]["body"], Value::Null);
    assert_eq!(v["ranges"][0]["body_over_limit"], true);
    assert_eq!(v["ranges"][1]["body_over_limit"], true);
    let (_, text) = run(&root, "", &["価格"], opts);
    assert!(
        text.contains("（本文は --body-lines の上限を超えるため出さない。Read で読む）"),
        "{text}"
    );
    assert!(text.contains("# 範囲は Read で読む"), "{text}");

    // すべて返せば Read の案内はしない
    let (_, text) = run(
        &root,
        "",
        &["価格"],
        SearchOptions {
            body: 5,
            ..SearchOptions::default()
        },
    );
    assert!(text.contains("# 範囲の本文はすべて上に出した"), "{text}");
    assert!(!text.contains("Read で読む"), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn body_of_partial_range_is_only_the_part() {
    let mut body = format!("{FM}# 長い節\n");
    for i in 0..60 {
        body.push_str(&format!("行 {i}\n"));
    }
    body.push_str("価格の行\n");
    let root = bundle_dir("body-partial", &[("a.md", &body)]);
    let v = json(
        &root,
        "[search.sections]\nwindow = 1\n",
        &["価格"],
        SearchOptions {
            body: 1,
            ..SearchOptions::default()
        },
    );
    let r = &v["ranges"][0];
    assert_eq!(r["partial"], true);
    let lines: Vec<u64> = r["body"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["line"].as_u64().unwrap())
        .collect();
    let (from, to) = (r["from"].as_u64().unwrap(), r["to"].as_u64().unwrap());
    assert_eq!(lines, (from..=to).collect::<Vec<_>>());
    assert_eq!(
        r["body"].as_array().unwrap().last().unwrap()["text"],
        "価格の行"
    );
    let _ = std::fs::remove_dir_all(&root);
}

const TIMELINE_CFG: &str = r#"
[search.recent]
date_sources = ["table_row", "heading"]

[search.timeline]
kinds = [
  { name = "decision",   pattern = "【決定】" },
  { name = "conclusion", pattern = "【結論】" },
]
superseded = ["【結論・{date}に変更】"]
"#;

fn timeline_bundle(name: &str) -> PathBuf {
    bundle_dir(
        name,
        &[
            (
                "records.md",
                "---\ntype: Log\ngenerated: { by: human:someone, at: 2026-11-23T09:00:00Z }\n---\n\
# 価格の記録\n\
| 日 | 内容 |\n\
|---|---|\n\
| 10/1 | 【結論・11/20に変更】据え置き |\n\
| 10/15 | 価格の資料を共有した |\n\
| 11/20 | 【結論】5% 上げる |\n\
| 11/21 | 【決定】価格の告知は 12 月 |\n",
            ),
            (
                "m.md",
                &format!(
                    "{FM}# 2026-09-01 定例\n価格の話【決定】見積もりは月末\n\n# 日付なし\n価格【決定】日付のない行\n"
                ),
            ),
            (
                "other.md",
                &format!("{FM}# 2026-12-01 別件\n【決定】価格と関係ない話\n"),
            ),
        ],
    )
}

#[test]
fn timeline_lists_dated_lines_of_returned_ranges() {
    let root = timeline_bundle("timeline");
    // other.md は返す範囲に入らないよう --path で外す
    let opts = SearchOptions {
        paths: vec!["records.md".into(), "m.md".into()],
        ..SearchOptions::default()
    };
    let v = json(&root, TIMELINE_CFG, &["価格"], opts.clone());
    let tl = v["timeline"].as_array().unwrap();
    let rows: Vec<(String, String, u64, Value)> = tl
        .iter()
        .map(|e| {
            (
                e["date"].as_str().unwrap().to_string(),
                e["rel"].as_str().unwrap().to_string(),
                e["line"].as_u64().unwrap(),
                e["kind"].clone(),
            )
        })
        .collect();
    // ファイル上の行: records.md 5 見出し / 8 10/1 / 9 10/15 / 10 11/20 / 11 11/21、m.md 4 見出し / 5 本文
    // 既定では語に当たった行だけ。ただし変更のつながりの行（印の行 8 とその変更先 10）は当たっていなくても
    // 出す。語のない 9 は出さない
    assert_eq!(
        rows,
        vec![
            (
                "2026-11-21".into(),
                "records.md".into(),
                11,
                "decision".into()
            ),
            (
                "2026-11-20".into(),
                "records.md".into(),
                10,
                "conclusion".into()
            ),
            ("2026-10-01".into(), "records.md".into(), 8, Value::Null),
            ("2026-09-01".into(), "m.md".into(), 5, "decision".into()),
        ]
    );
    // 変更の印は、変更先の日付の行を指す（印の行には種類がないので、種類の付いた行）。変更先は一覧に
    // 出さない行（語に当たっていない行）からも探す
    assert_eq!(tl[2]["superseded"], true);
    assert_eq!(
        tl[2]["superseded_by"],
        serde_json::json!({"date": "2026-11-20", "rel": "records.md", "line": 10})
    );
    assert_eq!(
        tl[2]["chain"],
        serde_json::json!([{"date": "2026-11-20", "rel": "records.md", "line": 10}])
    );
    assert_eq!(tl[2]["chain_end"], "latest");
    assert_eq!(
        tl[2]["latest"],
        serde_json::json!({"date": "2026-11-20", "rel": "records.md", "line": 10, "kind": "conclusion", "text": "| 11/20 | 【結論】5% 上げる |"})
    );
    assert_eq!(tl[0]["superseded"], false);
    assert_eq!(tl[0]["superseded_by"], Value::Null);
    assert_eq!(tl[0]["chain"], serde_json::json!([]));
    assert_eq!(tl[0]["chain_end"], Value::Null);
    assert_eq!(tl[0]["latest"], Value::Null);

    let (_, text) = run(&root, TIMELINE_CFG, &["価格"], opts.clone());
    assert!(
        text.contains(
            "## 時系列（返した範囲の日付つきの行と、変更のつながりの行。新しい順）\n2026-11-21｜records.md:11｜decision｜| 11/21 | 【決定】価格の告知は 12 月 |\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "2026-10-01｜records.md:8｜-｜| 10/1 | 【結論・11/20に変更】据え置き |｜→ 2026-11-20 に変更（records.md:10）｜最新: records.md:10（2026-11-20）「| 11/20 | 【結論】5% 上げる |」\n"
        ),
        "{text}"
    );
    // 返した範囲の外（other.md）は入らない
    assert!(!text.contains("関係ない話"), "{text}");

    // 上限
    let v = json(
        &root,
        TIMELINE_CFG,
        &["価格"],
        SearchOptions {
            timeline: Some(2),
            ..opts.clone()
        },
    );
    assert_eq!(v["timeline"].as_array().unwrap().len(), 2);
    let (_, text) = run(
        &root,
        TIMELINE_CFG,
        &["価格"],
        SearchOptions {
            timeline: Some(0),
            ..opts.clone()
        },
    );
    assert!(!text.contains("## 時系列"), "{text}");

    let lines_of = |cfg: &str| -> Vec<(String, u64)> {
        json(&root, cfg, &["価格"], opts.clone())["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["rel"].as_str().unwrap().to_string(),
                    e["line"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    // hits_only = false なら語に当たっていない行も出す
    let lines = lines_of(&format!("{TIMELINE_CFG}hits_only = false\n"));
    assert!(lines.contains(&("records.md".into(), 10)), "{lines:?}");
    assert!(!lines.contains(&("records.md".into(), 9)), "{lines:?}");

    // kinds_only = false なら種類のない行も（既定では語に当たった行だけ）
    let lines = lines_of(&format!("{TIMELINE_CFG}kinds_only = false\n"));
    assert!(lines.contains(&("records.md".into(), 9)), "{lines:?}");
    assert!(!lines.contains(&("m.md".into(), 4)), "{lines:?}");

    // 両方 false なら日付の取れる行すべて（区切りの行・空行は除く）
    let lines = lines_of(&format!(
        "{TIMELINE_CFG}kinds_only = false\nhits_only = false\n"
    ));
    assert!(lines.contains(&("records.md".into(), 9)), "{lines:?}");
    assert!(lines.contains(&("m.md".into(), 4)), "{lines:?}");
    assert!(
        !lines.iter().any(|(r, l)| r == "records.md" && *l == 7),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|(r, l)| r == "m.md" && *l == 6),
        "{lines:?}"
    );

    // 種類も印も宣言しなければ出さない。--timeline を指定したら理由を示す
    let bare = "[search.recent]\ndate_sources = [\"table_row\"]\n";
    let v = json(&root, bare, &["価格"], opts.clone());
    assert_eq!(v["timeline"], serde_json::json!([]));
    let (_, text) = run(
        &root,
        bare,
        &["価格"],
        SearchOptions {
            timeline: Some(10),
            ..opts.clone()
        },
    );
    assert!(
        text.contains("時系列の一覧は出さない（[search.timeline]"),
        "{text}"
    );
    let (_, text) = run(
        &root,
        "",
        &["価格"],
        SearchOptions {
            timeline: Some(10),
            ..opts
        },
    );
    assert!(
        text.contains("時系列の一覧は出さない（[search.recent] date_sources）"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn timeline_config_is_validated() {
    for bad in [
        "[search.timeline]\nkinds = [{ name = \"\", pattern = \"x\" }]\n",
        "[search.timeline]\nkinds = [{ name = \"a\", pattern = \"\" }]\n",
        "[search.timeline]\nsuperseded = [\"{date}\"]\n",
        "[search.timeline]\nsuperseded = [\"{date}・{date}\"]\n",
        "[search.timeline]\nunknown = 1\n",
    ] {
        assert!(Config::parse(bad, None).is_err(), "{bad}");
    }
    assert!(Config::parse(TIMELINE_CFG, None).is_ok());
}

/// 変更の連鎖のバンドル。決定の一覧（log.md は予約名なので decisions.md）の 3/2 の結論が、リンクで
/// 3/16 の会議、そこからさらに 4/1 の会議へ変わる。
fn chain_bundle(name: &str) -> PathBuf {
    bundle_dir(
        name,
        &[
            (
                "decisions.md",
                "---
type: Log
generated: { by: human:someone, at: 2026-04-10T09:00:00Z }
---
# 決定の一覧
| 日 | 内容 | 出典 |
|---|---|---|
| 3/2 | 【結論・3/16に変更】Widget Pro の価格は据え置き（→ [3/16 の結論](/meetings/0316.md)） | [3/2 の会議](/meetings/0302.md) |
| 3/5 | 【結論・3/20に変更】Widget Pro の色は青（→ [3/20](/meetings/0320.md)） | - |
| 3/6 | 【結論・3/9に変更】Widget Pro の箱は白 | - |
| 3/7 | 【結論・3/8に変更】Widget Pro の重さ（→ [3/8](/meetings/0302.md)） | - |
| 3/9 | 【結論】Widget Pro の箱は黒 | - |
| 3/10 | 【結論・3/11に変更】Widget Pro の名前（→ [a](/meetings/loop.md)） | - |
",
            ),
            (
                "meetings/0302.md",
                "---
type: Meeting
date: 2026-03-02
---
# 3/2 の会議
【結論】Widget Pro の価格は据え置き
",
            ),
            (
                "meetings/0316.md",
                "---
type: Meeting
date: 2026-03-16
---
# 3/16 の会議
雑談
【結論】別件の結論
【結論・4/1に変更】Widget Pro の価格は 5% 上げる（→ [4/1](/meetings/0401.md)）
",
            ),
            (
                "meetings/0401.md",
                "---
type: Meeting
date: 2026-04-01
---
# 4/1 の会議
【結論】Widget Pro の価格は 3% 上げる
",
            ),
            (
                "meetings/loop.md",
                "---
type: Meeting
date: 2026-03-11
---
# 輪
【結論・3/10に変更】名前を戻す（→ [b](/decisions.md)）
",
            ),
        ],
    )
}

const CHAIN_CFG: &str = r#"
[search.recent]
date_sources = ["table_row", "frontmatter:date"]

[search.timeline]
kinds = [{ name = "conclusion", pattern = "【結論】" }]
superseded = ["【結論・{date}に変更】"]
"#;

#[test]
fn timeline_follows_superseded_chain() {
    let root = chain_bundle("chain");
    let opts = SearchOptions {
        paths: vec!["decisions.md".into()],
        ..SearchOptions::default()
    };
    let v = json(&root, CHAIN_CFG, &["Widget"], opts.clone());
    let tl = v["timeline"].as_array().unwrap();
    let entry = |line: u64| -> &Value {
        tl.iter()
            .find(|e| e["rel"] == "decisions.md" && e["line"] == line)
            .unwrap_or_else(|| panic!("{line}: {tl:?}"))
    };
    // 3/2: リンクは 2 つ（変更先と出典）。後ろの出典のリンク先には 3/16 の行がないので、前のリンクを使う。
    // 3/16 の会議では語に当たる行（印のある行）を選び、その印から 4/1 の会議へ。範囲の外の行でもよい
    let e = entry(8);
    assert_eq!(
        e["chain"],
        serde_json::json!([
            {"date": "2026-03-16", "rel": "meetings/0316.md", "line": 8},
            {"date": "2026-04-01", "rel": "meetings/0401.md", "line": 6},
        ])
    );
    assert_eq!(
        e["superseded_by"],
        serde_json::json!({"date": "2026-03-16", "rel": "meetings/0316.md", "line": 8})
    );
    assert_eq!(e["chain_end"], "latest");
    assert_eq!(e["latest"]["rel"], "meetings/0401.md");
    assert_eq!(e["latest"]["text"], "【結論】Widget Pro の価格は 3% 上げる");
    // リンク切れ
    let e = entry(9);
    assert_eq!(e["chain_end"], "broken_link");
    assert_eq!(
        e["chain"],
        serde_json::json!([{"date": "2026-03-20", "rel": "meetings/0320.md", "line": null}])
    );
    assert_eq!(e["latest"], Value::Null);
    // リンクがなければ同じページの中を日付で探す
    let e = entry(10);
    assert_eq!(e["chain_end"], "latest");
    assert_eq!(e["latest"]["line"], 12);
    // リンク先に変更先の日付の行がない
    let e = entry(11);
    assert_eq!(e["chain_end"], "not_found");
    assert_eq!(
        e["chain"],
        serde_json::json!([{"date": "2026-03-08", "rel": "meetings/0302.md", "line": null}])
    );
    // 輪
    let e = entry(13);
    assert_eq!(e["chain_end"], "cycle");
    assert_eq!(e["chain"].as_array().unwrap().len(), 1);

    let (_, text) = run(&root, CHAIN_CFG, &["Widget"], opts.clone());
    assert!(
        text.contains("｜→ 2026-03-16 に変更（meetings/0316.md:8）→ 2026-04-01 に変更（meetings/0401.md:6）｜最新: meetings/0401.md:6（2026-04-01）「【結論】Widget Pro の価格は 3% 上げる」
"),
        "{text}"
    );
    assert!(
        text.contains("→ 2026-03-20 に変更（リンク切れ: meetings/0320.md）｜最新は不明（リンク先のページがない）"),
        "{text}"
    );
    assert!(
        text.contains("→ 2026-03-08 に変更（meetings/0302.md）｜最新は不明（リンク先に 2026-03-08 の行がない）"),
        "{text}"
    );
    assert!(
        text.contains("｜最新は不明（変更の連鎖が輪になっている）"),
        "{text}"
    );

    // 段数の上限
    let v = json(
        &root,
        &format!(
            "{CHAIN_CFG}chain_max = 1
"
        ),
        &["Widget"],
        opts,
    );
    let e = v["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["line"] == 8)
        .unwrap()
        .clone();
    assert_eq!(e["chain_end"], "max");
    assert_eq!(e["chain"].as_array().unwrap().len(), 1);
    assert_eq!(e["latest"], Value::Null);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn families_keep_the_topic_of_split_pages() {
    let conclusion = "# 現在の結論\n保守の上限は 100 万円。\n";
    let history = "# 経緯\n保守の話 1。\n保守の話 2。\n保守の話 3。\n保守の話 4。\n保守の話 5。\n";
    let meeting = "---\ntype: Meeting\ntitle: 保守の定例\n---\n# 現在の結論\n保守の確認 1。\n保守の確認 2。\n保守の確認 3。\n";
    let one = format!("---\ntype: Req\ntitle: 保守契約\n---\n{conclusion}\n{history}");
    let root1 = bundle_dir(
        "familyone",
        &[("req/credit.md", &one), ("meet.md", meeting)],
    );
    let split = format!("---\ntype: Req\ntitle: 保守契約\n---\n{conclusion}");
    let hist = format!("---\ntype: Req\ntitle: 保守契約の経緯\n---\n{history}");
    let root2 = bundle_dir(
        "familysplit",
        &[
            ("req/credit.md", &split),
            ("req/credit_経緯.md", &hist),
            ("meet.md", meeting),
        ],
    );
    let must = "[search.must_read]\nheadings = [\"現在の結論\"]\ntopics = 1\n";
    let fams = "[families]\nsuffix = [\"_経緯\"]\n";
    let topics = |v: &Value| -> Vec<(String, Value)> {
        v["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t["rel"].as_str().unwrap().to_string(), t["family"].clone()))
            .collect()
    };
    let must_of = |v: &Value| -> Vec<(String, u64)> {
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["must"] == true)
            .map(|r| {
                (
                    r["rel"].as_str().unwrap().to_string(),
                    r["from"].as_u64().unwrap(),
                )
            })
            .collect()
    };

    // 分ける前: 結論のページが 1 位で、その「現在の結論」を必ず読む
    let before = json(&root1, must, &["保守"], SearchOptions::default());
    assert_eq!(topics(&before)[0].0, "req/credit.md", "{before}");
    assert_eq!(must_of(&before), vec![("req/credit.md".to_string(), 5)]);

    // 分けたあと、家族の宣言がなければ、当たりの多い経緯のページが 1 位になり、結論が落ちる
    let v = json(&root2, must, &["保守"], SearchOptions::default());
    assert_eq!(
        topics(&v)[0],
        ("req/credit_経緯.md".to_string(), Value::Null),
        "{v}"
    );
    assert!(must_of(&v).iter().all(|m| m.0 != "req/credit.md"), "{v}");

    // 宣言すれば、分ける前と同じ。経緯のページは結論のページのすぐ下で、必ず読む範囲の枠を使わない
    let v = json(
        &root2,
        &format!("{must}{fams}"),
        &["保守"],
        SearchOptions::default(),
    );
    let fam = Value::from("req/credit.md");
    assert_eq!(
        topics(&v),
        vec![
            ("req/credit.md".to_string(), fam.clone()),
            ("req/credit_経緯.md".to_string(), fam.clone()),
            ("meet.md".to_string(), Value::Null),
        ],
        "{v}"
    );
    assert_eq!(must_of(&v), must_of(&before));
    let two = format!("{}{fams}", must.replace("topics = 1", "topics = 2"));
    let v = json(&root2, &two, &["保守"], SearchOptions::default());
    assert_eq!(
        must_of(&v),
        vec![("req/credit.md".to_string(), 5), ("meet.md".to_string(), 5)],
        "{v}"
    );

    // 経緯のページだけが当たっても、代表のページが主題のページの 1 位に入り、必ず読む範囲を出す
    let v = json(
        &root2,
        &format!("{must}{fams}"),
        &["経緯"],
        SearchOptions::default(),
    );
    assert_eq!(
        topics(&v),
        vec![
            ("req/credit.md".to_string(), fam.clone()),
            ("req/credit_経緯.md".to_string(), fam.clone()),
        ],
        "{v}"
    );
    assert_eq!(must_of(&v), vec![("req/credit.md".to_string(), 5)]);

    // 文字の出力では、付随するページを代表のページに「＋」でつなぐ
    let (_, out) = run(&root2, fams, &["保守"], SearchOptions::default());
    assert!(
        out.contains("主題のページ（点を上げる）: req/credit.md ＋ req/credit_経緯.md, meet.md"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&root1);
    let _ = std::fs::remove_dir_all(&root2);
}

#[test]
fn families_share_the_dictionary_boost() {
    // 辞書の boost が代表のページを指せば、付随するページも主題のページになる
    let root = bundle_dir(
        "familyboost",
        &[
            (
                "glossary.md",
                "---\ntype: Glossary\n---\n| 概念 | 呼び名 | 主題のページ |\n|---|---|---|\n| 保守 | サポート枠 | [保守契約](req/credit.md) |\n",
            ),
            (
                "req/credit.md",
                "---\ntype: Req\ntitle: 枠の管理\n---\n# 結論\nサポート枠を決めた。\n",
            ),
            (
                "req/credit_経緯.md",
                "---\ntype: Req\ntitle: 経緯\n---\n# 経緯\nサポート枠の話。\n",
            ),
        ],
    );
    let dict = "[[aliases.table]]\npages = { path = \"glossary.md\" }\nconcept = \"概念\"\nnames = \"呼び名\"\nboost = \"主題のページ\"\n[search]\nexclude = [\"glossary.md\"]\n";
    let rels = |v: &Value| -> Vec<String> {
        v["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["rel"].as_str().unwrap().to_string())
            .collect()
    };
    let v = json(&root, dict, &["保守"], SearchOptions::default());
    assert_eq!(rels(&v), vec!["req/credit.md"], "{v}");
    let v = json(
        &root,
        &format!("{dict}[families]\nsuffix = [\"_経緯\"]\n"),
        &["保守"],
        SearchOptions::default(),
    );
    assert_eq!(rels(&v), vec!["req/credit.md", "req/credit_経緯.md"], "{v}");
    let hist = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rel"] == "req/credit_経緯.md")
        .unwrap();
    assert_eq!(hist["boosted"], true, "{v}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn deprecated_pages_are_demoted_and_followed() {
    // 置き換えられた決定（deprecated）と置き換え先の両方に当たる。中身は同じ重さ
    let old = "---\ntype: Decision\ntitle: 価格の決定\nstatus: deprecated\nsuperseded_by: new.md\n---\n# 価格の決定\n\n## 決定\n価格は 1 万円。\n";
    let new =
        "---\ntype: Decision\ntitle: 価格の決定\n---\n# 価格の決定\n\n## 決定\n価格は 2 万円。\n";
    let odd = "---\ntype: Decision\ntitle: 価格の決定\nstatus: retired\n---\n# 価格の決定\n\n## 決定\n価格は 3 万円。\n";
    let root = bundle_dir(
        "status",
        &[
            ("decisions/a-old.md", old),
            ("decisions/new.md", new),
            ("decisions/z-odd.md", odd),
        ],
    );
    let order = |v: &Value| -> Vec<String> {
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| format!("{}:{}", r["rel"].as_str().unwrap(), r["from"]))
            .collect()
    };
    // 既定: deprecated と一覧にない status は下がる。置き換え先が上
    let v = json(&root, "", &["価格"], SearchOptions::default());
    let o = order(&v);
    assert!(o[0].starts_with("decisions/new.md"), "{v}");
    assert!(
        o.iter()
            .position(|x| x.starts_with("decisions/a-old.md"))
            .unwrap()
            > 1,
        "{v}"
    );
    let deprecated = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rel"] == "decisions/a-old.md")
        .unwrap();
    assert_eq!(deprecated["status"], "deprecated");
    assert_eq!(
        deprecated["superseded_by"]["chain"],
        serde_json::json!(["decisions/new.md"])
    );
    assert_eq!(deprecated["superseded_by"]["chain_end"], "latest");
    assert_eq!(
        deprecated["superseded_by"]["latest"]["rel"],
        "decisions/new.md"
    );
    let odd = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rel"] == "decisions/z-odd.md")
        .unwrap();
    assert_eq!(odd["status"], "retired");
    assert_eq!(odd["superseded_by"], Value::Null);
    // 置き換え先の範囲は、結果にあればその範囲
    let latest = &deprecated["superseded_by"]["latest"];
    assert!(
        o.contains(&format!("decisions/new.md:{}", latest["from"])),
        "{v}"
    );

    // demote = 1.0・follow = false なら今と同じ（同点は相対パスの順）
    let off = "[search.status]\ndemote = 1.0\nfollow = false\n";
    let v = json(&root, off, &["価格"], SearchOptions::default());
    assert!(order(&v)[0].starts_with("decisions/a-old.md"), "{v}");
    assert!(
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["superseded_by"].is_null())
    );

    // テキスト: 状態の注記と置き換え先の行
    let (_, out) = run(&root, "", &["価格"], SearchOptions::default());
    assert!(out.contains("status: deprecated"), "{out}");
    assert!(out.contains("status: retired"), "{out}");
    assert!(
        out.contains("  → 置き換え先（superseded_by）: decisions/new.md:"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn superseded_chains_end_with_a_reason() {
    let dep = |to: &str| {
        format!(
            "---\ntype: Decision\nstatus: deprecated\nsuperseded_by: {to}\n---\n# 決定\n価格の話。\n"
        )
    };
    let (a, b, c, d) = (dep("b.md"), dep("c.md"), dep("/b.md"), dep("missing.md"));
    let e = "---\ntype: Decision\nstatus: deprecated\n---\n# 決定\n価格の話。\n";
    let f = dep("e.md");
    let root = bundle_dir(
        "supersededchain",
        &[
            ("a.md", &a),
            ("b.md", &b),
            ("c.md", &c),
            ("d.md", &d),
            ("e.md", e),
            ("f.md", &f),
        ],
    );
    let v = json(&root, "", &["価格"], SearchOptions::default());
    let of = |rel: &str| -> Value {
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["rel"] == rel)
            .unwrap()["superseded_by"]
            .clone()
    };
    // a → b → c → b は輪
    assert_eq!(of("a.md")["chain_end"], "cycle", "{v}");
    assert_eq!(of("a.md")["chain"], serde_json::json!(["b.md", "c.md"]));
    assert_eq!(of("d.md")["chain_end"], "broken_link");
    assert_eq!(of("d.md")["chain"], serde_json::json!(["missing.md"]));
    assert_eq!(of("d.md")["latest"], Value::Null);
    // superseded_by のない deprecated は置き換え先なし。そこへ着いたら no_link
    assert_eq!(of("e.md"), Value::Null);
    assert_eq!(of("f.md")["chain_end"], "no_link");
    let (_, out) = run(&root, "", &["価格"], SearchOptions::default());
    assert!(
        out.contains("→ 置き換え先をたどれない: 置き換え先のページがない（missing.md）"),
        "{out}"
    );
    assert!(
        out.contains("→ 置き換え先をたどれない: 置き換え先が輪になっている"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn open_issues_join_the_must_read_ranges() {
    let req = "---\ntype: Requirement\ntitle: 価格表\n---\n# 価格表\n価格は 1 万円。\n";
    let open = "---\ntype: Contradiction\ntitle: 単位の食い違い\nresolved: false\naffects: [/req/price.md]\n---\n# 単位の食い違い\n税込みか税抜きかが資料で違う。\n";
    let closed = "---\ntype: Contradiction\ntitle: 通貨の食い違い\nresolved: true\naffects: [/req/price.md]\n---\n# 通貨の食い違い\n円かドルか。\n";
    let other = "---\ntype: Contradiction\ntitle: 納期の食い違い\nresolved: false\naffects: [/req/other.md]\n---\n# 納期の食い違い\n納期が違う。\n";
    let root = bundle_dir(
        "openissues",
        &[
            ("req/price.md", req),
            ("issues/open.md", open),
            ("issues/closed.md", closed),
            ("issues/other.md", other),
        ],
    );
    let must = |v: &Value| -> Vec<(String, Value)> {
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["must"] == true)
            .map(|r| {
                (
                    r["rel"].as_str().unwrap().to_string(),
                    r["open_issue"].clone(),
                )
            })
            .collect()
    };
    // 宣言がなければ、語に当たらない食い違いは出ない
    let v = json(&root, "", &["価格"], SearchOptions::default());
    assert!(must(&v).is_empty(), "{v}");
    let cfg = "[search.must_read]\nopen_issues = { type = \"Contradiction\", unresolved = { key = \"resolved\", value = false }, link_key = \"affects\" }\n";
    let v = json(&root, cfg, &["価格"], SearchOptions::default());
    assert_eq!(
        must(&v),
        vec![("issues/open.md".to_string(), Value::from("req/price.md"))],
        "{v}"
    );
    let r = &v["ranges"][0];
    assert_eq!(
        (r["from"].as_u64(), r["to"].as_u64()),
        (Some(7), Some(8)),
        "{v}"
    );
    let (_, out) = run(&root, cfg, &["価格"], SearchOptions::default());
    assert!(
        out.contains("issues/open.md:7-8［§単位の食い違い｜未解決: req/price.md に効く］"),
        "{out}"
    );
    // unresolved を省けば、その type のページはすべて
    let cfg2 =
        "[search.must_read]\nopen_issues = { type = \"Contradiction\", link_key = \"affects\" }\n";
    let v = json(&root, cfg2, &["価格"], SearchOptions::default());
    assert_eq!(must(&v).len(), 2, "{v}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn same_text_ranges_are_merged() {
    // 一覧の行と決定のページに同じ文。ほかに別の答えのページが 2 つ
    let list = "---\ntype: Index\ntitle: 決定の一覧\n---\n# 決定の一覧\n\n| 日付 | 決定 | 場 | ページ |\n|---|---|---|---|\n| 05-29 | 価格の上限を 1 万円に決めた | 定例 | [DEC-1](/decisions/dec-1.md) |\n| 06-05 | 納期を 3 か月に決めた | 定例 | [DEC-2](/decisions/dec-2.md) |\n";
    let dec1 = "---\ntype: Decision\ntitle: 上限の決定\n---\n# 上限の決定\n\n## 決定\n価格の上限を 1 万円に決めた。\n";
    let dec2 = "---\ntype: Decision\ntitle: 納期の決定\n---\n# 納期の決定\n\n## 決定\n納期を 3 か月に決めた。\n";
    let note = "---\ntype: Note\ntitle: メモ\n---\n# メモ\n\n## 書き方\n金額の欄には、価格を税込みで書くことにしている（見積もりの書き方の決まりの一部として、別の資料にも書いてある）。\n";
    let root = bundle_dir(
        "sametext",
        &[
            ("decisions/list.md", list),
            ("decisions/dec-1.md", dec1),
            ("decisions/dec-2.md", dec2),
            ("notes/memo.md", note),
        ],
    );
    let rels = |v: &Value| -> Vec<String> {
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| format!("{}:{}", r["rel"].as_str().unwrap(), r["from"]))
            .collect()
    };
    let top2 = SearchOptions {
        top: 2,
        recent: Some(0),
        ..SearchOptions::default()
    };
    // まとめなければ、同じ文の 2 範囲が上位 2 件を占める
    let off = "[search.sections]\nmerge_same = false\n";
    let v = json(&root, off, &["価格"], top2.clone());
    let o = rels(&v);
    assert_eq!(o.len(), 2, "{v}");
    assert!(!o.iter().any(|x| x.starts_with("notes/memo.md")), "{v}");
    // 既定はまとめる。上位 2 件に別の答え（メモ）が入り、まとめた範囲は also に
    let v = json(&root, "", &["価格"], top2.clone());
    let o = rels(&v);
    assert!(o.iter().any(|x| x.starts_with("notes/memo.md")), "{v}");
    let also: Vec<&Value> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["also"].as_array().unwrap())
        .collect();
    assert_eq!(also.len(), 1, "{v}");
    let (_, out) = run(&root, "", &["価格"], top2.clone());
    assert!(out.contains("  ＝ 同じ文: "), "{out}");

    // 作られたページ: 一覧の行は、リンク先の決定のページの範囲に置き換える
    let derived = "[search.derived]\npages = [{ path = \"decisions/list.md\", link_column = 4 }]\n";
    let v = json(&root, derived, &["価格"], SearchOptions::default());
    assert!(
        v["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["rel"] != "decisions/list.md"),
        "{v}"
    );
    let dec = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rel"] == "decisions/dec-1.md")
        .unwrap();
    assert_eq!(
        dec["also"],
        serde_json::json!(["decisions/list.md:9-9"]),
        "{v}"
    );
    // 元のページに当たりがなくても（語が一覧の行だけにある）、冒頭を範囲にする
    let v = json(&root, derived, &["06-05"], SearchOptions::default());
    let r0 = &v["ranges"][0];
    assert_eq!(r0["rel"], "decisions/dec-2.md", "{v}");
    assert_eq!(r0["also"], serde_json::json!(["decisions/list.md:10-10"]));
    let _ = std::fs::remove_dir_all(&root);
}

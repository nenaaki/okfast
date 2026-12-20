//! `okfast eval`: 正解のファイルで検索だけの評価を流す。search の JSON の範囲から数え直した値と一致すること。

use okfast::aliases::Dictionary;
use okfast::bundle::Bundle;
use okfast::command::{self, Command, Context, EvalOptions, SearchOptions};
use okfast::config::Config;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;

const CONFIG: &str = "[search]\nexclude = [\"raw/**\"]\n";

fn bundle_dir(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("okfast-eval-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let page = |title: &str, body: &str| format!("---\ntype: Note\ntitle: {title}\n---\n{body}");
    for (rel, text) in [
        (
            "topics/widget-pro.md",
            page(
                "Widget Pro",
                "# Widget Pro\n\n## 価格\nWidget Pro の価格は 5% 上げる。\n\n## 色\nWidget Pro の色は青。\n",
            ),
        ),
        (
            "topics/widget-pro_history.md",
            page(
                "Widget Pro の経緯",
                "# 経緯\n\n## 3/2\nWidget Pro の価格は据え置き。\n\n## 3/16\nWidget Pro の価格は 5% 上げると決めた。\n",
            ),
        ),
        (
            "notes/meeting.md",
            page(
                "定例",
                "# 定例\n\n## 議題\nWidget の出荷は 4 月。\n\n## 雑談\nGadget の話。\n",
            ),
        ),
        (
            "notes/other.md",
            page("ほか", "# ほか\nGadget の色は赤。\n"),
        ),
        (
            "raw/rec.md",
            page("記録", "# 記録\nWidget Pro の価格の話。\n"),
        ),
    ] {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn gold() -> Value {
    json!({
        "description": "試験用",
        "items": [
            {
                "id": "Q1",
                "queries": [["Widget Pro", "価格"]],
                "alias_queries": [["Widget", "価格|値段"], ["Widget Pro"]],
                "facts": [
                    {"m": 1, "page": "topics/widget-pro.md", "re": "5% 上げる"},
                    // 経緯のページも同じ事実として数える（glob）
                    {"m": 2, "page": "topics/widget-pro*.md", "re": "据え置き"},
                    {"m": 3, "page": "topics/widget-pro.md|notes/meeting.md", "re": "色は青"}
                ]
            },
            {
                "id": "Q2",
                "queries": [["Gadget"]],
                "topic": "notes/other.md",
                "facts": [
                    {"id": "red", "page": "notes/other.md", "re": "赤"},
                    {"page": "notes/meeting.md", "re": "Gadget の話"}
                ]
            },
            {
                "id": "Q3",
                "queries": [["出荷"]],
                "facts": [
                    {"m": 1, "page": "notes/meeting.md", "re": "4 月"},
                    {"m": 2, "page": "notes/missing.md", "re": "x"},
                    // frontmatter の行は正解にしない
                    {"m": 3, "page": "notes/meeting.md", "re": "^type:"}
                ]
            }
        ]
    })
}

struct Env {
    root: PathBuf,
    gold: PathBuf,
    bundle: Bundle,
    config: Config,
    dict: Dictionary,
}

impl Env {
    fn new(name: &str) -> Self {
        let root = bundle_dir(name);
        let gold = root.join("gold.json");
        std::fs::write(&gold, serde_json::to_string_pretty(&gold_value()).unwrap()).unwrap();
        let bundle = Bundle::load(&root).unwrap();
        let config = Config::parse(CONFIG, None).unwrap();
        let dict = Dictionary::build(&bundle, &config.aliases).unwrap();
        Env {
            root,
            gold,
            bundle,
            config,
            dict,
        }
    }

    fn cx(&self) -> Context<'_> {
        Context {
            bundle: &self.bundle,
            dict: &self.dict,
            config: &self.config,
            has_config: true,
        }
    }

    fn run(&self, cmd: Command) -> (u8, String) {
        let mut out = Vec::new();
        let code = command::run(&cmd, &self.cx(), &mut out).unwrap();
        (code, String::from_utf8(out).unwrap())
    }

    fn eval(&self, opts: EvalOptions) -> (u8, String) {
        self.run(Command::Eval {
            opts: EvalOptions {
                gold: self.gold.to_string_lossy().into_owned(),
                ..opts
            },
        })
    }

    fn eval_json(&self, opts: EvalOptions) -> Value {
        serde_json::from_str(&self.eval(EvalOptions { json: true, ..opts }).1).unwrap()
    }

    /// search の JSON の範囲の行（重なりは 1 回）。
    fn covered(&self, queries: &[Vec<&str>], k: usize) -> HashSet<(String, u64)> {
        let mut set = HashSet::new();
        for q in queries {
            let (_, out) = self.run(Command::Search {
                terms: q.iter().map(|s| s.to_string()).collect(),
                opts: SearchOptions {
                    json: true,
                    top: k,
                    ..SearchOptions::default()
                },
            });
            let v: Value = serde_json::from_str(&out).unwrap();
            for r in v["ranges"].as_array().unwrap() {
                for n in r["from"].as_u64().unwrap()..=r["to"].as_u64().unwrap() {
                    set.insert((r["rel"].as_str().unwrap().to_string(), n));
                }
            }
        }
        set
    }
}

fn gold_value() -> Value {
    gold()
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn counts_match_search_ranges() {
    let env = Env::new("counts");
    let v = env.eval_json(EvalOptions {
        ks: vec![1, 3],
        ..EvalOptions::default()
    });
    assert_eq!(v["items"], 3);
    assert_eq!(v["facts"], 8);
    assert_eq!(v["ks"], json!([1, 3]));
    let sets: Vec<&str> = v["sets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(sets, ["queries", "alias_queries"]);
    // 警告: ページがない・正解の行がない
    let w: Vec<&str> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(
        w,
        [
            "Q3 M2: ページ notes/missing.md がバンドルにない",
            "Q3 M2: 正解の行が見つからない",
            "Q3 M3: 正解の行が見つからない"
        ]
    );

    // 数え直し: 項目の問いの範囲の和に、事実の正解の行が入るか
    let g = gold();
    for (si, set) in ["queries", "alias_queries"].iter().enumerate() {
        let s = &v["sets"][si];
        let items: Vec<&Value> = g["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|it| it.get(*set).is_some())
            .collect();
        assert_eq!(s["items"], items.len());
        for (ki, k) in [1usize, 3].into_iter().enumerate() {
            let mut found = 0;
            let mut read = 0;
            for it in &items {
                let qs: Vec<Vec<&str>> = it[*set]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|q| {
                        q.as_array()
                            .unwrap()
                            .iter()
                            .map(|w| w.as_str().unwrap())
                            .collect()
                    })
                    .collect();
                let cov = env.covered(&qs, k);
                read += cov.len();
                for f in it["facts"].as_array().unwrap() {
                    let re = regex::Regex::new(f["re"].as_str().unwrap()).unwrap();
                    let hit = cov.iter().any(|(rel, n)| {
                        let pat = f["page"].as_str().unwrap();
                        let in_page = pat.split('|').any(|p| {
                            globset::Glob::new(p)
                                .unwrap()
                                .compile_matcher()
                                .is_match(rel)
                        });
                        let text = std::fs::read_to_string(env.root.join(rel)).unwrap();
                        let line = text.lines().nth(*n as usize - 1).unwrap_or("");
                        // frontmatter（1〜4 行目）は正解にしない
                        in_page && *n > 4 && re.is_match(line)
                    });
                    found += usize::from(hit);
                }
            }
            let r = &s["ks"][ki];
            assert_eq!(r["k"], k);
            assert_eq!(r["found"], found, "{set} k={k}");
            let avg = (read as f64 / items.len() as f64).round() as u64;
            assert_eq!(r["read"], avg, "{set} k={k}");
        }
    }
    // 上位 3 件では、価格の問いで色の節（Q1 M3）は拾えない。Q3 M2・M3 は正解の行がない
    assert_eq!(v["sets"][0]["ks"][1]["found"], 5);
    assert_eq!(
        v["sets"][0]["ks"][1]["misses"],
        json!(["Q1 M3", "Q3 M2", "Q3 M3"])
    );
}

#[test]
fn topic_pages() {
    let env = Env::new("topic");
    let v = env.eval_json(EvalOptions::default());
    let t = &v["sets"][0]["topic"];
    // Q1 は事実にいちばん多く出るページ（topics/widget-pro.md）、Q2 は topic の指定、Q3 は notes/meeting.md
    assert_eq!(t["searches"], 3);
    let (_, text) = env.run(Command::Search {
        terms: vec!["Widget Pro".into(), "価格".into()],
        opts: SearchOptions {
            json: true,
            ..SearchOptions::default()
        },
    });
    let s: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(s["topics"][0]["rel"], "topics/widget-pro.md");
    assert!(t["top1"].as_u64().unwrap() >= 1);
}

#[test]
fn text_detail_and_compare() {
    let env = Env::new("text");
    let other = env.root.join("other.toml");
    // 比べる設定: notes/** も除く（Q2・Q3 の正解が拾えなくなる）
    std::fs::write(&other, "[search]\nexclude = [\"raw/**\", \"notes/**\"]\n").unwrap();
    let (code, text) = env.eval(EvalOptions {
        ks: vec![3],
        detail: true,
        compare: Some(other.to_string_lossy().into_owned()),
        ..EvalOptions::default()
    });
    assert_eq!(code, 0);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("# eval: "), "{text}");
    assert!(lines[0].ends_with("gold.json（項目 3・正解 8）"), "{text}");
    assert!(text.contains("## queries（3 問・正解 8 件）\n| 設定 | 上位 3 で拾えた／読む行 | 主題のページの 1 位／上位 2 件（3 回の検索） |\n|---|---|---|\n| 今の設定 | 5/8（63%）／"), "{text}");
    assert!(text.contains("| other.toml | 2/8（25%）／"), "{text}");
    assert!(
        text.contains("- 上位 3 で取りこぼし（今の設定）: Q1 M3、Q3 M2、Q3 M3\n"),
        "{text}"
    );
    assert!(
        text.contains(
            "- 上位 3 で取りこぼし（other.toml）: Q1 M3、Q2 red、Q2 #2、Q3 M1、Q3 M2、Q3 M3\n"
        ),
        "{text}"
    );
    let v = env.eval_json(EvalOptions {
        ks: vec![3],
        compare: Some(other.to_string_lossy().into_owned()),
        ..EvalOptions::default()
    });
    assert_eq!(v["compare"]["sets"][0]["ks"][0]["found"], 2);
}

#[test]
fn errors() {
    let env = Env::new("errors");
    let bad = |text: &str| {
        std::fs::write(&env.gold, text).unwrap();
        let mut out = Vec::new();
        command::run(
            &Command::Eval {
                opts: EvalOptions {
                    gold: env.gold.to_string_lossy().into_owned(),
                    ..EvalOptions::default()
                },
            },
            &env.cx(),
            &mut out,
        )
        .unwrap_err()
        .to_string()
    };
    assert!(bad("{").contains("JSON として読めない"));
    assert!(bad("{}").contains("items（配列）がない"));
    assert!(
        bad(r#"{"items":[{"id":"A","queries":[["x"]],"facts":[{"page":"a.md","re":"("}]}]}"#)
            .contains("A #1 の re が正規表現として読めない")
    );
    assert!(
        bad(r#"{"items":[{"id":"A","queries":["x"],"facts":[]}]}"#)
            .contains("A の queries は、語の配列の配列")
    );
    std::fs::write(&env.gold, serde_json::to_string(&gold()).unwrap()).unwrap();
    let mut out = Vec::new();
    let e = command::run(
        &Command::Eval {
            opts: EvalOptions {
                gold: env.gold.to_string_lossy().into_owned(),
                ks: vec![0],
                ..EvalOptions::default()
            },
        },
        &env.cx(),
        &mut out,
    );
    assert!(e.is_err());
}

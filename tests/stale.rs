//! `okfast stale`: `stale_after`（OKF 0.3 §5.5）を過ぎたページと、書式の誤り。search の範囲の印。

use okfast::aliases::Dictionary;
use okfast::bundle::Bundle;
use okfast::command::{self, Command, Context, SearchOptions, StaleOptions};
use okfast::config::Config;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn bundle_dir(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("okfast-stale-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let page = |title: &str, extra: &str| {
        format!("---\ntype: Note\ntitle: {title}\n{extra}---\n# {title}\nWidget の説明\n")
    };
    for (rel, text) in [
        (
            "a/past.md",
            page("過ぎた", "stale_after: \"2026-09-23T00:00:00Z\"\n"),
        ),
        // 2026-12-31T23:00:00+09:00 = 2026-12-31T14:00:00Z
        (
            "a/offset.md",
            page("オフセット", "stale_after: 2026-12-31T23:00:00+09:00\n"),
        ),
        ("a/date.md", page("日付だけ", "stale_after: 2027-01-01\n")),
        (
            "a/far.md",
            page("先", "stale_after: \"2999-01-01T00:00:00Z\"\n"),
        ),
        ("a/bad.md", page("書式の誤り", "stale_after: 2026/09/23\n")),
        (
            "a/nooffset.md",
            page("オフセットなし", "stale_after: 2026-09-23T00:00:00\n"),
        ),
        ("a/number.md", page("数", "stale_after: 20260923\n")),
        ("a/empty.md", page("空", "stale_after: \"\"\n")),
        ("a/null.md", page("null", "stale_after:\n")),
        ("a/none.md", page("なし", "")),
        ("raw/old.md", page("除外", "stale_after: 2020-01-01\n")),
    ] {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn run(root: &Path, cmd: Command) -> (u8, String) {
    let bundle = Bundle::load(root).unwrap();
    let config = Config::parse("[search]\nexclude = [\"raw/**\"]\n", None).unwrap();
    let dict = Dictionary::build(&bundle, &config.aliases).unwrap();
    let cx = Context {
        bundle: &bundle,
        dict: &dict,
        config: &config,
        has_config: true,
    };
    let mut out = Vec::new();
    let code = command::run(&cmd, &cx, &mut out).unwrap();
    (code, String::from_utf8(out).unwrap())
}

fn stale(root: &Path, opts: StaleOptions) -> (u8, String) {
    run(root, Command::Stale { opts })
}

fn json(root: &Path, opts: StaleOptions) -> Value {
    let (_, out) = stale(root, StaleOptions { json: true, ..opts });
    serde_json::from_str(&out).unwrap()
}

fn rels(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["rel"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn stale_after_states() {
    let root = bundle_dir("states");
    let at = |s: &str| StaleOptions {
        at: Some(s.into()),
        ..StaleOptions::default()
    };

    let v = json(&root, at("2026-12-31T13:59:59Z"));
    assert_eq!(v["at"], "2026-12-31T13:59:59Z");
    assert_eq!(rels(&v, "stale"), ["a/past.md"]);
    assert_eq!(v["stale"][0]["days"], 99);
    assert_eq!(v["stale"][0]["line"], 4);
    assert_eq!(v["stale"][0]["title"], "過ぎた");
    // 読めない値は新しいものとして扱わない。空・null はキーがないのと同じ
    assert_eq!(
        rels(&v, "malformed"),
        ["a/bad.md", "a/nooffset.md", "a/number.md"]
    );
    assert_eq!(v["with_key"], 7);
    assert_eq!(v["fresh"], 3);
    assert_eq!(v["searched"], 10);
    assert_eq!(v["excluded"], 1);
    assert_eq!(v["exclude"][0], "raw/**");

    // ちょうどその時刻で切れる（now >= stale_after）。オフセットは UTC に直して比べる
    let v = json(&root, at("2026-12-31T23:00:00+09:00"));
    assert_eq!(rels(&v, "stale"), ["a/past.md", "a/offset.md"]);
    // 日付だけはその日の UTC の 0 時
    let v = json(&root, at("2027-01-01T00:00:00Z"));
    assert_eq!(rels(&v, "stale"), ["a/past.md", "a/offset.md", "a/date.md"]);
    let v = json(&root, at("2027-01-01T08:59:59+09:00"));
    assert_eq!(rels(&v, "stale"), ["a/past.md", "a/offset.md"]);

    // まもなく切れる
    let v = json(
        &root,
        StaleOptions {
            within: Some("2d".into()),
            ..at("2026-12-30T00:00:00Z")
        },
    );
    assert_eq!(rels(&v, "soon"), ["a/offset.md", "a/date.md"]);
    assert_eq!(v["soon"][0]["days"], 1);
    assert_eq!(v["within"], "2d");

    // --all・--path
    let v = json(
        &root,
        StaleOptions {
            all: true,
            ..at("2026-12-31T00:00:00Z")
        },
    );
    assert_eq!(rels(&v, "stale"), ["raw/old.md", "a/past.md"]);
    let v = json(
        &root,
        StaleOptions {
            paths: vec!["raw/**".into()],
            ..at("2026-12-31T00:00:00Z")
        },
    );
    assert_eq!(rels(&v, "stale"), ["raw/old.md"]);
    assert_eq!(v["searched"], 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn text_output() {
    let root = bundle_dir("text");
    let (code, text) = stale(
        &root,
        StaleOptions {
            at: Some("2026-12-30T00:00:00Z".into()),
            within: Some("2d".into()),
            ..StaleOptions::default()
        },
    );
    assert_eq!(code, 0);
    let expected = "\
# stale: stale_after のあるページ 7・切れた 1・まもなく 2（2d 以内）・書式の誤り 3（時点 2026-12-30T00:00:00Z）
# 見たページ 10、除外 1: raw/** — --all で含める
## 切れた（stale_after を過ぎた。誤りという意味ではなく、もう一度確かめる。期限の古い順）
a/past.md:4｜過ぎた｜stale_after: 2026-09-23T00:00:00Z（98 日前）
## まもなく切れる（期限の早い順）
a/offset.md:4｜オフセット｜stale_after: 2026-12-31T23:00:00+09:00（あと 1 日）
a/date.md:4｜日付だけ｜stale_after: 2027-01-01（あと 2 日）
## 書式の誤り（読めない値は新しいものとして扱わない。2026-06-30T00:00:00Z のようなオフセットつきの日時か、2026-06-30 で書き直す）
a/bad.md:4｜書式の誤り｜stale_after: 2026/09/23
a/nooffset.md:4｜オフセットなし｜stale_after: 2026-09-23T00:00:00
a/number.md:4｜数｜stale_after: 20260923
# 判定はしない。中身を確かめ、まだ正しければ stale_after を先に延ばす（違っていれば直す）
";
    assert_eq!(text, expected);

    // 読めない指定はエラー
    let bundle = Bundle::load(&root).unwrap();
    let config = Config::default();
    let dict = Dictionary::build(&bundle, &config.aliases).unwrap();
    let cx = Context {
        bundle: &bundle,
        dict: &dict,
        config: &config,
        has_config: false,
    };
    for opts in [
        StaleOptions {
            at: Some("2026/12/30".into()),
            ..StaleOptions::default()
        },
        StaleOptions {
            within: Some("30".into()),
            ..StaleOptions::default()
        },
    ] {
        let mut out = Vec::new();
        assert!(command::run(&Command::Stale { opts }, &cx, &mut out).is_err());
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// search は、stale_after が切れたページ（と書式の誤り）の範囲に印を付ける。順位は変えない。
#[test]
fn search_marks_stale_ranges() {
    let root = bundle_dir("search");
    let (_, out) = run(
        &root,
        Command::Search {
            terms: vec!["Widget".into()],
            opts: SearchOptions {
                json: true,
                top: 20,
                ..SearchOptions::default()
            },
        },
    );
    let v: Value = serde_json::from_str(&out).unwrap();
    let stale: Vec<&str> = v["ranges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["stale"] == true)
        .map(|r| r["rel"].as_str().unwrap())
        .collect();
    // 今の時点で切れている a/past.md と、書式の誤り 3 件（offset・date・far は 2026-12-31 以降なので、
    // この試験を 2026-12-31 より後に流すと増える）
    for rel in ["a/past.md", "a/bad.md", "a/nooffset.md", "a/number.md"] {
        assert!(stale.contains(&rel), "{rel}: {stale:?}");
    }
    assert!(!stale.contains(&"a/far.md"));
    assert!(!stale.contains(&"a/none.md"));

    let (_, text) = run(
        &root,
        Command::Search {
            terms: vec!["Widget".into()],
            opts: SearchOptions {
                top: 20,
                ..SearchOptions::default()
            },
        },
    );
    assert!(
        text.contains("stale_after 切れ（2026-09-23T00:00:00Z）"),
        "{text}"
    );
    assert!(text.contains("stale_after の書式の誤り"), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}

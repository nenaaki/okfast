//! 検索だけの評価（`okfast eval`）。正解のファイルの問いを search と同じ条件で流し、上位 k 件の範囲に
//! 正解の行が入った数と、読む行の数を数える。モデルは動かさない。
//!
//! 正解のファイルの書式は `docs/eval.md`。
//!
//! - 問いの組: 項目の `queries` と、名前が `_queries` で終わるキー（`alias_queries` など）。組ごとに数える
//!   （`queries` を先頭に、残りは名前の順）
//! - 拾えた: 項目のどれかの問いの検索で返した範囲（必ず読む範囲・上位・新しい記録のすべて）に、事実の正解の行が
//!   1 つでも入っている
//! - 読む行: 項目の問いの検索で返した範囲の行（重なりは 1 回）の数。組の項目の平均を出す
//! - 主題のページ: 項目の主題のページ（`topic`、なければ事実の `page` にいちばん多く出るページ）が、検索の
//!   主題のページの 1 位・上位 2 件に入った回数（問いごとに数える）

use crate::aliases::Dictionary;
use crate::bundle::{Bundle, Page};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::families::Families;
use crate::ranges::{self, RangeOptions};
use crate::search::Query;
use crate::selector::compile_glob;
use rayon::prelude::*;
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// 正解の 1 件（事実）。
#[derive(Debug, Clone)]
pub struct Fact {
    /// 表示の名前（`<項目の id> <事実の id>`）。
    pub label: String,
    /// 正解の行（ページの相対パス, ファイル上の行番号）。
    pub lines: Vec<(String, usize)>,
}

/// 正解の 1 項目（問い）。
#[derive(Debug, Clone)]
pub struct Item {
    /// id。
    pub id: String,
    /// 組の名前 → 問い（語の並び）の並び。
    pub queries: BTreeMap<String, Vec<Vec<String>>>,
    /// 事実。
    pub facts: Vec<Fact>,
    /// 主題のページ（なければ主題のページは数えない）。
    pub topic: Option<String>,
}

/// 読んだ正解のファイル。
#[derive(Debug, Clone)]
pub struct Gold {
    /// 項目。
    pub items: Vec<Item>,
    /// 組の名前（`queries` を先頭に、残りは名前の順）。
    pub sets: Vec<String>,
    /// 正解の行が 1 つもない事実・バンドルにないページなどの警告。
    pub warnings: Vec<String>,
}

fn bad(m: impl Into<String>) -> Error {
    Error::Query(format!("正解のファイル: {}", m.into()))
}

/// 名前が問いの組か（`queries` か、`_queries` で終わる）。
fn is_query_set(key: &str) -> bool {
    key == "queries" || key.ends_with("_queries")
}

impl Gold {
    /// JSON の文字列から読み、正解の行をバンドルから探す。
    pub fn parse(src: &str, bundle: &Bundle) -> Result<Self> {
        let v: Value = serde_json::from_str(src).map_err(|e| {
            bad(format!(
                "JSON として読めない（{} 行 {} 列）: {e}",
                e.line(),
                e.column()
            ))
        })?;
        let items = v
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("items（配列）がない"))?;
        let mut sets: Vec<String> = Vec::new();
        let mut warnings = Vec::new();
        let mut out = Vec::with_capacity(items.len());
        for (i, it) in items.iter().enumerate() {
            let id = match it.get("id") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => format!("#{}", i + 1),
            };
            let obj = it
                .as_object()
                .ok_or_else(|| bad(format!("items[{i}] がオブジェクトでない")))?;
            let mut queries = BTreeMap::new();
            for (k, val) in obj {
                if !is_query_set(k) {
                    continue;
                }
                let qs = parse_queries(val).ok_or_else(|| {
                    bad(format!(
                        "{id} の {k} は、語の配列の配列（[[\"語\", \"語|語\"], …]）"
                    ))
                })?;
                if qs.is_empty() {
                    continue;
                }
                if !sets.contains(k) {
                    sets.push(k.clone());
                }
                queries.insert(k.clone(), qs);
            }
            let facts_v = it
                .get("facts")
                .and_then(Value::as_array)
                .ok_or_else(|| bad(format!("{id} に facts（配列）がない")))?;
            let mut facts = Vec::with_capacity(facts_v.len());
            let mut counts: Vec<(String, usize)> = Vec::new();
            for (j, f) in facts_v.iter().enumerate() {
                let fid = match (f.get("id"), f.get("m")) {
                    (Some(Value::String(s)), _) => s.clone(),
                    (Some(Value::Number(n)), _) => n.to_string(),
                    (_, Some(Value::Number(n))) => format!("M{n}"),
                    (_, Some(Value::String(s))) => format!("M{s}"),
                    _ => format!("#{}", j + 1),
                };
                let label = format!("{id} {fid}");
                let page = f
                    .get("page")
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad(format!("{label} に page（文字列）がない")))?;
                let re = f
                    .get("re")
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad(format!("{label} に re（文字列）がない")))?;
                let re = Regex::new(re)
                    .map_err(|e| bad(format!("{label} の re が正規表現として読めない: {e}")))?;
                let mut lines = Vec::new();
                for p in page.split('|').map(str::trim).filter(|p| !p.is_empty()) {
                    let pages = matching_pages(bundle, p)?;
                    if pages.is_empty() {
                        warnings.push(format!("{label}: ページ {p} がバンドルにない"));
                    }
                    if !is_glob(p) {
                        match counts.iter_mut().find(|(q, _)| q == p) {
                            Some(c) => c.1 += 1,
                            None => counts.push((p.to_string(), 1)),
                        }
                    }
                    for pg in pages {
                        for (n, l) in pg.body_lines() {
                            if re.is_match(l) {
                                lines.push((pg.rel.clone(), n));
                            }
                        }
                    }
                }
                if lines.is_empty() {
                    warnings.push(format!("{label}: 正解の行が見つからない"));
                }
                lines.sort();
                lines.dedup();
                facts.push(Fact { label, lines });
            }
            // 主題のページ: 指定がなければ、事実の page にいちばん多く出るページ（同数なら先に出たもの）
            let topic = match it.get("topic") {
                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                Some(Value::Null) | None => counts
                    .iter()
                    .fold(None::<&(String, usize)>, |best, c| match best {
                        Some(b) if b.1 >= c.1 => Some(b),
                        _ => Some(c),
                    })
                    .map(|c| c.0.clone()),
                Some(_) => None,
            };
            out.push(Item {
                id,
                queries,
                facts,
                topic,
            });
        }
        // JSON のオブジェクトのキーの順は保たれないので、`queries` を先頭に、残りは名前の順にそろえる
        sets.sort_by(|a, b| (a != "queries", a).cmp(&(b != "queries", b)));
        Ok(Gold {
            items: out,
            sets,
            warnings,
        })
    }
}

fn parse_queries(v: &Value) -> Option<Vec<Vec<String>>> {
    v.as_array()?
        .iter()
        .map(|q| {
            q.as_array()?
                .iter()
                .map(|w| w.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
        })
        .collect()
}

fn is_glob(p: &str) -> bool {
    p.contains(['*', '?', '[', '{'])
}

fn matching_pages<'a>(bundle: &'a Bundle, p: &str) -> Result<Vec<&'a Page>> {
    if !is_glob(p) {
        return Ok(bundle.page(p).into_iter().collect());
    }
    let g = compile_glob(p)?.compile_matcher();
    Ok(bundle
        .pages
        .iter()
        .filter(|pg| g.is_match(&pg.rel))
        .map(|pg| &**pg)
        .collect())
}

/// 評価の指定（search と同じ名前のもの）。
#[derive(Debug, Clone, Default)]
pub struct Options<'o> {
    /// 数える上位の件数（search の `--top`）。
    pub ks: &'o [usize],
    /// search の `--per-page`（`None` は search の既定）。
    pub per_page: Option<usize>,
    /// search の `--recent`（`None` は設定の `[search.recent] count`）。
    pub recent: Option<usize>,
    /// search の `--all`。
    pub include_all: bool,
    /// search の `--path`。
    pub paths: &'o [String],
    /// search の `--no-aliases`。
    pub no_aliases: bool,
}

/// 上位 k 件の結果。
#[derive(Debug, Clone)]
pub struct KResult {
    /// 上位の件数。
    pub k: usize,
    /// 拾えた事実の数。
    pub found: usize,
    /// 読む行の合計（項目ごとの和）。
    pub read: usize,
    /// 拾えなかった事実（表示の名前）。
    pub misses: Vec<String>,
}

/// 主題のページの結果。
#[derive(Debug, Clone, Default)]
pub struct TopicResult {
    /// 数えた検索の回数（主題のページが決まる項目の問いの数）。
    pub searches: usize,
    /// 主題のページの 1 位が正解だった回数。
    pub top1: usize,
    /// 上位 2 件に入った回数。
    pub top2: usize,
    /// 上位 2 件に入らなかった問い（`<id>（1 位: <ページ>）`）。
    pub misses: Vec<String>,
}

/// 1 つの問いの組の結果。
#[derive(Debug, Clone)]
pub struct SetResult {
    /// 組の名前（`queries`・`alias_queries` など）。
    pub name: String,
    /// 項目の数。
    pub items: usize,
    /// 事実の数。
    pub facts: usize,
    /// 上位 k 件ごとの結果（`Options::ks` の順）。
    pub ks: Vec<KResult>,
    /// 主題のページ。
    pub topic: TopicResult,
}

/// 評価する。
pub fn evaluate(
    bundle: &Bundle,
    dict: &Dictionary,
    config: &Config,
    gold: &Gold,
    opt: &Options<'_>,
) -> Result<Vec<SetResult>> {
    let cfg = &config.search;
    let fam = Families::new(bundle, &config.families);
    let base = RangeOptions {
        include_all: opt.include_all,
        short_max: config.aliases.matching.short_max,
        top: 0,
        per_page: opt
            .per_page
            .unwrap_or(crate::command::SearchOptions::default().per_page),
        recent: opt.recent.unwrap_or(cfg.recent.count),
        since: None,
        sort_date: false,
        paths: opt.paths,
        explain: false,
        outline: 0,
    };
    let qdict = (!opt.no_aliases).then_some(dict);
    let mut out = Vec::new();
    for set in &gold.sets {
        let items: Vec<&Item> = gold
            .items
            .iter()
            .filter(|it| it.queries.contains_key(set))
            .collect();
        // 項目ごと・k ごとに（拾えた事実の印, 読む行の数）、と主題のページの（1 位, 上位 2 件, 1 位のページ）
        type PerItem = (Vec<(Vec<bool>, usize)>, Vec<(bool, bool, Option<String>)>);
        let per_item: Vec<PerItem> = items
            .par_iter()
            .map(|it| -> Result<PerItem> {
                let qs = &it.queries[set];
                let parsed: Vec<Query> = qs
                    .iter()
                    .map(|q| Query::parse(q, qdict))
                    .collect::<Result<_>>()?;
                let mut per_k = Vec::with_capacity(opt.ks.len());
                let mut topics = Vec::new();
                for (ki, &k) in opt.ks.iter().enumerate() {
                    let o = RangeOptions {
                        top: k,
                        ..base.clone()
                    };
                    let mut covered: HashSet<(&str, usize)> = HashSet::new();
                    for q in &parsed {
                        let r = ranges::search_ranges(bundle, dict, q, cfg, &fam, &o)?;
                        for rg in &r.ranges {
                            for n in rg.from..=rg.to {
                                covered.insert((rg.rel, n));
                            }
                        }
                        // 主題のページの並びは上位の件数によらないので、最初の k で数える
                        if ki == 0 {
                            if let Some(t) = &it.topic {
                                let order: Vec<&str> = r.topics.iter().map(|x| x.rel).collect();
                                topics.push((
                                    order.first() == Some(&t.as_str()),
                                    order.iter().take(2).any(|x| x == t),
                                    order.first().map(|x| x.to_string()),
                                ));
                            }
                        }
                    }
                    let found = it
                        .facts
                        .iter()
                        .map(|f| {
                            f.lines
                                .iter()
                                .any(|(rel, n)| covered.contains(&(rel.as_str(), *n)))
                        })
                        .collect();
                    per_k.push((found, covered.len()));
                }
                Ok((per_k, topics))
            })
            .collect::<Result<_>>()?;
        let facts = items.iter().map(|it| it.facts.len()).sum();
        let ks = opt
            .ks
            .iter()
            .enumerate()
            .map(|(ki, &k)| {
                let mut r = KResult {
                    k,
                    found: 0,
                    read: 0,
                    misses: Vec::new(),
                };
                for (it, (per_k, _)) in items.iter().zip(&per_item) {
                    let (found, read) = &per_k[ki];
                    r.read += read;
                    for (f, ok) in it.facts.iter().zip(found) {
                        if *ok {
                            r.found += 1;
                        } else {
                            r.misses.push(f.label.clone());
                        }
                    }
                }
                r
            })
            .collect();
        let mut topic = TopicResult::default();
        for (it, (_, ts)) in items.iter().zip(&per_item) {
            for (t1, t2, first) in ts {
                topic.searches += 1;
                topic.top1 += usize::from(*t1);
                topic.top2 += usize::from(*t2);
                if !t2 {
                    let name = first
                        .as_deref()
                        .map_or("なし", |p| p.rsplit('/').next().unwrap_or(p));
                    topic.misses.push(format!("{}（1 位: {name}）", it.id));
                }
            }
        }
        out.push(SetResult {
            name: set.clone(),
            items: items.len(),
            facts,
            ks,
            topic,
        });
    }
    Ok(out)
}

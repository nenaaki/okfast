//! 最新の結論に追いついていない記述の候補（`okfast drift`）。
//!
//! 同じ結論が複数のページに写されたあと、結論が変わって一部にだけ変更の印が付いたとき、印の付いていない
//! 写しを候補として返す。**判定はしない**（本当に古いままかは AI か人が決める）。
//!
//! - 印の行（`[search.timeline] superseded` に当たる行）ごとに、次の 3 つがそろった行を候補にする
//!   1. 同じ出典を引いている: 印の行と同じページの行、印の行のページへのリンクがある行、印の行と同じ
//!      出典（リンク先のページ・脚注の定義の本文、または脚注の id と定義の中の日付）を引いている行、
//!      印の行が出典として引いているページの行、印の行と同じ日付の行（同じ日の出来事）。印の行の変更先
//!      （連鎖でたどったページ）は出典に数えない
//!   2. 中身が似ている: 印の行との文字の 2-gram の重なり（Dice 係数。リンクは表示の文字ごと除く）が
//!      `[drift] min_score` 以上
//!   3. 印がない
//! - さらに、日付が変更先の日付より前の行に絞る（変更先の日付が読めなければ、印の行の日付以前。日付が
//!   取れない行は絞らない）
//! - 1 つの行が複数の印の行に似ていれば、いちばん似ている印の行を理由にする
//! - 並びは、種類の付いた行が先、その中で点の高い順
//! - 連鎖の不備（変更先へのリンクがない・リンク先に行がない・リンク切れ・途中で切れた・輪）も返す

use crate::bundle::{self, Bundle, Page};
use crate::config::Config;
use crate::dates::{self, Date};
use crate::error::Result;
use crate::markdown::{footnote_def, link_targets};
use crate::sections::heading_of;
use crate::selector::compile_globset;
use crate::timeline::{self, ChainEnd, Step};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

/// drift の指定。
#[derive(Debug, Clone, Default)]
pub struct Options<'o> {
    /// 除外を無視してすべてのページを見る。
    pub include_all: bool,
    /// 空でなければ、この glob に当たるページの行だけを候補にする（印の行はバンドル全体から集める）。
    pub paths: &'o [String],
    /// 似ている度合いの下限（`None` なら設定の `[drift] min_score`）。
    pub min_score: Option<f64>,
}

/// 印の行。
#[derive(Debug, Clone)]
pub struct Mark<'a> {
    /// ページの相対パス。
    pub rel: &'a str,
    /// ファイル上の行番号（1 始まり）。
    pub line: usize,
    /// 行の日付。
    pub date: Option<Date>,
    /// 変更先の日付（印の `{date}`）。
    pub changed: Option<Date>,
    /// 行の内容。
    pub text: &'a str,
    /// たどった変更先。
    pub chain: Vec<Step<'a>>,
    /// たどるのを止めた理由。
    pub end: ChainEnd,
}

impl Mark<'_> {
    /// 最新の行（印のない行に着いたときだけ）。
    pub fn latest(&self) -> Option<&Step<'_>> {
        if self.end == ChainEnd::Latest {
            self.chain.last()
        } else {
            None
        }
    }
}

/// 候補の行。
#[derive(Debug, Clone)]
pub struct Candidate<'a> {
    /// ページの相対パス。
    pub rel: &'a str,
    /// ファイル上の行番号（1 始まり）。
    pub line: usize,
    /// 行の日付。
    pub date: Option<Date>,
    /// 行の種類。
    pub kind: Option<&'a str>,
    /// 行の内容。
    pub text: &'a str,
    /// 似ている度合い（0〜1）。
    pub score: f64,
    /// いちばん似ている印の行（[`DriftResult::marks`] の添え字）。
    pub mark: usize,
}

/// drift の結果。
#[derive(Debug, Clone)]
pub struct DriftResult<'a> {
    /// 印の行（パス・行の順）。
    pub marks: Vec<Mark<'a>>,
    /// 候補（種類の付いた行が先、点の高い順）。
    pub candidates: Vec<Candidate<'a>>,
    /// 見たページの数。
    pub searched: usize,
    /// 除外したページの数。
    pub excluded: usize,
    /// 使った下限。
    pub min_score: f64,
}

impl DriftResult<'_> {
    /// 連鎖の不備のある印の行（最新に着かなかったもの）。
    pub fn problems(&self) -> impl Iterator<Item = &Mark<'_>> {
        self.marks.iter().filter(|m| m.end != ChainEnd::Latest)
    }
}

/// 出典の鍵（リンク先のページ・脚注の定義の本文・脚注の id と日付）のハッシュ値。
type Key = u64;

fn key_of(tag: u8, parts: &[&str]) -> Key {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tag.hash(&mut h);
    for p in parts {
        p.hash(&mut h);
    }
    h.finish()
}

/// ページの鍵（そのページへのリンク、そのページの行）。
fn page_key(rel: &str) -> Key {
    key_of(b'p', &[rel])
}

/// ページの脚注の定義（id → 鍵: 本文・id と日付・本文の中のページへのリンク）。
fn footnotes(page: &Page) -> HashMap<&str, Vec<Key>> {
    let mut out = HashMap::new();
    if !page.body().contains("[^") {
        return out;
    }
    for (_, line) in page.body_lines() {
        let Some((id, body)) = footnote_def(line) else {
            continue;
        };
        let mut keys = Vec::new();
        // 本文は空白の違いを無視する
        let mut h = std::collections::hash_map::DefaultHasher::new();
        b'n'.hash(&mut h);
        let mut any = false;
        for tok in body.split_whitespace() {
            tok.hash(&mut h);
            any = true;
        }
        if any {
            keys.push(h.finish());
        }
        // 同じ出典でも、ページごとに定義の書き方が違うことがある。id と定義の中の日付が同じなら
        // 同じ出典とみなす（`[^1]` のような番号がぶつからないよう、日付のない定義は使わない）
        if let Some(d) = dates::newest_in(body) {
            keys.push(key_of(b'f', &[id, &d.to_string()]));
        }
        if body.contains("](") {
            keys.extend(
                link_targets(body, &page.rel)
                    .iter()
                    .filter(|l| bundle::is_page_path(l))
                    .map(|l| page_key(l)),
            );
        }
        out.insert(id, keys);
    }
    out
}

/// 行の出典の鍵（行の中のページへのリンクと、参照している脚注の定義）。
fn source_keys(text: &str, rel: &str, notes: &HashMap<&str, Vec<Key>>) -> Vec<Key> {
    let mut keys: Vec<Key> = Vec::new();
    if text.contains("](") {
        keys.extend(
            link_targets(text, rel)
                .iter()
                .filter(|l| bundle::is_page_path(l))
                .map(|l| page_key(l)),
        );
    }
    if !notes.is_empty() {
        for id in footnote_refs(text) {
            if let Some(k) = notes.get(id) {
                keys.extend_from_slice(k);
            }
        }
    }
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// 行の中の脚注の参照 `[^id]` の id。
fn footnote_refs(line: &str) -> impl Iterator<Item = &str> {
    let mut rest = line;
    std::iter::from_fn(move || {
        let i = rest.find("[^")?;
        let after = &rest[i + 2..];
        let j = after.find(']')?;
        rest = &after[j + 1..];
        Some(&after[..j])
    })
}

/// 印のない行（候補になりうる行）。
struct Line<'a> {
    page: &'a Page,
    /// 本文の中の行（0 始まり）。
    i: usize,
    line: usize,
    date: Option<Date>,
    text: &'a str,
    keys: Vec<Key>,
}

/// 1 ページを走査した結果。
struct Scanned<'a> {
    marks: Vec<(Mark<'a>, Vec<Key>)>,
    lines: Vec<Line<'a>>,
}

/// 似ている度合いを測る文字の 2-gram。リンク `[表示](行き先)` は表示の文字ごと除く（変更先へのリンクの
/// 題名や、関連ページの一覧の行が、中身として似ているとみなされないように）。リンクのない行は、検索用に
/// 正規化済みの本文を使う。
fn line_grams(page: &Page, i: usize, text: &str) -> Vec<u64> {
    if text.contains("](") {
        return timeline::grams(&strip_links(text));
    }
    let ix = page.text_index();
    let (s, e) = ix.folded_line_range(i);
    timeline::grams_folded(&ix.folded()[s..e])
}

/// バンドルから、最新の結論に追いついていない記述の候補を探す。
pub fn drift<'a>(
    bundle: &'a Bundle,
    config: &'a Config,
    opt: &Options<'_>,
) -> Result<DriftResult<'a>> {
    let cfg = &config.search;
    let tl = &cfg.timeline;
    let min_score = opt.min_score.unwrap_or(config.drift.min_score);
    let exclude = compile_globset(&cfg.exclude)?;
    let paths = compile_globset(opt.paths)?;
    let sources = cfg.recent.sources();
    let pages: Vec<&'a Page> = bundle
        .pages
        .iter()
        .map(|p| &**p)
        .filter(|p| opt.include_all || !exclude.is_match(&p.rel))
        .collect();
    let searched = pages.len();
    let excluded = bundle.pages.len() - searched;
    let empty = |marks| DriftResult {
        marks,
        candidates: Vec::new(),
        searched,
        excluded,
        min_score,
    };
    if tl.superseded.is_empty() {
        return Ok(empty(Vec::new()));
    }

    // ページごとに、印の行と、印のない行（候補の範囲のページだけ）を集める
    let scanned: Vec<Scanned<'a>> = pages
        .par_iter()
        .map(|&page| {
            let rel = page.rel.as_str();
            let in_scope = opt.paths.is_empty() || paths.is_match(rel);
            let line_dates = (!sources.is_empty())
                .then(|| dates::cached_line_dates(page, &sources, &cfg.recent.table_columns));
            let base = dates::generated_at(page);
            let notes = footnotes(page);
            let first = page.body_line();
            let ix = page.text_index();
            let body = page.body();
            let mut out = Scanned {
                marks: Vec::new(),
                lines: Vec::new(),
            };
            for i in 0..ix.lines() {
                let text = ix.line(body, i);
                if !timeline::is_entry_line(text) || heading_of(text).is_some() {
                    continue;
                }
                let line = first + i;
                let date = line_dates.as_ref().and_then(|d| d[i]);
                if let Some(changed) = timeline::mark_date(tl, text, base.or(date)) {
                    let kind = timeline::kind_of(tl, text);
                    let (chain, end) =
                        timeline::follow(bundle, cfg, (rel, line, text), kind, changed);
                    let mark = Mark {
                        rel,
                        line,
                        date,
                        changed,
                        text,
                        chain,
                        end,
                    };
                    out.marks.push((mark, source_keys(text, rel, &notes)));
                } else if in_scope {
                    out.lines.push(Line {
                        page,
                        i,
                        line,
                        date,
                        text,
                        keys: source_keys(text, rel, &notes),
                    });
                }
            }
            out
        })
        .collect();

    let mut marks: Vec<Mark<'a>> = Vec::new();
    let mut mark_keys: Vec<Vec<Key>> = Vec::new();
    let mut lines: Vec<Line<'a>> = Vec::new();
    for s in scanned {
        for (m, k) in s.marks {
            marks.push(m);
            mark_keys.push(k);
        }
        lines.extend(s.lines);
    }
    if marks.is_empty() {
        return Ok(empty(marks));
    }
    // 出典の鍵・ページ・日付 → 印のない行（lines の添え字）
    let mut by_key: HashMap<Key, Vec<usize>> = HashMap::new();
    let mut by_page: HashMap<Key, Vec<usize>> = HashMap::new();
    let mut by_date: HashMap<Date, Vec<usize>> = HashMap::new();
    for (k, l) in lines.iter().enumerate() {
        for &key in &l.keys {
            by_key.entry(key).or_default().push(k);
        }
        by_page.entry(page_key(&l.page.rel)).or_default().push(k);
        if let Some(d) = l.date {
            by_date.entry(d).or_default().push(k);
        }
    }

    // 印の行ごとに、同じ出典の行を集める
    let pools: Vec<Vec<usize>> = marks
        .iter()
        .zip(&mark_keys)
        .map(|(m, keys)| {
            // 変更先（連鎖でたどったページ）は出典に数えない
            let chain_pages: HashSet<Key> = m.chain.iter().map(|s| page_key(&s.rel)).collect();
            let latest: Vec<(&str, usize)> = m
                .chain
                .iter()
                .filter_map(|s| s.line.map(|l| (s.rel.as_ref(), l.line)))
                .collect();
            let own = page_key(m.rel);
            let mut pool: HashSet<usize> = HashSet::new();
            for key in keys.iter().chain(std::iter::once(&own)) {
                if chain_pages.contains(key) {
                    continue;
                }
                // その出典を引いている行と、その出典のページの行（会議の記録など）
                for v in [by_key.get(key), by_page.get(key)].into_iter().flatten() {
                    pool.extend(v.iter().copied());
                }
            }
            // 印の行と同じ日付の行（同じ日の出来事。会議の記録の行は脚注を持たないことが多い）
            if let Some(v) = m.date.and_then(|d| by_date.get(&d)) {
                pool.extend(v.iter().copied());
            }
            let mut pool: Vec<usize> = pool
                .into_iter()
                .filter(|&k| {
                    let l = &lines[k];
                    if latest.contains(&(l.page.rel.as_str(), l.line)) {
                        return false;
                    }
                    // 日付: 変更先の日付より前（読めなければ印の行の日付以前）。日付のない行は絞らない
                    match (l.date, m.changed, m.date) {
                        (Some(d), Some(c), _) => d < c,
                        (Some(d), None, Some(md)) => d <= md,
                        _ => true,
                    }
                })
                .collect();
            pool.sort_unstable();
            pool
        })
        .collect();

    // 2-gram は、どれかの印の行の候補になった行だけ作る
    let mut need: Vec<usize> = pools.iter().flatten().copied().collect();
    need.sort_unstable();
    need.dedup();
    let gram_of: HashMap<usize, Vec<u64>> = need
        .par_iter()
        .map(|&k| {
            let l = &lines[k];
            (k, line_grams(l.page, l.i, l.text))
        })
        .collect();

    // 点を付け、行ごとにいちばん似ている印の行を残す
    let scored: Vec<Vec<(usize, f64)>> = marks
        .par_iter()
        .zip(&pools)
        .map(|(m, pool)| {
            let origin = timeline::grams(&strip_links(m.text));
            pool.iter()
                .filter_map(|k| {
                    let s = timeline::dice(&origin, &gram_of[k]);
                    (s >= min_score).then_some((*k, s))
                })
                .collect()
        })
        .collect();
    let mut best: HashMap<usize, (f64, usize)> = HashMap::new();
    for (mi, v) in scored.iter().enumerate() {
        for &(k, s) in v {
            let e = best.entry(k).or_insert((s, mi));
            if s > e.0 {
                *e = (s, mi);
            }
        }
    }

    let mut candidates: Vec<Candidate<'a>> = best
        .into_iter()
        .map(|(k, (score, mark))| {
            let l = &lines[k];
            Candidate {
                rel: l.page.rel.as_str(),
                line: l.line,
                date: l.date,
                kind: timeline::kind_of(tl, l.text),
                text: l.text,
                score,
                mark,
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.kind
            .is_some()
            .cmp(&a.kind.is_some())
            .then(b.score.total_cmp(&a.score))
            .then(a.rel.cmp(b.rel))
            .then(a.line.cmp(&b.line))
    });
    Ok(DriftResult {
        marks,
        candidates,
        searched,
        excluded,
        min_score,
    })
}

/// リンク `[表示](行き先)` を丸ごと除く。脚注の参照 `[^id]` は残す（[`timeline::grams`] が除く）。
fn strip_links(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains("](") {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        let after_open = &rest[open + 1..];
        let link = after_open.find("](").and_then(|close| {
            // `[` と `](` の間に別の `[` がなければリンクとみなす
            if after_open[..close].contains('[') {
                return None;
            }
            let after = &after_open[close + 2..];
            after.find(')').map(|end| close + 2 + end + 1)
        });
        match link {
            Some(consumed) => {
                out.push_str(&rest[..open]);
                rest = &after_open[consumed..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after_open;
            }
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_links_and_reads_footnote_refs() {
        assert_eq!(
            strip_links("据え置き（→ [3/16 の結論](/m/0316.md)）[^m1] と [x] の後"),
            "据え置き（→ ）[^m1] と [x] の後"
        );
        assert!(matches!(
            strip_links("リンクなし[^a]"),
            std::borrow::Cow::Borrowed(_)
        ));
        let ids: Vec<&str> = footnote_refs("a[^m0703] b[^d1]c").collect();
        assert_eq!(ids, vec!["m0703", "d1"]);
    }

    #[test]
    fn grams_from_index_match_folded_text() {
        // リンクのない行は、検索用の正規化済みの本文から作っても同じ 2-gram になる
        let b = crate::textindex::TextIndex::build("Ｗｉｄｇｅｔ の価格[^m1] は据え置き\n");
        let (s, e) = b.folded_line_range(0);
        assert_eq!(
            timeline::grams_folded(&b.folded()[s..e]),
            timeline::grams("Ｗｉｄｇｅｔ の価格[^m1] は据え置き")
        );
    }
}

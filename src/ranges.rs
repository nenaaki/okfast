//! 「読む範囲」を返す検索（`okfast search`）。
//!
//! 行単位の検索（[`crate::search`]）の結果を、見出しで区切った節にまとめ、BM25 で順位を付ける。
//!
//! - 結果の 1 件は節（[`crate::sections`]）。節が `max_lines` より長いときは、当たった行の前後 `window` 行を
//!   切り出す（重なる・隣り合う切り出しはつなぐ）
//! - 行の点は BM25。行を 1 つの文書とし、語ごとの idf（ありふれた語は軽い）と行の長さで決める。tf は既定では
//!   行の中の出現回数（`tf = "count"`。効きは `k1` で頭打ち、行の長さは `b` で補正）、`"binary"` なら 0/1。
//!   脚注の定義の行（`skip_footnotes`）とリンクの行き先は当たりに数えない
//! - 主題のページ（`topic_keys` の値か辞書の boost に語が当たったページ）は、当たった語の重さの割合 `share` を
//!   取り（重さは既定では行の idf、`topic_idf = "pages"` なら `topic_keys` の値に語が入るページの数の idf）、行の点に `1 + share` を掛ける（全語に当たるページほど強く、1 語だけなら少し上がる）
//! - 範囲の点は、既定（`decay`）では当たった行の点を高い順に並べて 1・1/2・1/4… を掛けて足す。`max` では
//!   語ごとに範囲の中で最も高い行の点を取って足す
//! - 順位は点の高い順（同点なら日付の新しい順）
//! - 上位 `top` 件（1 ページ `per_page` 件まで）のあとに、日付の新しい範囲を `recent` 件足す。候補は上位の次の
//!   `pool` 範囲（関連度のごく低い予定・出典の範囲を選ばないため）
//! - 必ず読む範囲（`share` の高い主題のページの、見出しが設定の語に当たる節と、決まったページの上位）を
//!   先頭に出す

use crate::aliases::Dictionary;
use crate::bundle::{Bundle, Page};
use crate::config::{SearchConfig, SectionScore, TermFrequency, TopicIdf};
use crate::dates::{self, Date};
use crate::dedupe;
use crate::error::Result;
use crate::families::Families;
use crate::markdown::{PathTarget, resolve_path};
use crate::normalize::fold;
use crate::search::{self, FileHits, LineHit, Options, Query};
use crate::sections::heading_of;
use crate::selector::{compile_glob, compile_globset};
use crate::status::Status;
use rayon::prelude::*;
use std::collections::HashMap;

/// 検索の指定。
#[derive(Debug, Clone, Default)]
pub struct RangeOptions<'o> {
    /// 除外を無視してすべてのページを検索する。
    pub include_all: bool,
    /// 短い略語の最大文字数。
    pub short_max: usize,
    /// 関連度の上位から出す範囲の数（0 は無制限）。
    pub top: usize,
    /// 1 ページから出す範囲の数（0 は無制限）。
    pub per_page: usize,
    /// 足す新しい記録の数。
    pub recent: usize,
    /// この日付より前の範囲（と日付の分からない範囲）を出さない。必ず読む範囲には効かない。
    pub since: Option<Date>,
    /// 関連度ではなく日付の新しい順に並べる（新しい記録は足さない）。
    pub sort_date: bool,
    /// 空でなければ、この glob に当たるページだけを検索する（`exclude` に当たるページも含める）。
    pub paths: &'o [String],
}

/// 範囲の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 必ず読む範囲。
    Must,
    /// 関連度（`sort_date` なら日付）の上位。
    Top,
    /// 足した新しい記録。
    Recent,
}

/// 範囲の中の当たった行。
#[derive(Debug, Clone)]
pub struct RangeHit<'a> {
    /// ファイル上の行番号（1 始まり）。
    pub line: usize,
    /// 行の内容。
    pub text: &'a str,
    /// 当たった語（ビット i が語 i）。
    pub terms: u64,
    /// BM25 の点。
    pub score: f64,
    /// 行の日付。
    pub date: Option<Date>,
}

/// 読む範囲。
#[derive(Debug, Clone)]
pub struct Range<'a> {
    /// ページの相対パス。
    pub rel: &'a str,
    /// ページ。
    pub page: &'a Page,
    /// 最初の行（ファイル上、1 始まり）。
    pub from: usize,
    /// 最後の行（ファイル上、この行を含む）。
    pub to: usize,
    /// 節の見出し（最初の見出しより前なら `None`）。
    pub heading: Option<&'a str>,
    /// 節全体の（最初の行, 最後の行）（ファイル上）。
    pub section: (usize, usize),
    /// 節の一部だけを切り出したか。
    pub partial: bool,
    /// 当たった行（行の順）。
    pub hits: Vec<RangeHit<'a>>,
    /// 当たった語（ビット i が語 i）。
    pub terms: u64,
    /// 点。
    pub score: f64,
    /// 日付（範囲の行の日付のうち最も新しいもの）。
    pub date: Option<Date>,
    /// 主題のページ（辞書の boost）の範囲か。
    pub boosted: bool,
    /// ページの主題の度合い（`topic_keys` の値と辞書の boost に当たった語の重さの割合。0〜1。重さは `topic_idf`）。
    pub topic: f64,
    /// 種類。
    pub kind: Kind,
    /// 未解決のページ（`[search.must_read] open_issues`）として必ず読む範囲なら、効く先の主題のページ。
    pub open_issue: Option<&'a str>,
    /// 置き換えた前のページ（`[search.status] back_ranges`）として必ず読む範囲なら、置き換えた先のページ。
    pub back_of: Option<&'a str>,
    /// この範囲にまとめた同じ文の範囲と、置き換えた作られたページの行（相対パス, 最初の行, 最後の行）。
    pub also: Vec<(&'a str, usize, usize)>,
}

impl<'a> Range<'a> {
    /// 節の見出しの階層（いちばん上の祖先から節の見出しまで。最初の見出しより前なら空）。
    pub fn headings(&self) -> Vec<&'a str> {
        let o = self.page.outline();
        let first = self.page.body_line();
        let Some(h) = o
            .section_of(self.section.0 - first)
            .and_then(|i| o.sections[i].heading)
        else {
            return Vec::new();
        };
        let mut v: Vec<&'a str> = o.ancestors(h).map(|x| x.text.as_str()).collect();
        v.reverse();
        v
    }

    /// 範囲の行（ファイル上の行番号, 内容）。節の一部（`partial`）なら、その部分だけ。
    pub fn body(&self) -> impl Iterator<Item = (usize, &'a str)> + use<'a> {
        let page: &'a Page = self.page;
        let ix = page.text_index();
        let body = page.body();
        let first = page.body_line();
        let end = (self.to + 1 - first).min(ix.lines());
        (self.from - first..end).map(move |i| (first + i, ix.line(body, i)))
    }

    /// 範囲の行の数。
    pub fn lines(&self) -> usize {
        self.to + 1 - self.from
    }

    fn overlaps(&self, o: &Range<'_>) -> bool {
        self.rel == o.rel && self.from <= o.to && o.from <= self.to
    }
}

/// 検索の結果。
#[derive(Debug, Clone)]
pub struct RangeResult<'a> {
    /// 出す範囲（必ず読む範囲 → 上位 → 新しい記録の順）。
    pub ranges: Vec<Range<'a>>,
    /// 出さなかった範囲（順位順）。
    pub rest: Vec<Range<'a>>,
    /// 当たった行の数（`min_chars` で除いたあと）。
    pub total_lines: usize,
    /// 当たったページの数。
    pub total_pages: usize,
    /// 語ごとの当たった行の数。
    pub lines_per_term: Vec<usize>,
    /// 主題のページ（当たったもの）。
    pub boosted: Vec<&'a str>,
    /// 主題のページ（主題の度合いが 0 より大きい当たったページ）。度合いの高い順（家族に付随するページは
    /// 代表のページのすぐ下）。
    pub topics: Vec<Topic<'a>>,
    /// 検索したページ数。
    pub searched: usize,
    /// 除外したページ数。
    pub excluded: usize,
    /// 日付の取り出し元が設定されているか。
    pub dated: bool,
}

impl RangeResult<'_> {
    /// 候補の範囲の数（必ず読む範囲を除く）。
    pub fn total_ranges(&self) -> usize {
        self.ranges.iter().filter(|x| x.kind != Kind::Must).count() + self.rest.len()
    }
}

/// 主題のページ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Topic<'a> {
    /// ページの相対パス。
    pub rel: &'a str,
    /// 主題の度合い（0〜1）。家族の代表のページは家族の最大値。
    pub share: f64,
    /// 家族（`[families]`）に入っていれば代表のページの相対パス（代表のページ自身ならそのページ）。
    pub family: Option<&'a str>,
}

/// 1 ページの点を付けた当たり。
struct PageHits<'a> {
    rel: &'a str,
    page: &'a Page,
    boosted: bool,
    /// 主題の度合い（0〜1）。
    share: f64,
    hits: Vec<RangeHit<'a>>,
    /// 語ごとの点（hits と同じ順。語 i の点は `per_term[k][i]`、当たっていなければ 0）。
    per_term: Vec<Vec<f64>>,
    /// 本文の各行の日付（日付の取り出し元がなければ `None`）。
    dates: Option<dates::LineDates>,
    excluded: bool,
}

/// バンドルを検索して、読む範囲を返す。
pub fn search_ranges<'a>(
    bundle: &'a Bundle,
    dict: &Dictionary,
    q: &Query,
    cfg: &SearchConfig,
    fam: &Families<'a>,
    opt: &RangeOptions<'_>,
) -> Result<RangeResult<'a>> {
    let exclude = compile_globset(&cfg.exclude)?;
    let paths = compile_globset(opt.paths)?;
    let scoped = !opt.paths.is_empty();
    let is_excluded = |rel: &str| {
        if scoped {
            !paths.is_match(rel)
        } else {
            !opt.include_all && exclude.is_match(rel)
        }
    };
    // 決まったページは exclude に当たっても見るので、そのときは全部を検索して自分で除く
    let need_all = !scoped && !opt.include_all && !cfg.must_read.pages.is_empty();
    let r = search::search(
        bundle,
        dict,
        q,
        &Options {
            exclude: if need_all { &[] } else { &cfg.exclude },
            include_all: opt.include_all,
            short_max: opt.short_max,
            paths: opt.paths,
            topic_keys: &cfg.topic_keys,
            skip_footnotes: cfg.sections.skip_footnotes,
            skip_link_targets: true,
            count_terms: cfg.sections.tf == TermFrequency::Count,
            topic_masks: cfg.topic_idf == TopicIdf::Pages,
        },
    )?;
    let (searched, excluded) = if need_all {
        let ex = bundle.pages.iter().filter(|p| is_excluded(&p.rel)).count();
        (bundle.pages.len() - ex, ex)
    } else {
        (r.searched, r.excluded)
    };

    // BM25 の材料: 検索したページの行の数と、正規化した行の長さの平均
    let (mut n_lines, mut n_bytes) = (0usize, 0usize);
    for p in bundle.pages.iter().filter(|p| !is_excluded(&p.rel)) {
        let ix = p.text_index();
        n_lines += ix.lines();
        n_bytes += ix.folded().len() - ix.lines();
    }
    let avgdl = if n_lines == 0 {
        1.0
    } else {
        (n_bytes as f64 / n_lines as f64).max(1.0)
    };

    let n_terms = q.terms.len();
    let min_chars = cfg.sections.min_chars;
    let keep = |h: &LineHit<'_>| {
        min_chars == 0 || h.text.trim().chars().count() >= min_chars || heading_of(h.text).is_some()
    };
    let mut df = vec![0usize; n_terms];
    // （FileHits の hits の添え字, 行）
    type Kept<'a, 'b> = Vec<(usize, &'b LineHit<'a>)>;
    let mut kept: Vec<(&FileHits<'a>, Kept<'a, '_>, bool)> = Vec::new();
    for f in &r.files {
        let hs: Kept<'a, '_> = f.hits.iter().enumerate().filter(|(_, h)| keep(h)).collect();
        if hs.is_empty() {
            continue;
        }
        let ex = is_excluded(f.rel);
        if !ex {
            for (_, h) in &hs {
                for (i, c) in df.iter_mut().enumerate() {
                    if h.terms & (1 << i) != 0 {
                        *c += 1;
                    }
                }
            }
        }
        kept.push((f, hs, ex));
    }
    let n = n_lines as f64;
    let idf: Vec<f64> = df
        .iter()
        .map(|&d| {
            let d = d as f64;
            (1.0 + (n - d + 0.5) / (d + 0.5)).ln()
        })
        .collect();
    // 主題の度合いの語の重さ: 既定は行の idf。`pages` なら、topic_keys の値に語が入るページ（辞書の boost で
    // 指されたページを含む）の数の idf（N は検索したページの数）
    let topic_idf: std::borrow::Cow<'_, [f64]> = match cfg.topic_idf {
        TopicIdf::Lines => std::borrow::Cow::Borrowed(&idf),
        TopicIdf::Pages => {
            let mut d = vec![0usize; n_terms];
            for (rel, mask) in &r.topic_masks {
                if is_excluded(rel) {
                    continue;
                }
                for (t, c) in d.iter_mut().enumerate() {
                    if mask & (1 << t) != 0 {
                        *c += 1;
                    }
                }
            }
            let n = searched as f64;
            d.iter()
                .map(|&d| {
                    let d = d as f64;
                    (1.0 + (n - d + 0.5) / (d + 0.5)).ln()
                })
                .collect::<Vec<_>>()
                .into()
        }
    };
    let idf_sum: f64 = topic_idf.iter().sum();
    // 家族の代表のページ（代表のページが検索の対象から外れていれば、付随するページは独り立ち）
    let rep_of = |rel: &str| -> Option<&'a str> {
        fam.rep_of(rel)
            .filter(|r| !is_excluded(r) && bundle.page(r).is_some())
    };
    // 辞書の boost で指されたページか（家族の代表のページが指されたら、付随するページも）
    let boosted_by = |boost: &[String], rel: &str| {
        boost
            .iter()
            .any(|b| b == rel || rep_of(rel).is_some_and(|r| r == b))
    };
    // 主題の度合い: topic_keys の値か辞書の boost に当たった語の重さの割合
    let share_of = |f: &FileHits<'a>| -> f64 {
        if idf_sum <= 0.0 {
            return 0.0;
        }
        let got: f64 = (0..n_terms)
            .filter(|&t| {
                f.topic_terms & (1 << t) != 0 || boosted_by(&q.terms[t].expansion.boost, f.rel)
            })
            .fold(0.0, |acc, t| acc + topic_idf[t]);
        got / idf_sum
    };
    // status が deprecated か一覧にない値のページ（OKF 0.3 §5.4）の点と主題の度合いに掛ける倍率
    let demote = cfg.status.demote;
    let factor_of = |page: &Page| -> f64 {
        if demote < 1.0 && Status::of(page).is_not_current() {
            demote
        } else {
            1.0
        }
    };
    let shares: Vec<f64> = kept
        .iter()
        .map(|(f, _, _)| share_of(f) * factor_of(f.page))
        .collect();
    // 家族の主題の度合い（家族の最大値）と当たった行の数（家族の合計）。代表のページの rel ごと
    let mut family: HashMap<&'a str, (f64, usize)> = HashMap::new();
    if !fam.is_empty() {
        for ((f, hs, ex), &s) in kept.iter().zip(&shares) {
            if *ex {
                continue;
            }
            let key = rep_of(f.rel).unwrap_or(f.rel);
            let e = family.entry(key).or_default();
            e.0 = e.0.max(s);
            e.1 += hs.len();
        }
    }
    let family_share = |rel: &str, own: f64| -> f64 {
        if rep_of(rel).is_some() {
            return own;
        }
        family.get(rel).map_or(own, |e| e.0.max(own))
    };

    let (k1, b) = (cfg.sections.k1, cfg.sections.b);

    let sources = cfg.recent.sources();
    let pages: Vec<PageHits<'a>> = kept
        .into_par_iter()
        .zip(shares)
        .map(|((f, hs, ex), own)| {
            let page = f.page;
            let ix = page.text_index();
            let first = page.body_line();
            let share = if ex { own } else { family_share(f.rel, own) };
            let mult = (1.0 + share) * factor_of(page);
            let line_dates = (!sources.is_empty())
                .then(|| dates::cached_line_dates(page, &sources, &cfg.recent.table_columns));
            let mut per_term = Vec::with_capacity(hs.len());
            let hits = hs
                .iter()
                .map(|&(k, h)| {
                    let i = h.line - first;
                    let (s, e) = ix.folded_line_range(i);
                    let dl = (e - s) as f64;
                    let len = k1 * (1.0 - b + b * dl / avgdl);
                    let scores: Vec<f64> = (0..n_terms)
                        .map(|t| {
                            if h.terms & (1 << t) == 0 {
                                return 0.0;
                            }
                            // 当たった語は少なくとも 1 回（数え方の違いで 0 になっても）
                            let tf =
                                f.tf.get(k * n_terms + t)
                                    .map_or(1.0, |&c| f64::from(c.max(1)));
                            idf[t] * tf * (k1 + 1.0) / (tf + len) * mult
                        })
                        .collect();
                    let score = scores.iter().sum();
                    per_term.push(scores);
                    RangeHit {
                        line: h.line,
                        text: h.text,
                        terms: h.terms,
                        score,
                        date: line_dates.as_ref().and_then(|d| d[i]),
                    }
                })
                .collect();
            PageHits {
                rel: f.rel,
                page,
                boosted: f.boosted
                    || q.terms
                        .iter()
                        .any(|t| boosted_by(&t.expansion.boost, f.rel)),
                share,
                hits,
                per_term,
                dates: line_dates,
                excluded: ex,
            }
        })
        .collect();

    let mut lines_per_term = vec![0usize; n_terms];
    for p in pages.iter().filter(|p| !p.excluded) {
        for h in &p.hits {
            for (i, c) in lines_per_term.iter_mut().enumerate() {
                if h.terms & (1 << i) != 0 {
                    *c += 1;
                }
            }
        }
    }

    let score_mode = cfg.sections.score;
    // 必ず読む範囲
    let mut must: Vec<Range<'a>> = Vec::new();
    let words: Vec<String> = cfg
        .must_read
        .headings
        .iter()
        .map(|w| fold(w))
        .filter(|w| !w.is_empty())
        .collect();
    // 当たりのない代表のページ（付随するページだけが当たった家族）
    let stubs: Vec<PageHits<'a>> = {
        let mut v: Vec<(&'a str, f64)> = family
            .iter()
            .filter(|&(rel, e)| e.0 > 0.0 && !pages.iter().any(|p| p.rel == *rel))
            .map(|(&rel, e)| (rel, e.0))
            .collect();
        v.sort_by(|a, b| a.0.cmp(b.0));
        v.into_iter()
            .filter_map(|(rel, share)| {
                let page = bundle.page(rel)?;
                Some(PageHits {
                    rel: page.rel.as_str(),
                    page,
                    boosted: false,
                    share,
                    hits: Vec::new(),
                    per_term: Vec::new(),
                    dates: None,
                    excluded: false,
                })
            })
            .collect()
    };
    // 主題のページの並び: 家族の度合い → 家族の当たった行の数 → 代表のページ → 付随するページ（代表の下）
    let family_key = |p: &PageHits<'a>| -> (&'a str, f64, usize) {
        let key = rep_of(p.rel).unwrap_or(p.rel);
        let (s, n) = family.get(key).copied().unwrap_or((p.share, p.hits.len()));
        (key, s, n)
    };
    let mut topics: Vec<&PageHits<'a>> = pages
        .iter()
        .chain(&stubs)
        .filter(|p| !p.excluded && p.share > 0.0)
        .collect();
    topics.sort_by(|a, b| {
        let (ka, sa, na) = family_key(a);
        let (kb, sb, nb) = family_key(b);
        sb.total_cmp(&sa)
            .then(nb.cmp(&na))
            .then(ka.cmp(kb))
            .then((a.rel != ka).cmp(&(b.rel != kb)))
            .then(b.share.total_cmp(&a.share))
            .then(b.hits.len().cmp(&a.hits.len()))
            .then(a.rel.cmp(b.rel))
    });
    // 未解決のページ（type・状態が宣言に合うもの）と、効く先のページ
    let issues: Vec<(&'a Page, Vec<String>)> = match &cfg.must_read.open_issues {
        Some(oi) if cfg.must_read.topics > 0 => {
            let want = oi
                .unresolved
                .as_ref()
                .map(|kv| (kv.key.as_str(), kv.value_string()));
            bundle
                .pages
                .iter()
                .map(|p| &**p)
                .filter(|p| !(scoped && is_excluded(&p.rel)))
                .filter(|p| p.frontmatter().okf_type().as_deref() == Some(oi.okf_type.as_str()))
                .filter(|p| {
                    want.as_ref().is_none_or(|(k, v)| {
                        p.frontmatter().string(k).as_deref() == Some(v.as_str())
                    })
                })
                .filter_map(|p| {
                    let to: Vec<String> = p
                        .frontmatter()
                        .strings(&oi.link_key)
                        .iter()
                        .filter_map(|v| match resolve_path(&p.rel, v) {
                            Some(PathTarget::Bundle(t)) => Some(t),
                            _ => None,
                        })
                        .collect();
                    (!to.is_empty()).then_some((p, to))
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let issue_stubs: Vec<PageHits<'a>> = issues
        .iter()
        .filter(|(p, _)| !pages.iter().any(|x| x.rel == p.rel))
        .map(|(page, _)| PageHits {
            rel: page.rel.as_str(),
            page,
            boosted: false,
            share: 0.0,
            hits: Vec::new(),
            per_term: Vec::new(),
            dates: None,
            excluded: false,
        })
        .collect();
    if (!words.is_empty() || !issues.is_empty()) && cfg.must_read.topics > 0 {
        // 付随するページは枠を使わない
        let reps = topics.iter().filter(|p| rep_of(p.rel).is_none());
        for p in reps.take(cfg.must_read.topics) {
            let o = p.page.outline();
            for s in &o.sections {
                let Some(h) = s.heading else { continue };
                let text = fold(&o.headings[h].text);
                if !words.iter().any(|w| text.contains(w.as_str())) {
                    continue;
                }
                let max = cfg.must_read.max_lines.max(1);
                let end = s.end.min(s.start + max - 1);
                let mut rg = make_range(p, s.start, end, s, n_terms, score_mode);
                rg.partial = end < s.end;
                rg.kind = Kind::Must;
                push_unique(&mut must, rg);
            }
            // 未解決のページのうち、このページ（か家族のページ）に効くもの。ページ全体を max_lines 行まで
            for (ip, _) in issues.iter().filter(|(_, to)| {
                to.iter()
                    .any(|t| t == p.rel || rep_of(t).is_some_and(|r| r == p.rel))
            }) {
                let Some(ih) = pages.iter().chain(&issue_stubs).find(|x| x.rel == ip.rel) else {
                    continue;
                };
                let o = ip.outline();
                let (Some(first), Some(last)) = (o.sections.first(), o.sections.last()) else {
                    continue;
                };
                let whole = crate::sections::Section {
                    start: first.start,
                    end: last.end,
                    heading: first.heading,
                };
                let max = cfg.must_read.max_lines.max(1);
                let end = whole.end.min(whole.start + max - 1);
                let mut rg = make_range(ih, whole.start, end, &whole, n_terms, score_mode);
                rg.partial = end < whole.end;
                rg.kind = Kind::Must;
                rg.open_issue = Some(p.rel);
                push_unique(&mut must, rg);
            }
        }
    }
    let ranges_of = |p: &PageHits<'a>| -> Vec<Range<'a>> {
        page_ranges(
            p,
            cfg.sections.max_lines,
            cfg.sections.window,
            n_terms,
            score_mode,
        )
    };
    for mp in &cfg.must_read.pages {
        let g = compile_glob(&mp.path)?.compile_matcher();
        let mut found: Vec<Range<'a>> = pages
            .iter()
            .filter(|p| g.is_match(p.rel) && !(scoped && p.excluded))
            .flat_map(|p| match mp.window {
                // 節の長さによらず、当たった行の前後だけを切り出す
                Some(w) => page_ranges(p, 0, w, n_terms, score_mode),
                None => ranges_of(p),
            })
            .collect();
        found.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.from.cmp(&b.from)));
        for mut rg in found.into_iter().take(mp.top) {
            rg.kind = Kind::Must;
            push_unique(&mut must, rg);
        }
    }

    // 作られたページ（[search.derived]）: 表の行の、link_column のセルの最初のリンク先（元のページ）
    let derived: Vec<(globset::GlobMatcher, usize)> = cfg
        .derived
        .pages
        .iter()
        .map(|d| Ok((compile_glob(&d.path)?.compile_matcher(), d.link_column)))
        .collect::<Result<_>>()?;
    let derived_col =
        |rel: &str| -> Option<usize> { derived.iter().find(|(g, _)| g.is_match(rel)).map(|x| x.1) };
    let source_of = |rel: &str, text: &str, col: usize| -> Option<&'a Page> {
        let t = text.trim();
        if !t.starts_with('|') {
            return None;
        }
        let cells = crate::markdown::split_row(t);
        let target = crate::markdown::link_targets(cells.get(col - 1)?, rel)
            .into_iter()
            .next()?;
        let page = bundle.page(&target)?;
        (page.rel != rel && !is_excluded(&page.rel)).then_some(page)
    };
    // 元のページで当たりのないもの（冒頭を範囲にする）
    let derived_stubs: Vec<PageHits<'a>> = {
        let mut v: Vec<&'a Page> = Vec::new();
        for p in pages.iter().filter(|p| !p.excluded) {
            let Some(col) = derived_col(p.rel) else {
                continue;
            };
            for h in &p.hits {
                if let Some(src) = source_of(p.rel, h.text, col) {
                    if !pages.iter().any(|x| x.rel == src.rel)
                        && !v.iter().any(|x| x.rel == src.rel)
                    {
                        v.push(src);
                    }
                }
            }
        }
        v.into_iter()
            .map(|page| PageHits {
                rel: page.rel.as_str(),
                page,
                boosted: false,
                share: 0.0,
                hits: Vec::new(),
                per_term: Vec::new(),
                dates: None,
                excluded: false,
            })
            .collect()
    };

    // 候補
    let mut cands: Vec<Range<'a>> = Vec::new();
    let mut replaced: Vec<(&'a Page, Range<'a>)> = Vec::new();
    for p in pages.iter().filter(|p| !p.excluded) {
        let Some(col) = derived_col(p.rel) else {
            cands.extend(ranges_of(p));
            continue;
        };
        // 作られたページは行ごとに。元のページへのリンクがある行は、元のページの範囲に置き換える
        for rg in page_ranges(p, 0, 0, n_terms, score_mode) {
            // 必ず読む範囲に出した行は、置き換えに使わない
            if must.iter().any(|m| m.overlaps(&rg)) {
                continue;
            }
            match rg.hits.first().and_then(|h| source_of(p.rel, h.text, col)) {
                Some(src) => replaced.push((src, rg)),
                None => cands.push(rg),
            }
        }
    }
    for (src, row) in replaced {
        // 元のページの範囲が候補にあれば、点のいちばん高いものにまとめる（枠は 1 つ）
        if let Some(best) = cands
            .iter_mut()
            .filter(|c| c.rel == src.rel)
            .max_by(|a, b| a.score.total_cmp(&b.score).then(b.from.cmp(&a.from)))
        {
            best.score = best.score.max(row.score);
            best.date = best.date.or(row.date);
            best.also.push((row.rel, row.from, row.to));
            continue;
        }
        // なければ、元のページの冒頭を範囲にする
        let Some(sp) = pages
            .iter()
            .chain(&derived_stubs)
            .find(|x| x.rel == src.rel)
        else {
            cands.push(row);
            continue;
        };
        let Some(mut rg) = head_range(sp, cfg.sections.max_lines, n_terms, score_mode) else {
            cands.push(row);
            continue;
        };
        rg.score = row.score;
        rg.date = rg.date.or(row.date);
        rg.also.push((row.rel, row.from, row.to));
        cands.push(rg);
    }
    cands.retain(|c| !must.iter().any(|m| m.overlaps(c)));
    let total_ranges_pages = pages.iter().filter(|p| !p.excluded).count();
    if let Some(since) = opt.since {
        cands.retain(|c| c.date.is_some_and(|d| d >= since));
    }
    if opt.sort_date {
        cands.sort_by(|a, b| {
            b.date
                .cmp(&a.date)
                .then(b.score.total_cmp(&a.score))
                .then(a.rel.cmp(b.rel))
                .then(a.from.cmp(&b.from))
        });
    } else {
        cands.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(b.date.cmp(&a.date))
                .then(a.rel.cmp(b.rel))
                .then(a.from.cmp(&b.from))
        });
    }

    let limit = |n: usize| if n == 0 { usize::MAX } else { n };
    let (top, per_page) = (limit(opt.top), limit(opt.per_page));
    let mut chosen = vec![false; cands.len()];
    // 同じ文の範囲（merge_same）: まとめた先（必ず読む範囲か候補の添え字）
    #[derive(Clone, Copy)]
    enum Into {
        Must(usize),
        Cand(usize),
    }
    let merge_same = cfg.sections.merge_same;
    let mut merged: Vec<Option<Into>> = vec![None; cands.len()];
    let must_texts: Vec<String> = if merge_same {
        must.iter()
            .map(|m| dedupe::text(m.body().map(|x| x.1)))
            .collect()
    } else {
        Vec::new()
    };
    let mut cand_texts: Vec<(usize, String)> = Vec::new();
    let covering = |c: &Range<'a>, cand_texts: &[(usize, String)]| -> Option<Into> {
        let u = dedupe::units(c.hits.iter().map(|h| h.text));
        if u.is_empty() {
            return None;
        }
        if let Some(k) = must_texts.iter().position(|t| dedupe::covered(&u, t)) {
            return Some(Into::Must(k));
        }
        cand_texts
            .iter()
            .find(|(_, t)| dedupe::covered(&u, t))
            .map(|(k, _)| Into::Cand(*k))
    };
    let mut per: HashMap<&str, usize> = HashMap::new();
    let mut n_top = 0;
    for (i, c) in cands.iter().enumerate() {
        if n_top >= top {
            break;
        }
        if merge_same {
            if let Some(t) = covering(c, &cand_texts) {
                merged[i] = Some(t);
                continue;
            }
        }
        let k = per.entry(c.rel).or_default();
        if *k >= per_page {
            continue;
        }
        *k += 1;
        chosen[i] = true;
        n_top += 1;
        if merge_same {
            cand_texts.push((i, dedupe::text(c.body().map(|x| x.1))));
        }
    }
    let mut recent_idx: Vec<usize> = Vec::new();
    if !opt.sort_date && opt.recent > 0 {
        // 候補は、上位に入らなかった範囲の先頭から pool 個（0 はすべて）
        let pool = if cfg.recent.pool == 0 {
            usize::MAX
        } else {
            cfg.recent.pool
        };
        let mut idx: Vec<usize> = (0..cands.len())
            .filter(|&i| !chosen[i] && merged[i].is_none())
            .take(pool)
            .filter(|&i| cands[i].date.is_some())
            .collect();
        idx.sort_by(|&a, &b| {
            cands[b]
                .date
                .cmp(&cands[a].date)
                .then(cands[b].score.total_cmp(&cands[a].score))
                .then(a.cmp(&b))
        });
        let mut per: HashMap<&str, usize> = HashMap::new();
        for i in idx {
            if recent_idx.len() >= opt.recent {
                break;
            }
            if merge_same {
                if let Some(t) = covering(&cands[i], &cand_texts) {
                    merged[i] = Some(t);
                    continue;
                }
            }
            let k = per.entry(cands[i].rel).or_default();
            if *k >= per_page {
                continue;
            }
            *k += 1;
            recent_idx.push(i);
            if merge_same {
                cand_texts.push((i, dedupe::text(cands[i].body().map(|x| x.1))));
            }
        }
    }

    // まとめた範囲を、まとめた先の also に添える
    for (i, t) in merged.iter().enumerate() {
        let Some(t) = t else { continue };
        let c = &cands[i];
        let mut also = vec![(c.rel, c.from, c.to)];
        also.extend(c.also.iter().copied());
        match *t {
            Into::Must(k) => must[k].also.extend(also),
            Into::Cand(k) => {
                let (lo, hi) = if k < i { (k, i) } else { (i, k) };
                let (a, b) = cands.split_at_mut(hi);
                let target = if k < i { &mut a[lo] } else { &mut b[0] };
                target.also.extend(also);
            }
        }
    }
    let mut ranges = must;
    let mut rest = Vec::new();
    let mut recent: Vec<Option<Range<'a>>> = vec![None; recent_idx.len()];
    for (i, mut c) in cands.into_iter().enumerate() {
        if merged[i].is_some() {
            continue;
        }
        if chosen[i] {
            c.kind = Kind::Top;
            ranges.push(c);
        } else if let Some(k) = recent_idx.iter().position(|&x| x == i) {
            c.kind = Kind::Recent;
            recent[k] = Some(c);
        } else {
            rest.push(c);
        }
    }
    ranges.extend(recent.into_iter().flatten());

    // 置き換えた前のページ（1 段だけ）を、必ず読む範囲の後ろに足す
    if cfg.status.back_ranges {
        let preds = crate::status::Predecessors::new(bundle, &cfg.status.supersedes_keys);
        let n_must = ranges.iter().take_while(|x| x.kind == Kind::Must).count();
        let mut added: Vec<Range<'a>> = Vec::new();
        let latest: Vec<&'a str> = ranges
            .iter()
            .filter(|x| matches!(x.kind, Kind::Must | Kind::Top) && x.back_of.is_none())
            .map(|x| x.rel)
            .collect();
        for to in latest {
            for &(prev, _) in preds.direct(to) {
                let rel = prev.rel.as_str();
                if is_excluded(rel) || ranges.iter().chain(&added).any(|x| x.rel == rel) {
                    continue;
                }
                // ほかの範囲にそのページの範囲（見出しだけのものを除く）があれば点のいちばん高いもの、
                // なければページの冒頭
                let best = rest
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| {
                        x.rel == rel
                            && x.body()
                                .any(|(_, t)| !t.trim().is_empty() && heading_of(t).is_none())
                    })
                    .max_by(|a, b| {
                        a.1.score
                            .total_cmp(&b.1.score)
                            .then(b.1.from.cmp(&a.1.from))
                    })
                    .map(|(i, _)| i);
                let rg = match best {
                    Some(i) => Some(rest.remove(i)),
                    None => {
                        let stub = PageHits {
                            rel,
                            page: prev,
                            boosted: false,
                            share: 0.0,
                            hits: Vec::new(),
                            per_term: Vec::new(),
                            dates: None,
                            excluded: false,
                        };
                        let p = pages.iter().find(|x| x.rel == rel).unwrap_or(&stub);
                        head_range(p, cfg.must_read.max_lines, n_terms, score_mode)
                    }
                };
                if let Some(mut rg) = rg {
                    rg.kind = Kind::Must;
                    rg.back_of = Some(to);
                    added.push(rg);
                }
            }
        }
        ranges.splice(n_must..n_must, added);
    }

    Ok(RangeResult {
        ranges,
        rest,
        total_lines: pages
            .iter()
            .filter(|p| !p.excluded)
            .map(|p| p.hits.len())
            .sum(),
        total_pages: total_ranges_pages,
        lines_per_term,
        boosted: pages
            .iter()
            .filter(|p| !p.excluded && p.boosted)
            .map(|p| p.rel)
            .collect(),
        topics: topics
            .iter()
            .map(|p| Topic {
                rel: p.rel,
                share: p.share,
                family: rep_of(p.rel).or_else(|| fam.family_of(p.rel).filter(|r| *r == p.rel)),
            })
            .collect(),
        searched,
        excluded,
        dated: !sources.is_empty(),
    })
}

fn push_unique<'a>(v: &mut Vec<Range<'a>>, rg: Range<'a>) {
    if !v.iter().any(|m| m.overlaps(&rg)) {
        v.push(rg);
    }
}

/// ページの当たりを節・切り出しの範囲にまとめる。
///
/// `max_lines` が 0 なら、節の長さによらず切り出す。`window` が 0 なら当たった行だけを範囲にし、隣り合う行も
/// つながない（1 行 1 件の表の行を別々に出す）。
fn page_ranges<'a>(
    p: &PageHits<'a>,
    max_lines: usize,
    window: usize,
    n_terms: usize,
    mode: SectionScore,
) -> Vec<Range<'a>> {
    let page = p.page;
    let o = page.outline();
    let first = page.body_line();
    let mut out = Vec::new();
    let mut k = 0;
    while k < p.hits.len() {
        let line = p.hits[k].line - first;
        let Some(si) = o.section_of(line) else { break };
        let s = &o.sections[si];
        let next = o.sections.get(si + 1).map_or(usize::MAX, |x| x.start);
        let mut j = k;
        while j < p.hits.len() && p.hits[j].line - first < next {
            j += 1;
        }
        if max_lines > 0 && s.len() <= max_lines {
            out.push(make_range(p, s.start, s.end.max(line), s, n_terms, mode));
        } else {
            // 当たった行の前後を切り出し、重なる・隣り合うものはつなぐ
            let mut cur: Option<(usize, usize)> = None;
            for h in &p.hits[k..j] {
                let l = h.line - first;
                let w = (
                    l.saturating_sub(window).max(s.start),
                    (l + window).min(s.end).max(l),
                );
                // 重なる切り出しはつなぐ。前後を含めるときは隣り合うものもつなぐ
                let gap = usize::from(window > 0);
                cur = match cur {
                    Some((a, b)) if w.0 <= b + gap => Some((a, b.max(w.1))),
                    Some((a, b)) => {
                        let mut rg = make_range(p, a, b, s, n_terms, mode);
                        rg.partial = true;
                        out.push(rg);
                        Some(w)
                    }
                    None => Some(w),
                };
            }
            if let Some((a, b)) = cur {
                let mut rg = make_range(p, a, b, s, n_terms, mode);
                rg.partial = true;
                out.push(rg);
            }
        }
        k = j;
    }
    out
}

/// 本文の行 `start..=end`（0 始まり）の範囲を作る。点は範囲の中の当たりから決める。
fn make_range<'a>(
    p: &PageHits<'a>,
    start: usize,
    end: usize,
    s: &crate::sections::Section,
    n_terms: usize,
    mode: SectionScore,
) -> Range<'a> {
    let page = p.page;
    let first = page.body_line();
    let (from, to) = (first + start, first + end);
    let lo = p.hits.partition_point(|h| h.line < from);
    let hi = p.hits.partition_point(|h| h.line <= to);
    let score = match mode {
        SectionScore::Max => {
            let mut best = vec![0.0f64; n_terms];
            for row in &p.per_term[lo..hi] {
                for (b, &v) in best.iter_mut().zip(row) {
                    if v > *b {
                        *b = v;
                    }
                }
            }
            best.iter().sum()
        }
        SectionScore::Decay => {
            let mut sc: Vec<f64> = p.hits[lo..hi].iter().map(|h| h.score).collect();
            sc.sort_by(|a, b| b.total_cmp(a));
            sc.iter()
                .fold((0.0, 1.0), |(acc, w), x| (acc + x * w, w * 0.5))
                .0
        }
    };
    let hits: Vec<RangeHit<'a>> = p.hits[lo..hi].to_vec();
    let o = page.outline();
    Range {
        rel: p.rel,
        page,
        from,
        to,
        heading: s.heading.map(|h| o.headings[h].text.as_str()),
        section: (first + s.start, first + s.end),
        partial: false,
        terms: hits.iter().fold(0, |a, h| a | h.terms),
        date: p
            .dates
            .as_ref()
            .and_then(|d| d[start..=end].iter().flatten().max().copied()),
        score,
        hits,
        boosted: p.boosted,
        topic: p.share,
        kind: Kind::Top,
        open_issue: None,
        back_of: None,
        also: Vec::new(),
    }
}

/// ページの冒頭の範囲（本文の 0 始まりの最初の行, 最後の行）: 最初の節から、見出しだけでない最初の節の
/// 終わりまで（`max_lines` 行まで）。節がなければ `None`。
pub fn head_span(page: &Page, max_lines: usize) -> Option<(usize, usize)> {
    let o = page.outline();
    let s = o.sections.first()?;
    let end = o
        .sections
        .iter()
        .find(|x| x.len() > 1 || x.heading.is_none())
        .map_or(s.end, |x| x.end);
    Some((s.start, end.min(s.start + max_lines.max(1) - 1)))
}

/// ページの冒頭（[`head_span`]）の範囲。
fn head_range<'a>(
    p: &PageHits<'a>,
    max_lines: usize,
    n_terms: usize,
    mode: SectionScore,
) -> Option<Range<'a>> {
    let (start, end) = head_span(p.page, max_lines)?;
    let o = p.page.outline();
    let first = o.sections.first()?;
    let s = crate::sections::Section {
        start,
        end,
        heading: first.heading,
    };
    Some(make_range(p, start, end, &s, n_terms, mode))
}

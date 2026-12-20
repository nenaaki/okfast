//! 日付つきの行の時系列の一覧（`okfast search` の `timeline`）。
//!
//! - `search` が返した範囲（必ず読む範囲・関連度の上位・新しい記録）の行だけから作る。バンドル全体からは
//!   作らない（範囲の外の行を読ませる道具にしない）
//! - 行の日付は `[search.recent] date_sources` と同じ取り方（[`crate::dates::line_dates`]）。推測の日付は
//!   付けない
//! - 行の種類と変更の印は、設定の `[search.timeline]` のパターン（部分一致）で決める。okfast は行の意味を
//!   知らない
//! - 既定（`hits_only`）では、検索語に当たった行と変更の印のある行だけを出す（節を丸ごと返した範囲で、
//!   問いと関係ない日付つきの行が一覧を埋めないように）
//! - 一覧は `max` 行までに切る。切る前に変更のつながり（変更の印の行・その変更先の行・前の行）を組み立て、
//!   つながり用の枠（`chain_rows`）から先に埋める（[`View`]。つながりの行は `hits_only` などに当たらなくても
//!   残す）
//! - 並びは `order`（既定は日付の新しい順。同じ日付ならパス・行の順）
//!
//! 変更の印のある行は、変更先をたどって最新の結論を探す（[`Superseded::chain`]）。
//!
//! - 印の行にページへのリンクがあれば、リンク先のページの中から変更先の行を選ぶ。リンクが複数あれば
//!   後ろのリンクから順に見て、変更先の日付の行が見つかったものを使う（出典の列のリンクを変更先と
//!   取り違えないため）。どのリンク先にも見つからなければ、最後のリンクのページだけを指す
//! - リンクがなければ、印の行と同じページ、返した範囲の日付の取れる行の順に探す
//! - ページの中の行は、変更先の日付の行のうち、印の行と同じ種類の行（印の行に種類がなければ、種類の
//!   付いた行。変更の印のある行も含める）を先に、その中で印の行と中身の似ている行（文字の 2-gram の重なり）を選ぶ（見出し・空行・
//!   表の区切り・脚注の定義は選ばない）。会議の記録のように全行が同じ日付のページでも、同じ論点の行を
//!   選べるようにするため
//! - 変更先の行にも印があれば同じようにたどる。印のない行に着いたら、それが最新。たどれない・輪になる・
//!   `chain_max` 段に達したら止める
//! - たどった先の行は範囲の外でもよい（その 1 行を指すだけで、範囲の外の本文は返さない）

use crate::bundle::{self, Bundle, Page};
use crate::config::{ChainFrom, Limit, Order, SearchConfig, TimelineConfig};
use crate::dates::{self, Date, DateSource};
use crate::markdown::{footnote_def, link_targets};
use crate::ranges::RangeResult;
use crate::sections::heading_of;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// 変更の印のパターンで、変更先の日付を表す部分。
pub const DATE_SLOT: &str = "{date}";

/// 一覧の 1 行。
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    /// 行の日付。
    pub date: Date,
    /// ページの相対パス。
    pub rel: &'a str,
    /// ファイル上の行番号（1 始まり）。
    pub line: usize,
    /// 行の種類（`[search.timeline] kinds` の名前。どれにも当たらなければ `None`）。
    pub kind: Option<&'a str>,
    /// 変更の印があれば、その中身。
    pub superseded: Option<Superseded<'a>>,
    /// 行の内容。
    pub text: &'a str,
    /// この行を変更先とする変更の印の行（前の行。`[search.timeline] back`）。
    pub previous: Vec<Prev<'a>>,
    /// 一覧の行の前の行として、バンドル全体から足した行か（返した範囲の外のこともある）。
    pub back: bool,
}

/// 前の行（この行を変更先とする変更の印の行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prev<'a> {
    /// ページの相対パス。
    pub rel: &'a str,
    /// ファイル上の行番号（1 始まり）。
    pub line: usize,
    /// 行の日付。
    pub date: Date,
    /// 行の内容。
    pub text: &'a str,
}

/// 変更の印。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Superseded<'a> {
    /// 変更先の日付（印に `{date}` がない・読めないときは `None`）。
    pub date: Option<Date>,
    /// たどった変更先（印の行の次から順に）。最初のものが直接の変更先。
    pub chain: Vec<Step<'a>>,
    /// たどるのを止めた理由。
    pub end: ChainEnd,
}

impl Superseded<'_> {
    /// 最新の行（印のない行に着いたときだけ）。
    pub fn latest(&self) -> Option<&Step<'_>> {
        if self.end == ChainEnd::Latest {
            self.chain.last()
        } else {
            None
        }
    }
}

/// 変更の連鎖の 1 段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step<'a> {
    /// この段を探した変更先の日付（前の行の印の `{date}`。読めなければ `None`）。
    pub date: Option<Date>,
    /// ページの相対パス（リンク切れなら、リンク先のパス）。
    pub rel: Cow<'a, str>,
    /// 行（ページの中で行が決まらなければ `None`）。
    pub line: Option<Line<'a>>,
}

/// 連鎖でたどった行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line<'a> {
    /// ファイル上の行番号（1 始まり）。
    pub line: usize,
    /// 行の日付。
    pub date: Date,
    /// 行の種類。
    pub kind: Option<&'a str>,
    /// 行の内容。
    pub text: &'a str,
}

/// 変更の連鎖をたどるのを止めた理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainEnd {
    /// 印のない行に着いた（最後の段が最新）。
    Latest,
    /// 変更先へのリンクがなく、同じページ・返した範囲にも変更先の日付の行がない。
    NoLink,
    /// リンク先のページに、変更先の日付の行がない（変更先の日付が読めないときも）。
    NotFound,
    /// リンク先のページがない。
    BrokenLink,
    /// 前にたどった行に戻った。
    Cycle,
    /// `chain_max` 段たどっても、まだ印がある。
    Max,
}

impl ChainEnd {
    /// JSON に出す名前。
    pub fn as_str(self) -> &'static str {
        match self {
            ChainEnd::Latest => "latest",
            ChainEnd::NoLink => "no_link",
            ChainEnd::NotFound => "not_found",
            ChainEnd::BrokenLink => "broken_link",
            ChainEnd::Cycle => "cycle",
            ChainEnd::Max => "max",
        }
    }
}

/// 一覧の切り方と並び（`[search.timeline]` の `max`・`chain_rows`・`chain_depth`・`chain_from`・`order`。
/// 検索ごとに変えられる）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// 一覧全体の行数。
    pub max: usize,
    /// 変更のつながりに先に使う行数の合計。
    pub chain_rows: Limit,
    /// 変更のつながり 1 つから出す行数。
    pub depth: Limit,
    /// 変更のつながりの行を取る端。
    pub from: ChainFrom,
    /// 一覧の並び。
    pub order: Order,
}

impl View {
    /// 設定のままの切り方。
    pub fn new(tl: &TimelineConfig) -> View {
        View {
            max: tl.max,
            chain_rows: tl.chain_rows,
            depth: tl.chain_depth,
            from: tl.chain_from,
            order: tl.order,
        }
    }
}

/// 時系列の一覧（`view` の切り方で `max` 行まで）。日付の取り方が設定にないか、`max` が 0 なら空。
pub fn timeline<'a>(
    r: &RangeResult<'a>,
    bundle: &'a Bundle,
    cfg: &'a SearchConfig,
    view: &View,
) -> Vec<Entry<'a>> {
    let tl = &cfg.timeline;
    let sources = cfg.recent.sources();
    if sources.is_empty() || view.max == 0 || !tl.is_declared() {
        return Vec::new();
    }
    let mut seen: HashSet<(&str, usize)> = HashSet::new();
    let mut all: Vec<Entry<'a>> = Vec::new();
    let hits: HashSet<(&str, usize)> = r
        .ranges
        .iter()
        .flat_map(|rg| rg.hits.iter().map(move |h| (rg.rel, h.line)))
        .collect();
    for rg in &r.ranges {
        let page = rg.page;
        let line_dates = dates::cached_line_dates(page, &sources, &cfg.recent.table_columns);
        let base = dates::generated_at(page);
        for (line, text) in rg.body() {
            let Some(date) = line_dates[line - page.body_line()] else {
                continue;
            };
            if !is_entry_line(text) {
                continue;
            }
            if !seen.insert((rg.rel, line)) {
                continue;
            }
            all.push(Entry {
                date,
                rel: rg.rel,
                line,
                kind: kind_of(tl, text),
                superseded: superseded_of(tl, text, base.or(Some(date))),
                text,
                previous: Vec::new(),
                back: false,
            });
        }
    }
    // 変更先を探す集まり: 返した範囲の日付の取れる行すべて（一覧に出さない行も）
    let mut pool: Vec<Cand<'a>> = all
        .iter()
        .map(|e| Cand {
            rel: e.rel,
            line: e.line,
            date: e.date,
            text: e.text,
        })
        .collect();
    pool.sort_by(|a, b| a.rel.cmp(b.rel).then(a.line.cmp(&b.line)));
    let rs = Resolver {
        bundle,
        tl,
        sources: &sources,
        table_columns: &cfg.recent.table_columns,
        pool: &pool,
    };
    // 切る前に、すべての印の行の変更先と、前の行を求める
    for e in &mut all {
        let Some(date) = e.superseded.as_ref().map(|s| s.date) else {
            continue;
        };
        let (chain, end) = rs.chain(e.rel, e.line, e.text, e.kind, date);
        if let Some(s) = e.superseded.as_mut() {
            s.chain = chain;
            s.end = end;
        }
    }
    if tl.back && !tl.superseded.is_empty() && !all.is_empty() {
        add_previous(&mut all, &rs, cfg);
    }
    let keep = select(&all, &hits, tl, view);
    let mut out: Vec<Entry<'a>> = all
        .into_iter()
        .zip(keep)
        .filter_map(|(e, k)| k.then_some(e))
        .collect();
    out.sort_by(|a, b| {
        let d = match view.order {
            Order::Desc => b.date.cmp(&a.date),
            Order::Asc => a.date.cmp(&b.date),
        };
        d.then(a.rel.cmp(b.rel)).then(a.line.cmp(&b.line))
    });
    out
}

/// 一覧に残す行を選ぶ（[`timeline`] の切り方）。
///
/// 1. 変更の印の行・その直接の変更先の行・前の行をつなぎ、変更のつながりにする（つながりの行は
///    `kinds_only`・`hits_only` に当たらなくても残す）
/// 2. つながりごとに、`from` の端から `depth` 行を取る（残りの行は一覧に出さない）
/// 3. つながり用の枠（`chain_rows`）を、いちばん新しい日付が新しいつながりから順に埋める
/// 4. 残りの枠を、つながりでない行と枠に入らなかったつながりの行で、日付の新しい順に埋める
fn select(
    all: &[Entry<'_>],
    hits: &HashSet<(&str, usize)>,
    tl: &TimelineConfig,
    view: &View,
) -> Vec<bool> {
    let n = all.len();
    let index: HashMap<(&str, usize), usize> = all
        .iter()
        .enumerate()
        .map(|(i, e)| ((e.rel, e.line), i))
        .collect();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut linked = vec![false; n];
    for (i, e) in all.iter().enumerate() {
        let mut to: Vec<usize> = e
            .previous
            .iter()
            .filter_map(|p| index.get(&(p.rel, p.line)).copied())
            .collect();
        if let Some(s) = &e.superseded {
            linked[i] = true;
            if let Some(Step {
                rel: Cow::Borrowed(r),
                line: Some(l),
                ..
            }) = s.chain.first()
            {
                to.extend(index.get(&(*r, l.line)).copied());
            }
        }
        for j in to {
            linked[i] = true;
            linked[j] = true;
            let (a, b) = (root(&mut parent, i), root(&mut parent, j));
            if a != b {
                parent[a] = b;
            }
        }
    }
    let newer = |a: usize, b: usize| {
        let (x, y) = (&all[a], &all[b]);
        y.date
            .cmp(&x.date)
            .then(x.rel.cmp(y.rel))
            .then(x.line.cmp(&y.line))
    };
    // つながり（中は新しい順）
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in (0..n).filter(|&i| linked[i]) {
        groups.entry(root(&mut parent, i)).or_default().push(i);
    }
    let mut groups: Vec<Vec<usize>> = groups.into_values().collect();
    for g in &mut groups {
        g.sort_by(|&a, &b| newer(a, b));
    }
    groups.sort_by(|a, b| newer(a[0], b[0]));

    let max = view.max;
    let mut keep = vec![false; n];
    let mut used = 0;
    let budget = view.chain_rows.get().min(max);
    let mut rest: Vec<usize> = (0..n)
        .filter(|&i| {
            let e = &all[i];
            !linked[i]
                && (!tl.kinds_only || e.kind.is_some())
                && (!tl.hits_only || hits.contains(&(e.rel, e.line)))
        })
        .collect();
    for g in &groups {
        let depth = view.depth.get().min(g.len());
        let taken: Vec<usize> = match view.from {
            ChainFrom::Latest => g[..depth].to_vec(),
            ChainFrom::Earliest => g[g.len() - depth..].iter().rev().copied().collect(),
        };
        for i in taken {
            if used < budget {
                keep[i] = true;
                used += 1;
            } else {
                rest.push(i);
            }
        }
    }
    rest.sort_by(|&a, &b| newer(a, b));
    for i in rest.into_iter().take(max - used) {
        keep[i] = true;
    }
    keep
}

/// 一覧の行の前の行（その行を直接の変更先とする変更の印の行）を添える。印の行はバンドル全体（`[search]
/// exclude` のページを除く）から集め、一覧になければ足す（足した行の前の行も、`chain_max` 段まで）。
fn add_previous<'a>(all: &mut Vec<Entry<'a>>, rs: &Resolver<'a, '_>, cfg: &'a SearchConfig) {
    let tl = rs.tl;
    let exclude = crate::selector::compile_globset(&cfg.exclude).ok();
    // 印の行と、その直接の変更先（一覧の行は、たどった連鎖の最初の段。バンドルの印の行は、変更先の日付の
    // 行が一覧にあるときだけ探す。`None` はまだ探していない、`Some(None)` は見つからなかった）
    type Target<'a> = Option<Option<(&'a str, usize)>>;
    let mut marks: Vec<(Entry<'a>, Target<'a>)> = Vec::new();
    let mut seen: HashSet<(&str, usize)> = HashSet::new();
    for e in all.iter() {
        let Some(s) = &e.superseded else { continue };
        seen.insert((e.rel, e.line));
        if let Some(Step {
            rel: Cow::Borrowed(r),
            line: Some(l),
            ..
        }) = s.chain.first()
        {
            marks.push((e.clone(), Some(Some((r, l.line)))));
        }
    }
    // 印の部分の文字の並び（ページを読む前のふるい）
    let frags: Vec<&str> = tl
        .superseded
        .iter()
        .map(|p| match p.split_once(DATE_SLOT) {
            Some((a, b)) if a.len() >= b.len() => a,
            Some((_, b)) => b,
            None => p.as_str(),
        })
        .collect();
    for page in &rs.bundle.pages {
        let rel = page.rel.as_str();
        if exclude.as_ref().is_some_and(|g| g.is_match(rel)) {
            continue;
        }
        let body = page.body();
        if !frags.iter().any(|f| body.contains(f)) {
            continue;
        }
        let line_dates = dates::cached_line_dates(page, rs.sources, rs.table_columns);
        let base = dates::generated_at(page);
        let ix = page.text_index();
        let first = page.body_line();
        for (i, d) in line_dates.iter().enumerate() {
            let Some(date) = *d else { continue };
            let text = ix.line(body, i);
            if !frags.iter().any(|f| text.contains(f)) || seen.contains(&(rel, first + i)) {
                continue;
            }
            // 変更先は印の日付の行なので、日付の読めない印はたどれない
            let Some(mark) = superseded_of(tl, text, base.or(Some(date))) else {
                continue;
            };
            if mark.date.is_none() {
                continue;
            }
            let kind = kind_of(tl, text);
            marks.push((
                Entry {
                    date,
                    rel,
                    line: first + i,
                    kind,
                    superseded: Some(mark),
                    text,
                    previous: Vec::new(),
                    back: true,
                },
                None,
            ));
        }
    }
    if marks.is_empty() {
        return;
    }
    let mut index: HashMap<(&str, usize), usize> = all
        .iter()
        .enumerate()
        .map(|(i, e)| ((e.rel, e.line), i))
        .collect();
    let mut frontier: Vec<(&str, usize)> = index.keys().copied().collect();
    frontier.sort_unstable();
    // 印の行から変更先を探す（一覧の外の行なので、返した範囲の行は探さない）
    let lone = Resolver { pool: &[], ..*rs };
    for _ in 0..tl.chain_max.max(1) {
        let dates: HashSet<Date> = frontier.iter().map(|f| all[index[f]].date).collect();
        for (m, t) in marks.iter_mut().filter(|(_, t)| t.is_none()) {
            let Some(d) = m.superseded.as_ref().and_then(|s| s.date) else {
                *t = Some(None);
                continue;
            };
            if dates.contains(&d) {
                *t = Some(match lone.next(m.rel, m.line, m.text, m.kind, Some(d)) {
                    Next::Found(c) => Some((c.rel, c.line)),
                    _ => None,
                });
            }
        }
        let mut next = Vec::new();
        for f in &frontier {
            for (m, _) in marks.iter().filter(|(_, t)| *t == Some(Some(*f))) {
                let key = (m.rel, m.line);
                let at = index[f];
                if !all[at].previous.iter().any(|p| (p.rel, p.line) == key) {
                    all[at].previous.push(Prev {
                        rel: m.rel,
                        line: m.line,
                        date: m.date,
                        text: m.text,
                    });
                }
                if index.contains_key(&key) {
                    continue;
                }
                let mut e = m.clone();
                if let Some(s) = e.superseded.as_mut() {
                    let (chain, end) = rs.chain(e.rel, e.line, e.text, e.kind, s.date);
                    s.chain = chain;
                    s.end = end;
                }
                index.insert(key, all.len());
                all.push(e);
                next.push(key);
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    for e in all.iter_mut() {
        e.previous.sort_by(|a, b| {
            b.date
                .cmp(&a.date)
                .then(a.rel.cmp(b.rel))
                .then(a.line.cmp(&b.line))
        });
    }
}

/// 一覧に出せる行か（空行・表の区切りの行・脚注の定義を除く）。
pub(crate) fn is_entry_line(text: &str) -> bool {
    !(text.trim().is_empty() || footnote_def(text).is_some() || is_delimiter_row(text))
}

/// 行の変更の印の、変更先の日付（印がなければ `None`、印はあるが日付が読めなければ `Some(None)`）。
/// 年のない日付は `base` の年で読む。
pub fn mark_date(tl: &TimelineConfig, text: &str, base: Option<Date>) -> Option<Option<Date>> {
    superseded_of(tl, text, base).map(|s| s.date)
}

/// 印の行（`rel`:`line`）から、変更先を印のない行に着くまでたどる（[`timeline`] と同じたどり方。ただし
/// リンクがないときは同じページの中だけを探す）。`date` は印の変更先の日付、`kind` は印の行の種類。
pub fn follow<'a>(
    bundle: &'a Bundle,
    cfg: &'a SearchConfig,
    (rel, line, text): (&'a str, usize, &'a str),
    kind: Option<&'a str>,
    date: Option<Date>,
) -> (Vec<Step<'a>>, ChainEnd) {
    let sources = cfg.recent.sources();
    let rs = Resolver {
        bundle,
        tl: &cfg.timeline,
        sources: &sources,
        table_columns: &cfg.recent.table_columns,
        pool: &[],
    };
    rs.chain(rel, line, text, kind, date)
}

/// 変更先の候補の行。
#[derive(Debug, Clone, Copy)]
struct Cand<'a> {
    rel: &'a str,
    line: usize,
    date: Date,
    text: &'a str,
}

/// 次の段の探した結果。
enum Next<'a> {
    /// 行が決まった。
    Found(Cand<'a>),
    /// リンク先のページはあるが、行が決まらない。
    PageOnly(&'a str),
    /// リンク先のページがない。
    Broken(String),
    /// リンクがなく、同じページ・返した範囲にも行がない。
    None,
}

/// 変更の連鎖をたどるもの。
struct Resolver<'a, 'p> {
    bundle: &'a Bundle,
    tl: &'a TimelineConfig,
    sources: &'p [DateSource],
    table_columns: &'a [String],
    /// 返した範囲の日付の取れる行（パス・行の順）。
    pool: &'p [Cand<'a>],
}

impl<'a> Resolver<'a, '_> {
    /// 印の行（`rel`:`line`）から、変更先を印のない行に着くまでたどる。
    fn chain(
        &self,
        rel: &'a str,
        line: usize,
        text: &'a str,
        kind: Option<&'a str>,
        date: Option<Date>,
    ) -> (Vec<Step<'a>>, ChainEnd) {
        let mut steps: Vec<Step<'a>> = Vec::new();
        let mut seen: HashSet<(&str, usize)> = HashSet::from([(rel, line)]);
        let (mut rel, mut line, mut text, mut kind, mut date) = (rel, line, text, kind, date);
        loop {
            match self.next(rel, line, text, kind, date) {
                Next::None => return (steps, ChainEnd::NoLink),
                Next::PageOnly(r) => {
                    steps.push(Step {
                        date,
                        rel: Cow::Borrowed(r),
                        line: None,
                    });
                    return (steps, ChainEnd::NotFound);
                }
                Next::Broken(path) => {
                    steps.push(Step {
                        date,
                        rel: Cow::Owned(path),
                        line: None,
                    });
                    return (steps, ChainEnd::BrokenLink);
                }
                Next::Found(c) => {
                    if !seen.insert((c.rel, c.line)) {
                        return (steps, ChainEnd::Cycle);
                    }
                    let k = kind_of(self.tl, c.text);
                    let base = self.bundle.page(c.rel).and_then(dates::generated_at);
                    let mark = superseded_of(self.tl, c.text, base.or(Some(c.date)));
                    steps.push(Step {
                        date,
                        rel: Cow::Borrowed(c.rel),
                        line: Some(Line {
                            line: c.line,
                            date: c.date,
                            kind: k,
                            text: c.text,
                        }),
                    });
                    let Some(m) = mark else {
                        return (steps, ChainEnd::Latest);
                    };
                    if steps.len() >= self.tl.chain_max {
                        return (steps, ChainEnd::Max);
                    }
                    (rel, line, text, kind, date) = (c.rel, c.line, c.text, k, m.date);
                }
            }
        }
    }

    /// 印の行の直接の変更先。
    fn next(
        &self,
        rel: &'a str,
        line: usize,
        text: &str,
        kind: Option<&str>,
        date: Option<Date>,
    ) -> Next<'a> {
        let from = (rel, line);
        let origin = grams(text);
        let links: Vec<String> = link_targets(text, rel)
            .into_iter()
            .filter(|l| bundle::is_page_path(l))
            .collect();
        if !links.is_empty() {
            let (mut page_only, mut broken) = (None, None);
            for l in links.iter().rev() {
                let Some(p) = self.bundle.page(l) else {
                    broken.get_or_insert_with(|| l.clone());
                    continue;
                };
                if let Some(d) = date {
                    if let Some(c) = self.pick(self.page_cands(p), d, kind, from, &origin) {
                        return Next::Found(c);
                    }
                }
                page_only.get_or_insert(p.rel.as_str());
            }
            return match (page_only, broken) {
                (Some(r), _) => Next::PageOnly(r),
                (None, Some(b)) => Next::Broken(b),
                (None, None) => Next::None,
            };
        }
        let Some(d) = date else {
            return Next::None;
        };
        if let Some(p) = self.bundle.page(rel) {
            if let Some(c) = self.pick(self.page_cands(p), d, kind, from, &origin) {
                return Next::Found(c);
            }
        }
        self.pick(self.pool.iter().copied(), d, kind, from, &origin)
            .map_or(Next::None, Next::Found)
    }

    /// ページの日付の取れる行（行の順）。
    fn page_cands(&self, page: &'a Page) -> impl Iterator<Item = Cand<'a>> + use<'a> {
        let dates = dates::cached_line_dates(page, self.sources, self.table_columns);
        let ix = page.text_index();
        let body = page.body();
        let first = page.body_line();
        (0..ix.lines()).filter_map(move |i| {
            Some(Cand {
                rel: page.rel.as_str(),
                line: first + i,
                date: dates[i]?,
                text: ix.line(body, i),
            })
        })
    }

    /// 候補の中から、日付が `date` の行を選ぶ。印の行と同じ種類の行（印の行に種類がなければ、種類の付いた
    /// 行。変更の印のある行も含める）を先に、その中で印の行と中身の似ている行（文字の 2-gram の Dice 係数）を選ぶ。同じなら前の行。
    /// `from`（印の行そのもの）・見出し・空行などは選ばない。
    fn pick(
        &self,
        cands: impl Iterator<Item = Cand<'a>>,
        date: Date,
        kind: Option<&str>,
        from: (&str, usize),
        origin: &[u64],
    ) -> Option<Cand<'a>> {
        // 同じ種類の行があれば、中身を比べるのはその中だけ（会議の記録は全行が同じ日付で、行が多い）
        let mut found: Vec<(bool, Cand<'a>)> = Vec::new();
        for c in cands {
            if c.date != date
                || (c.rel, c.line) == from
                || !is_entry_line(c.text)
                || heading_of(c.text).is_some()
            {
                continue;
            }
            // 変更の印のある行は、種類の付いた行と同じに扱う（連鎖の途中の行）
            let k = kind_of(self.tl, c.text);
            let same_kind = match kind {
                Some(want) => k == Some(want),
                None => k.is_some(),
            } || superseded_of(self.tl, c.text, None).is_some();
            found.push((same_kind, c));
        }
        let any_kind = found.iter().any(|x| x.0);
        let mut best: Option<(f64, Cand<'a>)> = None;
        for (same_kind, c) in found {
            if any_kind && !same_kind {
                continue;
            }
            let s = dice(origin, &grams(c.text));
            if best.as_ref().is_none_or(|(b, _)| s > *b) {
                best = Some((s, c));
            }
        }
        best.map(|x| x.1)
    }
}

/// 2 つの 2-gram の並び（昇順・重複なし）の Dice 係数（どちらかが空なら 0）。
pub(crate) fn dice(a: &[u64], b: &[u64]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (mut i, mut j, mut inter) = (0, 0, 0usize);
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        match x.cmp(y) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
        }
    }
    2.0 * inter as f64 / (a.len() + b.len()) as f64
}

/// 行の中身の文字の 2-gram（正規化し、リンクの行き先・脚注の参照・空白と記号を除く）。2 文字を 1 つの
/// `u64` にまとめ、昇順・重複なしで返す。
pub(crate) fn grams(text: &str) -> Vec<u64> {
    let t = crate::markdown::strip_link_targets(text);
    grams_folded(&crate::normalize::fold(&t))
}

/// 正規化済み（[`crate::normalize::fold`]）の行の 2-gram（脚注の参照・空白と記号を除く）。
pub(crate) fn grams_folded(folded: &str) -> Vec<u64> {
    let mut out = Vec::with_capacity(folded.len() / 2);
    let mut prev: Option<char> = None;
    let mut rest = folded;
    loop {
        // 脚注の参照 `[^id]` を飛ばす
        let (head, next) = match rest.find("[^") {
            Some(i) => match rest[i..].find(']') {
                Some(j) => (&rest[..i], Some(&rest[i + j + 1..])),
                None => (rest, None),
            },
            None => (rest, None),
        };
        for c in head.chars().filter(|c| c.is_alphanumeric()) {
            if let Some(p) = prev {
                out.push((u64::from(p) << 32) | u64::from(c));
            }
            prev = Some(c);
        }
        match next {
            Some(n) => rest = n,
            None => break,
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// 行の種類（先に書いたものから）。
pub(crate) fn kind_of<'a>(tl: &'a TimelineConfig, text: &str) -> Option<&'a str> {
    tl.kinds
        .iter()
        .find(|k| text.contains(k.pattern.as_str()))
        .map(|k| k.name.as_str())
}

/// 行の変更の印（`superseded` のパターンを先に書いたものから）。
fn superseded_of<'a>(
    tl: &TimelineConfig,
    text: &str,
    base: Option<Date>,
) -> Option<Superseded<'a>> {
    tl.superseded.iter().find_map(|p| {
        read_mark(p, text, base).map(|date| Superseded {
            date,
            chain: Vec::new(),
            end: ChainEnd::NoLink,
        })
    })
}

/// 行に変更の印のパターン `pattern` があれば、`Some(変更先の日付)` を返す（日付は `{date}` の部分が日付で
/// 始まるときだけ読む。年のない日付は `base` の年。時系列の一覧では、ページの `generated.at`、それがなければ
/// その行の日付。読めなければ `Some(None)`）。
/// 印の部分が何度も出てくる行では、日付の読めるものを使う。
pub fn read_mark(pattern: &str, text: &str, base: Option<Date>) -> Option<Option<Date>> {
    let Some((pre, post)) = pattern.split_once(DATE_SLOT) else {
        return text.contains(pattern).then_some(None);
    };
    let mut found = false;
    if pre.is_empty() {
        // `{date}に変更` のように前の部分がなければ、後ろの部分の直前の日付の文字の並びを読む
        for (j, _) in text.match_indices(post) {
            found = true;
            let head = &text[..j];
            let start = head
                .rfind(|c: char| !(c.is_ascii_digit() || c == '-' || c == '/'))
                .map_or(0, |k| {
                    k + head[k..].chars().next().map_or(1, char::len_utf8)
                });
            if let Some(d) = dates::cell_date(&head[start..], base) {
                return Some(Some(d));
            }
        }
    } else {
        for (i, _) in text.match_indices(pre) {
            let rest = &text[i + pre.len()..];
            let slot = if post.is_empty() {
                Some(rest)
            } else {
                rest.find(post).map(|j| &rest[..j])
            };
            if let Some(slot) = slot {
                found = true;
                if let Some(d) = dates::cell_date(slot, base) {
                    return Some(Some(d));
                }
            }
        }
    }
    found.then_some(None)
}

/// 表の区切りの行（`|---|:--:|`）。
fn is_delimiter_row(text: &str) -> bool {
    let t = text.trim();
    t.starts_with('|')
        && t.contains('-')
        && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TimelineKind;

    fn cfg(superseded: &[&str]) -> TimelineConfig {
        TimelineConfig {
            kinds: vec![TimelineKind {
                name: "conclusion".into(),
                pattern: "【結論】".into(),
            }],
            superseded: superseded.iter().map(|s| s.to_string()).collect(),
            ..TimelineConfig::default()
        }
    }

    #[test]
    fn reads_superseded_date() {
        let tl = cfg(&["【結論・{date}に変更】"]);
        let s = superseded_of(
            &tl,
            "| 10/1 | 【結論・11/20に変更】据え置き |",
            Some(20261123),
        );
        assert_eq!(s.unwrap().date, Some(20261120));
        // 年のない日付は generated.at がなければ読まない（印があることは分かる）
        let s = superseded_of(&tl, "【結論・11/20に変更】据え置き", None);
        assert_eq!(s.unwrap().date, None);
        let s = superseded_of(&tl, "【結論・2026-11-20に変更】", None);
        assert_eq!(s.unwrap().date, Some(20261120));
        assert!(superseded_of(&tl, "【結論】据え置き", None).is_none());
        // 印の後ろの部分がなければ当たらない
        assert!(superseded_of(&tl, "【結論・11/20 据え置き", Some(20261123)).is_none());
        // 前の部分が 2 回出てくる行
        let s = superseded_of(&tl, "【結論・あとで】【結論・2026/12/1に変更】", None);
        assert_eq!(s.unwrap().date, Some(20261201));

        let tl = cfg(&["（変更済み）"]);
        let s = superseded_of(&tl, "価格 （変更済み）", None).unwrap();
        assert_eq!(s.date, None);
        let tl = cfg(&["→{date}"]);
        let s = superseded_of(&tl, "据え置き →2026-12-01 に変更", None).unwrap();
        assert_eq!(s.date, Some(20261201));
        // 前の部分がない印は、後ろの部分の直前の日付を読む
        let tl = cfg(&["{date}に変更"]);
        let s = superseded_of(&tl, "据え置き（12/1に変更）", Some(20261123)).unwrap();
        assert_eq!(s.date, Some(20261201));
        let s = superseded_of(&tl, "据え置き（2026-12-01に変更）", None).unwrap();
        assert_eq!(s.date, Some(20261201));
        let s = superseded_of(&tl, "据え置き（来月に変更）", None).unwrap();
        assert_eq!(s.date, None);
    }

    #[test]
    fn kinds_and_rows() {
        let tl = cfg(&[]);
        assert_eq!(kind_of(&tl, "| 1 | 【結論】値上げ |"), Some("conclusion"));
        assert_eq!(kind_of(&tl, "値上げ"), None);
        assert!(is_delimiter_row("|---|:--:|"));
        assert!(is_delimiter_row(" | --- | --- |"));
        assert!(!is_delimiter_row("| 1 | - |x"));
        assert!(!is_delimiter_row("---"));
    }
}

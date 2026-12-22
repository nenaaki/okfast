//! `grep`・`search`・`aliases`・`stale`・`drift`・`eval` の実行と出力。CLI と常駐プロセスで共有する。

use crate::aliases::Dictionary;
use crate::bundle::Bundle;
use crate::config::Config;
use crate::dates;
use crate::error::Result;
use crate::families::Families;
use crate::ranges::{self, Kind, RangeOptions};
use crate::search::{self, Options, Query, Term};
use crate::status::{Replacement, Status};
use crate::timeline;
use std::io::Write;

/// 常駐プロセスでも実行できるコマンド。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// 語を検索する。
    Grep {
        /// 検索語。
        terms: Vec<String>,
        /// 指定。
        opts: GrepOptions,
    },
    /// 読む範囲（見出しの節）を、関連度の順に返す。
    Search {
        /// 検索語。
        terms: Vec<String>,
        /// 指定。
        opts: SearchOptions,
    },
    /// 正解のファイルで、検索だけの評価を流す。
    Eval {
        /// 指定。
        opts: EvalOptions,
    },
    /// `stale_after`（OKF 0.3 §5.5）を過ぎたページを探す。
    Stale {
        /// 指定。
        opts: StaleOptions,
    },
    /// 最新の結論に追いついていない記述の候補を探す。
    Drift {
        /// 指定。
        opts: DriftOptions,
    },
    /// 言い換えを表示する。
    Aliases {
        /// 語。
        terms: Vec<String>,
        /// JSON で出す。
        json: bool,
    },
}

/// grep の出し方。
///
/// 既定では、AI が 1 回の呼び出しで次に読むページを決められるよう、順位の高いページから
/// ページごと・全体の行数を絞って出す。省いた行・ページは、行番号やパスの一覧で示す。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepOptions {
    /// 辞書で言い換えない。
    pub no_aliases: bool,
    /// exclude を無視する。
    pub all: bool,
    /// ページごとの行数だけを出す。
    pub count: bool,
    /// パスだけを出す。
    pub files: bool,
    /// 当たったページをすべて、1 ページ 1 行（題名・行数・いちばん上の当たり行の抜粋）で出す。
    pub pages: bool,
    /// 結果を 1 つの JSON で出す（順位順の全ページ。行は `max_per_page`・`max_pages`・`max_columns` に従う。
    /// `context`・`max_chars` は使わない）。
    pub json: bool,
    /// 1 ページに出す当たった行の数（0 は無制限）。
    pub max_per_page: usize,
    /// 行を出すページの数（0 は無制限）。残りはパスと行数だけを出す。
    pub max_pages: usize,
    /// 当たった行の前後に出す行の数。
    pub context: usize,
    /// 1 行に出す文字数（0 は無制限）。超えた分は省く。
    pub max_columns: usize,
    /// 行の部分全体の文字数の目安（0 は無制限）。超えたら残りのページは一覧に回す。
    pub max_chars: usize,
}

impl GrepOptions {
    /// 1 ページに出す行の数の既定値。
    pub const MAX_PER_PAGE: usize = 5;
    /// 行を出すページの数の既定値。
    pub const MAX_PAGES: usize = 30;
    /// 1 行の文字数の既定値。
    pub const MAX_COLUMNS: usize = 300;
    /// 全体の文字数の既定値。Claude Code は長い出力をファイルに逃がし、読むのに手間が増えるので、
    /// それより十分小さくする。
    pub const MAX_CHARS: usize = 10_000;
}

impl Default for GrepOptions {
    fn default() -> Self {
        GrepOptions {
            no_aliases: false,
            all: false,
            count: false,
            files: false,
            pages: false,
            json: false,
            max_per_page: Self::MAX_PER_PAGE,
            max_pages: Self::MAX_PAGES,
            context: 0,
            max_columns: Self::MAX_COLUMNS,
            max_chars: Self::MAX_CHARS,
        }
    }
}

/// search の出し方。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOptions {
    /// 辞書で言い換えない。
    pub no_aliases: bool,
    /// exclude を無視する。
    pub all: bool,
    /// 結果を 1 つの JSON で出す。
    pub json: bool,
    /// 関連度の上位から出す範囲の数（0 は無制限）。
    pub top: usize,
    /// 1 ページから出す範囲の数（0 は無制限）。
    pub per_page: usize,
    /// 足す新しい記録の数（`None` は設定の `[search.recent] count`）。
    pub recent: Option<usize>,
    /// この日付（`YYYY-MM-DD`）より前の範囲を出さない。
    pub since: Option<String>,
    /// 日付の新しい順に並べる。
    pub sort_date: bool,
    /// 空でなければ、この glob に当たるページだけを検索する（`exclude` に当たるページも含める）。
    pub paths: Vec<String>,
    /// 必ず読む範囲と、関連度の上位のこの数の範囲の本文を返す（0 は返さない）。
    pub body: usize,
    /// 返す本文の合計行数の上限。
    pub body_lines: usize,
    /// 時系列の一覧に出す行の数（`None` は設定の `[search.timeline] max`。0 は出さない）。
    pub timeline: Option<usize>,
    /// 時系列の一覧で、変更のつながりに先に使う行数の合計（`None` は設定の `[search.timeline] chain_rows`）。
    pub timeline_chain: Option<crate::config::Limit>,
    /// 変更のつながり 1 つから出す行数（`None` は設定の `chain_depth`）。
    pub timeline_depth: Option<crate::config::Limit>,
    /// 変更のつながりの行を取る端（`None` は設定の `chain_from`）。
    pub timeline_from: Option<crate::config::ChainFrom>,
    /// 一覧の並び（`None` は設定の `order`）。
    pub timeline_order: Option<crate::config::Order>,
    /// 主題のページの並びの内訳を出す。
    pub explain: bool,
    /// 当たった節の多い主題のページの、節の見出しの一覧を出すか（`None` は設定の `[search.outline] enabled`）。
    pub outline: Option<bool>,
    /// 節の見出しの一覧の 1 ページの行数の上限（`None` は設定の `[search.outline] max`。0 は出さない）。
    pub outline_max: Option<usize>,
}

impl SearchOptions {
    /// 関連度の上位から出す範囲の数の既定値。
    pub const TOP: usize = 8;
    /// 1 ページから出す範囲の数の既定値。
    pub const PER_PAGE: usize = 2;
    /// 返す本文の合計行数の上限の既定値。
    pub const BODY_LINES: usize = 400;
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            no_aliases: false,
            all: false,
            json: false,
            top: Self::TOP,
            per_page: Self::PER_PAGE,
            recent: None,
            since: None,
            sort_date: false,
            paths: Vec::new(),
            body: 0,
            body_lines: Self::BODY_LINES,
            timeline: None,
            timeline_chain: None,
            timeline_depth: None,
            timeline_from: None,
            timeline_order: None,
            explain: false,
            outline: None,
            outline_max: None,
        }
    }
}

/// eval の指定。パスは絶対パスで渡す（常駐プロセスは別のディレクトリで動く）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EvalOptions {
    /// 正解のファイル（書式は `docs/eval.md`）。
    pub gold: String,
    /// 数える上位の件数（search の `--top`。空なら 5・10・20）。
    pub ks: Vec<usize>,
    /// search の `--per-page`（`None` は search の既定）。
    pub per_page: Option<usize>,
    /// search の `--recent`（`None` は設定の `[search.recent] count`）。
    pub recent: Option<usize>,
    /// search の `--all`。
    pub all: bool,
    /// search の `--path`。
    pub paths: Vec<String>,
    /// search の `--no-aliases`。
    pub no_aliases: bool,
    /// 拾えなかった事実と、主題のページが上位 2 件に入らなかった問いを出す。
    pub detail: bool,
    /// 結果を 1 つの JSON で出す。
    pub json: bool,
    /// 比べる設定ファイル（同じ正解・同じバンドルで、今の設定と並べる）。
    pub compare: Option<String>,
}

impl EvalOptions {
    /// `ks` の既定。
    pub const KS: [usize; 3] = [5, 10, 20];
}

/// stale の出し方。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaleOptions {
    /// exclude を無視する。
    pub all: bool,
    /// 結果を 1 つの JSON で出す。
    pub json: bool,
    /// 空でなければ、この glob に当たるページだけを見る（`exclude` に当たるページも含める）。
    pub paths: Vec<String>,
    /// 調べる時点（OKF 0.3 §5 の書式。`None` は今）。
    pub at: Option<String>,
    /// まもなく切れるとみなす期間（`30d`・`12h`・`2w`。`None` は出さない）。
    pub within: Option<String>,
}

/// drift の出し方。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriftOptions {
    /// exclude を無視する。
    pub all: bool,
    /// 結果を 1 つの JSON で出す。
    pub json: bool,
    /// 空でなければ、この glob に当たるページの行だけを候補にする（`exclude` に当たるページも含める）。
    pub paths: Vec<String>,
    /// 似ている度合いの下限（0〜1 の数の文字列。`None` は設定の `[drift] min_score`）。
    pub min_score: Option<String>,
    /// 出す候補の数の上限（`None` は設定の `[drift] max`。0 は無制限）。
    pub max: Option<usize>,
    /// 調べる種類（`marks`・`conclusions`・`deps`。カンマ区切りも可。空ならすべて）。
    pub kinds: Vec<String>,
}

/// コマンドを実行するための材料。
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// バンドル。
    pub bundle: &'a Bundle,
    /// 辞書。
    pub dict: &'a Dictionary,
    /// 設定。
    pub config: &'a Config,
    /// 設定ファイルがあったか。
    pub has_config: bool,
}

/// 実行して `out` に書き、終了コードを返す（grep は当たりなしで 1）。
pub fn run(cmd: &Command, cx: &Context<'_>, out: &mut impl Write) -> Result<u8> {
    match cmd {
        Command::Aliases { terms, json } => aliases(terms, *json, cx, out),
        Command::Grep { terms, opts } => grep(terms, opts, cx, out),
        Command::Search { terms, opts } => search_ranges(terms, opts, cx, out),
        Command::Stale { opts } => stale(opts, cx, out),
        Command::Eval { opts } => eval(opts, cx, out),
        Command::Drift { opts } => drift(opts, cx, out),
    }
}

fn aliases(terms: &[String], json: bool, cx: &Context<'_>, out: &mut impl Write) -> Result<u8> {
    let dict = cx.dict;
    let q = Query::parse(terms, Some(dict))?;
    if json {
        for t in &q.terms {
            let e = &t.expansion;
            let cond: Vec<String> = e
                .conditional
                .iter()
                .map(|c| {
                    format!(
                        "{{\"when\":{},\"names\":{}}}",
                        json_str(dict.whens()[c.when].description()),
                        json_arr(&c.names)
                    )
                })
                .collect();
            let origins: Vec<String> = e.origins.iter().map(ToString::to_string).collect();
            let _ = writeln!(
                out,
                "{{\"term\":{},\"added\":{},\"conditional\":[{}],\"boost\":{},\"origins\":{}}}",
                json_str(&t.label),
                json_arr(&e.added),
                cond.join(","),
                json_arr(&e.boost),
                json_arr(&origins)
            );
        }
        return Ok(0);
    }
    if !cx.has_config {
        let _ = writeln!(out, "# 設定ファイルがないため、同義語の辞書は空");
    }
    for t in &q.terms {
        print_expansion(out, t, dict);
        if t.expansion.is_empty() {
            let _ = writeln!(out, "{}: 辞書に一致する概念はない", t.label);
        }
    }
    Ok(0)
}

fn grep(terms: &[String], o: &GrepOptions, cx: &Context<'_>, out: &mut impl Write) -> Result<u8> {
    let dict = cx.dict;
    let q = Query::parse(terms, (!o.no_aliases).then_some(dict))?;
    let opt = Options {
        exclude: &cx.config.search.exclude,
        include_all: o.all,
        short_max: cx.config.aliases.matching.short_max,
        ..Default::default()
    };
    let r = search::search(cx.bundle, dict, &q, &opt)?;
    let n_terms = q.terms.len();
    if o.json {
        print_json(&q, &r, &opt, o, dict, out);
        return Ok(if r.files.is_empty() { 1 } else { 0 });
    }

    let labels: Vec<&str> = q.terms.iter().map(|t| t.label.as_str()).collect();
    let _ = writeln!(out, "# grep: {}", labels.join(" ／ "));
    for t in &q.terms {
        print_expansion(out, t, dict);
    }
    let per = r.lines_per_term(n_terms);
    for (t, n) in q.terms.iter().zip(&per) {
        if *n == 0 {
            let _ = writeln!(out, "# 「{}」に当たる行はない", t.label);
        }
    }
    let boosted: Vec<&str> = r
        .files
        .iter()
        .filter(|f| f.boosted)
        .map(|f| f.rel)
        .collect();
    if !boosted.is_empty() {
        let _ = writeln!(out, "# 主題のページ（先に表示）: {}", boosted.join(", "));
    }
    let mut summary = format!(
        "# 当たり: {} 行 / {} ページ（検索 {} ページ",
        r.total_lines(),
        r.files.len(),
        r.searched
    );
    if r.excluded > 0 {
        summary.push_str(&format!(
            "、除外 {}: {} — --all で含める",
            r.excluded,
            opt.exclude.join(", ")
        ));
    }
    summary.push('）');
    let _ = writeln!(out, "{summary}");

    if o.files {
        for f in &r.files {
            let _ = writeln!(out, "{}", f.rel);
        }
    } else if o.count {
        for f in &r.files {
            let _ = writeln!(out, "{}:{}", f.rel, f.hits.len());
        }
    } else if o.pages {
        print_pages(&r, o, n_terms, out);
    } else {
        print_lines(&r, o, n_terms, out);
    }
    Ok(if r.files.is_empty() { 1 } else { 0 })
}

/// ページの見出し行と当たった行（と前後の行）を出す。上限を超えた分は一覧にする。
///
/// 上限は 1 ページの行数・ページ数・全体の文字数の 3 つ。全体の文字数に達したら、
/// それ以降のページはパスと行数の一覧に回す（1 ページ目は少なくとも 1 行出す）。
fn print_lines(
    r: &search::SearchResult<'_>,
    o: &GrepOptions,
    n_terms: usize,
    out: &mut impl Write,
) {
    let limit = |n: usize| if n == 0 { usize::MAX } else { n };
    let max_pages = limit(o.max_pages);
    let per_page = limit(o.max_per_page);
    let budget = limit(o.max_chars);

    let mut body = String::new();
    let mut used = 0usize;
    let mut shown_pages = 0usize;
    let mut omitted_lines = 0usize;
    for f in r.files.iter().take(max_pages) {
        if shown_pages > 0 && used >= budget {
            break;
        }
        let room = budget.saturating_sub(used);
        let most = f.hits.len().min(per_page);
        // 残りの文字数に収まる行数を探す（多いほど長いので二分探索）
        let fits = |k: usize| page_block(f, &f.hits[..k], o, n_terms).chars().count() <= room;
        let k = if fits(most) {
            most
        } else {
            let (mut lo, mut hi) = (0usize, most);
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                if fits(mid) { lo = mid } else { hi = mid - 1 }
            }
            lo
        };
        let k = if shown_pages == 0 { k.max(1) } else { k };
        if k == 0 {
            break;
        }
        let mut block = page_block(f, &f.hits[..k], o, n_terms);
        let hidden = &f.hits[k..];
        if !hidden.is_empty() {
            const LIST: usize = 20;
            let nums: Vec<String> = hidden
                .iter()
                .take(LIST)
                .map(|h| h.line.to_string())
                .collect();
            let more = if hidden.len() > LIST {
                format!(" ほか {}", hidden.len() - LIST)
            } else {
                String::new()
            };
            block.push_str(&format!(
                "# （このページのほかの {} 行: {}{more}）\n",
                hidden.len(),
                nums.join(", ")
            ));
        }
        used += block.chars().count();
        body.push_str(&block);
        shown_pages += 1;
        omitted_lines += hidden.len();
    }

    let rest = &r.files[shown_pages..];
    if omitted_lines > 0 || !rest.is_empty() {
        let _ = writeln!(
            out,
            "# 表示: 上位 {shown_pages} ページ（1 ページ {} 行・全体 {} 文字まで。省いた行 {omitted_lines}、行を出さないページ {}）。順位は 当たった語の種類 → 題名 → 見出し → 行数。続きは行番号で Read する。当たったページをすべて 1 行ずつ見るには --pages",
            if o.max_per_page == 0 {
                "無制限".to_string()
            } else {
                o.max_per_page.to_string()
            },
            if o.max_chars == 0 {
                "無制限".to_string()
            } else {
                o.max_chars.to_string()
            },
            rest.len()
        );
    }
    let _ = out.write_all(body.as_bytes());

    if !rest.is_empty() {
        const LIST: usize = 50;
        let items: Vec<String> = rest
            .iter()
            .take(LIST)
            .map(|f| format!("{} ({})", f.rel, f.hits.len()))
            .collect();
        let more = if rest.len() > LIST {
            format!(" ほか {} ページ", rest.len() - LIST)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "# ほかに当たったページ（順位順・行数）: {}{more}",
            items.join(", ")
        );
    }
}

/// 結果を 1 行の JSON で出す。ページは順位順にすべて並べ、当たった行は上位 `max_pages` ページに
/// 1 ページ `max_per_page` 行まで付ける（`lines` は省く前の行数）。書式は README の「JSON の出力」。
fn print_json(
    q: &Query,
    r: &search::SearchResult<'_>,
    opt: &Options,
    o: &GrepOptions,
    dict: &Dictionary,
    out: &mut impl Write,
) {
    use serde::Serialize;
    use std::borrow::Cow;

    #[derive(Serialize)]
    struct Out<'a> {
        terms: Vec<JTerm<'a>>,
        total_lines: usize,
        total_pages: usize,
        searched: usize,
        excluded: usize,
        exclude: &'a [String],
        pages: Vec<JPage<'a>>,
    }
    #[derive(Serialize)]
    struct JTerm<'a> {
        term: &'a str,
        added: &'a [String],
        conditional: Vec<JCond<'a>>,
        boost: &'a [String],
        lines: usize,
    }
    #[derive(Serialize)]
    struct JCond<'a> {
        when: &'a str,
        names: &'a [String],
    }
    #[derive(Serialize)]
    struct JPage<'a> {
        rank: usize,
        path: &'a str,
        title: std::borrow::Cow<'a, str>,
        lines: usize,
        terms: u32,
        title_hit: bool,
        heading_hits: usize,
        boosted: bool,
        hits: Vec<JHit<'a>>,
    }
    #[derive(Serialize)]
    struct JHit<'a> {
        line: usize,
        text: Cow<'a, str>,
    }

    let limit = |n: usize| if n == 0 { usize::MAX } else { n };
    let per = r.lines_per_term(q.terms.len());
    let terms = q
        .terms
        .iter()
        .zip(&per)
        .map(|(t, &lines)| {
            let e = &t.expansion;
            JTerm {
                term: &t.label,
                added: &e.added,
                conditional: e
                    .conditional
                    .iter()
                    .map(|c| JCond {
                        when: dict.whens()[c.when].description(),
                        names: &c.names,
                    })
                    .collect(),
                boost: &e.boost,
                lines,
            }
        })
        .collect();
    let pages = r
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let shown = if i < limit(o.max_pages) {
                &f.hits[..f.hits.len().min(limit(o.max_per_page))]
            } else {
                &[]
            };
            JPage {
                rank: i + 1,
                path: f.rel,
                title: f.page.title(),
                lines: f.hits.len(),
                terms: f.terms.count_ones(),
                title_hit: f.title_terms != 0,
                heading_hits: f.heading_hits,
                boosted: f.boosted,
                hits: shown
                    .iter()
                    .map(|h| JHit {
                        line: h.line,
                        text: clip(h.text, o.max_columns),
                    })
                    .collect(),
            }
        })
        .collect();
    let v = Out {
        terms,
        total_lines: r.total_lines(),
        total_pages: r.files.len(),
        searched: r.searched,
        excluded: r.excluded,
        exclude: if r.excluded > 0 { opt.exclude } else { &[] },
        pages,
    };
    let _ = serde_json::to_writer(&mut *out, &v);
    let _ = writeln!(out);
}

/// 抜粋の文字数。
const SNIPPET: usize = 120;

/// 当たったページをすべて 1 ページ 1 行で出す: `パス「題名」 N 行[・語 a/b]: 行番号: 抜粋`。
/// 全体の文字数の目安を超えたら、残りは抜粋なしの `パス (行数)` の一覧にする（ページは落とさない）。
fn print_pages(
    r: &search::SearchResult<'_>,
    o: &GrepOptions,
    n_terms: usize,
    out: &mut impl Write,
) {
    let budget = if o.max_chars == 0 {
        usize::MAX
    } else {
        o.max_chars
    };
    let mut used = 0usize;
    let mut rest = Vec::new();
    for f in &r.files {
        if used >= budget {
            rest.push(format!("{} ({})", f.rel, f.hits.len()));
            continue;
        }
        let mut line = f.rel.to_string();
        let title = f.page.title();
        if !title.is_empty() {
            line.push_str(&format!("「{title}」"));
        }
        line.push_str(&format!(" {} 行", f.hits.len()));
        if n_terms > 1 {
            line.push_str(&format!("・語 {}/{n_terms}", f.terms.count_ones()));
        }
        if let Some(h) = f.hits.first() {
            line.push_str(&format!(
                ": {}: {}",
                h.line,
                snippet(h.text.trim(), SNIPPET)
            ));
        }
        used += line.chars().count() + 1;
        let _ = writeln!(out, "{line}");
    }
    if !rest.is_empty() {
        let _ = writeln!(
            out,
            "# 残りのページ（抜粋なし・順位順・行数）: {}",
            rest.join(", ")
        );
    }
}

/// 短い抜粋（`max` 文字で切って … を付ける）。
fn snippet(s: &str, max: usize) -> std::borrow::Cow<'_, str> {
    match s.char_indices().nth(max) {
        None => std::borrow::Cow::Borrowed(s),
        Some((cut, _)) => std::borrow::Cow::Owned(format!("{}…", &s[..cut])),
    }
}

/// 1 ページぶんの見出し行と、`shown` の行（と前後の行）。
fn page_block(
    f: &search::FileHits<'_>,
    shown: &[search::LineHit<'_>],
    o: &GrepOptions,
    n_terms: usize,
) -> String {
    let mut s = format!("# ページ: {}", f.rel);
    let title = f.page.title();
    if !title.is_empty() {
        s.push_str(&format!("「{title}」"));
    }
    s.push_str(&format!(" {} 行", f.hits.len()));
    if n_terms > 1 {
        s.push_str(&format!("・語 {}/{n_terms}", f.terms.count_ones()));
    }
    if f.title_terms != 0 {
        s.push_str("・題名に当たり");
    }
    s.push('\n');
    let mut buf = Vec::new();
    if o.context == 0 {
        for h in shown {
            let _ = writeln!(buf, "{}:{}:{}", f.rel, h.line, clip(h.text, o.max_columns));
        }
    } else {
        print_with_context(f, shown, o, &mut buf);
    }
    s.push_str(&String::from_utf8_lossy(&buf));
    s
}

/// 当たった行に前後の行を付けて出す。当たった行は `パス:行:内容`、前後の行は `パス-行-内容`、
/// 離れた塊のあいだは `--`。
fn print_with_context(
    f: &search::FileHits<'_>,
    shown: &[search::LineHit<'_>],
    o: &GrepOptions,
    out: &mut impl Write,
) {
    let page = f.page;
    let ix = page.text_index();
    let body = page.body();
    let first = page.body_line();
    let end = first + ix.lines(); // 本文の最後の行の次
    let mut printed_to = 0usize; // この行番号の手前まで出した
    for (k, h) in shown.iter().enumerate() {
        let from = h.line.saturating_sub(o.context).max(first).max(printed_to);
        let to = (h.line + o.context + 1).min(end);
        if k > 0 && from > printed_to {
            let _ = writeln!(out, "--");
        }
        for no in from..to {
            let text = ix.line(body, no - first);
            let sep = if f.hits.binary_search_by_key(&no, |x| x.line).is_ok() {
                ':'
            } else {
                '-'
            };
            let _ = writeln!(out, "{}{sep}{no}{sep}{}", f.rel, clip(text, o.max_columns));
        }
        printed_to = printed_to.max(to);
    }
}

/// 長すぎる行を `max` 文字で切る（0 は切らない）。
fn clip(s: &str, max: usize) -> std::borrow::Cow<'_, str> {
    if max == 0 || s.len() <= max {
        return std::borrow::Cow::Borrowed(s);
    }
    match s.char_indices().nth(max) {
        None => std::borrow::Cow::Borrowed(s),
        Some((cut, _)) => {
            let total = s.chars().count();
            std::borrow::Cow::Owned(format!(
                "{}…（{total} 文字のうち {max} 文字まで）",
                &s[..cut]
            ))
        }
    }
}

fn print_expansion(out: &mut impl Write, t: &Term, dict: &Dictionary) {
    let e = &t.expansion;
    if e.is_empty() {
        return;
    }
    let origins: Vec<String> = e.origins.iter().map(ToString::to_string).collect();
    let added = if e.added.is_empty() {
        "（足す呼び名なし）".to_string()
    } else {
        e.added.join("、")
    };
    let _ = writeln!(
        out,
        "# 言い換え: {} → {}  ({})",
        t.label,
        added,
        origins.join(", ")
    );
    for c in &e.conditional {
        let when = dict.whens()[c.when].description();
        let _ = writeln!(out, "#   {} のページでだけ: {}", when, c.names.join("、"));
    }
    if !e.boost.is_empty() {
        let _ = writeln!(out, "#   主題のページ: {}", e.boost.join(", "));
    }
}

fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn json_arr<'a>(v: impl IntoIterator<Item = &'a String>) -> String {
    let items: Vec<String> = v.into_iter().map(|s| json_str(s)).collect();
    format!("[{}]", items.join(","))
}

fn search_ranges(
    terms: &[String],
    o: &SearchOptions,
    cx: &Context<'_>,
    out: &mut impl Write,
) -> Result<u8> {
    let dict = cx.dict;
    let cfg = &cx.config.search;
    let q = Query::parse(terms, (!o.no_aliases).then_some(dict))?;
    let since = match &o.since {
        None => None,
        Some(s) => Some(dates::parse_exact(s).ok_or_else(|| {
            crate::Error::Query(format!(
                "--since の「{s}」は日付として読めない（YYYY-MM-DD か YYYY/MM/DD）"
            ))
        })?),
    };
    if (since.is_some() || o.sort_date) && cfg.recent.date_sources.is_empty() {
        return Err(crate::Error::Query(
            "--since・--sort date には、設定の [search.recent] date_sources（行の日付の取り方）が要る"
                .into(),
        ));
    }
    let opt = RangeOptions {
        include_all: o.all,
        short_max: cx.config.aliases.matching.short_max,
        top: o.top,
        per_page: o.per_page,
        recent: o.recent.unwrap_or(cfg.recent.count),
        since,
        sort_date: o.sort_date,
        paths: &o.paths,
        explain: o.explain,
        outline: if o.outline.unwrap_or(cfg.outline.enabled) {
            o.outline_max.unwrap_or(cfg.outline.max)
        } else {
            0
        },
    };
    let fam = Families::new(cx.bundle, &cx.config.families);
    let r = ranges::search_ranges(cx.bundle, dict, &q, cfg, &fam, &opt)?;
    let code = if r.ranges.is_empty() { 1 } else { 0 };
    let bodies = choose_bodies(&r.ranges, o.body, o.body_lines);
    let base = timeline::View::new(&cfg.timeline);
    let view = timeline::View {
        max: o.timeline.unwrap_or(base.max),
        chain_rows: o.timeline_chain.unwrap_or(base.chain_rows),
        depth: o.timeline_depth.unwrap_or(base.depth),
        from: o.timeline_from.unwrap_or(base.from),
        order: o.timeline_order.unwrap_or(base.order),
    };
    let tl = timeline::timeline(&r, cx.bundle, cfg, &view);
    let follows: Vec<Option<Follow<'_>>> = r
        .ranges
        .iter()
        .map(|rg| follow_of(rg, &r, cx.bundle, cfg))
        .collect();
    let preds = if cfg.status.back {
        crate::status::Predecessors::new(cx.bundle, &cfg.status.supersedes_keys)
    } else {
        crate::status::Predecessors::default()
    };
    let backs: Vec<Backs<'_>> = r
        .ranges
        .iter()
        .map(|rg| backs_of(rg, &r, &preds, cfg))
        .collect();
    if o.json {
        print_ranges_json(
            &q,
            &r,
            cfg,
            dict,
            &o.paths,
            (&bodies, &tl, &follows, &backs),
            out,
        );
        return Ok(code);
    }

    let labels: Vec<&str> = q.terms.iter().map(|t| t.label.as_str()).collect();
    let _ = writeln!(out, "# search: {}", labels.join(" ／ "));
    for t in &q.terms {
        print_expansion(out, t, dict);
    }
    for (t, n) in q.terms.iter().zip(&r.lines_per_term) {
        if *n == 0 {
            let _ = writeln!(out, "# 「{}」に当たる行はない", t.label);
        }
    }
    if !r.topics.is_empty() {
        const TOPICS: usize = 5;
        // 家族に付随するページは、代表のページに「＋」でつなぐ（枠は家族で 1 つ）
        let mut items: Vec<String> = Vec::new();
        let mut shown = 0;
        for t in &r.topics {
            let member = t.family.is_some_and(|f| f != t.rel);
            if member {
                if shown <= TOPICS {
                    if let Some(last) = items.last_mut() {
                        last.push_str(" ＋ ");
                        last.push_str(t.rel);
                    }
                }
                continue;
            }
            shown += 1;
            if shown <= TOPICS {
                items.push(t.rel.to_string());
            }
        }
        let more = if shown > TOPICS {
            format!("（ほか {}）", shown - TOPICS)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "# 主題のページ（点を上げる）: {}{more}",
            items.join(", ")
        );
    }
    let mut summary = format!(
        "# 当たり: {} 行・{} 範囲 / {} ページ（検索 {} ページ",
        r.total_lines,
        r.total_ranges(),
        r.total_pages,
        r.searched
    );
    if !o.paths.is_empty() {
        summary.push_str(&format!("、--path {}", o.paths.join(", ")));
    } else if r.excluded > 0 {
        summary.push_str(&format!(
            "、除外 {}: {} — --all で含める",
            r.excluded,
            cfg.exclude.join(", ")
        ));
    }
    summary.push('）');
    let _ = writeln!(out, "{summary}");
    if !r.dated && opt.recent > 0 {
        let _ = writeln!(
            out,
            "# 行の日付の取り方が設定にないため、新しい記録は足さない（[search.recent] date_sources）"
        );
    }
    if let Some(d) = since {
        let _ = writeln!(
            out,
            "# {} 以降の日付の範囲だけ（日付の分からない範囲は除く。必ず読む範囲は除かない）",
            dates::format(d)
        );
    }
    if o.timeline.is_some_and(|n| n > 0) {
        if !r.dated {
            let _ = writeln!(
                out,
                "# 行の日付の取り方が設定にないため、時系列の一覧は出さない（[search.recent] date_sources）"
            );
        } else if !cfg.timeline.is_declared() {
            let _ = writeln!(
                out,
                "# 一覧に出す行が設定にないため、時系列の一覧は出さない（[search.timeline] kinds・superseded か kinds_only = false）"
            );
        }
    }

    let groups = [
        (
            Kind::Must,
            "## 必ず読む範囲（見出しや決まったページで選んだもの。関連度によらない）",
        ),
        (
            Kind::Top,
            if o.sort_date {
                "## 日付の新しい順"
            } else {
                "## 関連度の上位"
            },
        ),
        (
            Kind::Recent,
            "## 新しい記録（関連度の上位に入らなかったもの）",
        ),
    ];
    for (kind, title) in groups {
        let mut items = r
            .ranges
            .iter()
            .enumerate()
            .filter(|(_, x)| x.kind == kind)
            .peekable();
        if items.peek().is_none() {
            continue;
        }
        let _ = writeln!(out, "{title}");
        for (i, rg) in items {
            print_range(rg, cfg, bodies[i], out);
            if !rg.also.is_empty() {
                let items: Vec<String> = rg
                    .also
                    .iter()
                    .map(|(rel, a, b)| format!("{rel}:{a}-{b}"))
                    .collect();
                let _ = writeln!(out, "  ＝ 同じ文: {}", items.join(", "));
            }
            if let Some(f) = &follows[i] {
                let _ = writeln!(out, "  {}", f.describe());
            }
            for line in backs[i].describe() {
                let _ = writeln!(out, "  {line}");
            }
        }
    }
    if !tl.is_empty() {
        let order = match view.order {
            crate::config::Order::Desc => "新しい順",
            crate::config::Order::Asc => "古い順",
        };
        let _ = writeln!(
            out,
            "## 時系列（返した範囲の日付つきの行と、変更のつながりの行。{order}）"
        );
        for e in &tl {
            print_timeline_entry(e, out);
        }
    }
    print_outline(&r.outline, out);
    if let Some(x) = &r.explain {
        print_explain(x, &q, &cfg.topic_keys, out);
    }
    if !r.rest.is_empty() {
        const LIST: usize = 20;
        let items: Vec<String> = r
            .rest
            .iter()
            .take(LIST)
            .map(|x| format!("{}:{}-{}", x.rel, x.from, x.to))
            .collect();
        let more = if r.rest.len() > LIST {
            format!("（ほか {}）", r.rest.len() - LIST)
        } else {
            String::new()
        };
        let _ = writeln!(out, "# ほかの範囲（順位順）: {}{more}", items.join(", "));
    }
    let shown = bodies
        .iter()
        .filter(|b| matches!(b, BodyChoice::Shown))
        .count();
    if shown == r.ranges.len() && shown > 0 {
        let _ = writeln!(out, "# 範囲の本文はすべて上に出した");
    } else if shown > 0 {
        let _ = writeln!(
            out,
            "# 本文を出していない範囲は Read で読む（offset = 開始行、limit = 終了行 - 開始行 + 1）"
        );
    } else if !r.ranges.is_empty() {
        let _ = writeln!(
            out,
            "# 範囲は Read で読む（offset = 開始行、limit = 終了行 - 開始行 + 1）"
        );
    }
    Ok(code)
}

/// 節の見出しの一覧: ページごとに `### パス（当たった節 N）` と、節ごとに
/// `  開始行-終了行［日付｜§見出し > 見出し］語 g・行 h（返した範囲）`。
fn print_outline(pages: &[ranges::OutlinePage<'_>], out: &mut impl Write) {
    if pages.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "## 節の見出しの一覧（当たった節の多い主題のページ。答えの節が範囲になければ、見出し・日付を見て Read で読む）"
    );
    for pg in pages {
        let shown = if pg.sections.len() < pg.total {
            format!("。当たった語の多い {} 節", pg.sections.len())
        } else {
            String::new()
        };
        let _ = writeln!(out, "### {}（当たった節 {}{shown}）", pg.rel, pg.total);
        for x in &pg.sections {
            let mut notes = Vec::new();
            if let Some(d) = x.date {
                notes.push(dates::format(d));
            }
            if !x.headings.is_empty() {
                notes.push(format!("§{}", x.headings.join(" > ")));
            }
            let notes = if notes.is_empty() {
                String::new()
            } else {
                format!("［{}］", notes.join("｜"))
            };
            let returned = if x.returned {
                "（返した範囲）"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "  {}-{}{notes} 語 {}・行 {}{returned}",
                x.from, x.to, x.groups, x.hits
            );
        }
    }
}

/// 小数を 3 桁に丸めて出す。
fn num3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// 主題のページの並びの内訳: 1 ページ 2 行（並べる値の掛け算と、度合いの語ごとの内訳）。上位 10 件まで。
fn print_explain(x: &ranges::Explain<'_>, q: &Query, keys: &[String], out: &mut impl Write) {
    const LIST: usize = 10;
    let idf = match x.topic_idf {
        crate::config::TopicIdf::Lines => "lines",
        crate::config::TopicIdf::Pages => "pages",
    };
    let _ = writeln!(
        out,
        "## 主題のページの内訳（並べる値 ＝ 度合い × 種類の重み。度合い ＝ 当たった語の重さ ÷ 全部の語の重さ {} × status。語の重さは topic_idf = {idf}、キーは topic_keys = {}）",
        num3(x.weight_sum),
        keys.join("・")
    );
    if x.topics.is_empty() {
        let _ = writeln!(out, "  （主題のページはない）");
        return;
    }
    for (i, t) in x.topics.iter().take(LIST).enumerate() {
        let mut head = format!("{}. {}", i + 1, t.rel);
        if let Some(f) = t.family.filter(|f| *f != t.rel) {
            head.push_str(&format!("（家族: {f}）"));
        }
        let family_max = (t.share - t.raw * t.status).abs() > 1e-9;
        let _ = writeln!(
            out,
            "{head}｜並べる値 {} ＝ 度合い {}{} × 重み {}{}｜当たった行 {}｜行の点 ×{}",
            num3(t.order),
            num3(t.share),
            if family_max {
                "（家族の最大値）"
            } else {
                ""
            },
            num3(t.weight),
            if (t.order - t.share * t.weight).abs() > 1e-9 {
                "（並べる値は家族の最大値）"
            } else {
                ""
            },
            t.hits,
            num3(t.mult)
        );
        let terms: Vec<String> = q
            .terms
            .iter()
            .zip(&t.terms)
            .map(|(qt, e)| {
                let mut via: Vec<&str> = e.keys.iter().map(String::as_str).collect();
                if e.boost {
                    via.push("辞書の boost");
                }
                let via = if via.is_empty() {
                    "当たらない".to_string()
                } else {
                    via.join("・")
                };
                format!("「{}」{} ← {via}", qt.label, num3(e.weight))
            })
            .collect();
        let _ = writeln!(
            out,
            "   度合い {} × status {}：{}",
            num3(t.raw),
            num3(t.status),
            terms.join("｜")
        );
    }
    if x.topics.len() > LIST {
        let _ = writeln!(
            out,
            "  （ほか {} ページ。--json で全部）",
            x.topics.len() - LIST
        );
    }
}

/// 範囲の本文を返すか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyChoice {
    /// 返さない（求められていない）。
    No,
    /// 返す。
    Shown,
    /// 求められたが、本文の合計行数の上限を超えるので返さない。
    OverLimit,
}

/// 範囲ごとに本文を返すかを決める。必ず読む範囲と、関連度の上位の先頭 `top` 範囲を、並びの順に
/// 合計 `max_lines` 行まで。上限を超えた範囲から下は返さない（Read で読む）。
fn choose_bodies(ranges: &[ranges::Range<'_>], top: usize, max_lines: usize) -> Vec<BodyChoice> {
    let mut out = vec![BodyChoice::No; ranges.len()];
    if top == 0 {
        return out;
    }
    let (mut used, mut n_top, mut over) = (0usize, 0usize, false);
    for (i, rg) in ranges.iter().enumerate() {
        let wanted = match rg.kind {
            Kind::Must => true,
            Kind::Top if n_top < top => {
                n_top += 1;
                true
            }
            _ => false,
        };
        if !wanted {
            continue;
        }
        if !over && used + rg.lines() <= max_lines {
            used += rg.lines();
            out[i] = BodyChoice::Shown;
        } else {
            over = true;
            out[i] = BodyChoice::OverLimit;
        }
    }
    out
}

/// 時系列の 1 行: `日付｜パス:行｜種類｜本文の抜粋`。変更の印があれば、たどった変更先
/// `｜→ 日付 に変更（パス:行）→ …` と、最新の行 `｜最新: パス:行（日付）「抜粋」`（たどれなければ理由）。
fn print_timeline_entry(e: &timeline::Entry<'_>, out: &mut impl Write) {
    let mut line = format!(
        "{}｜{}:{}｜{}｜{}",
        dates::format(e.date),
        e.rel,
        e.line,
        e.kind.unwrap_or("-"),
        snippet(e.text.trim(), RANGE_SNIPPET)
    );
    if let Some(s) = &e.superseded {
        line.push('｜');
        let changed = |d: Option<dates::Date>| match d {
            Some(d) => format!("→ {} に変更", dates::format(d)),
            None => "→ 変更あり（変更先の日付は不明）".to_string(),
        };
        if s.chain.is_empty() {
            line.push_str(&changed(s.date));
        }
        for st in &s.chain {
            line.push_str(&changed(st.date));
            match (&st.line, s.end) {
                (Some(l), _) => line.push_str(&format!("（{}:{}）", st.rel, l.line)),
                (None, timeline::ChainEnd::BrokenLink) => {
                    line.push_str(&format!("（リンク切れ: {}）", st.rel))
                }
                (None, _) => line.push_str(&format!("（{}）", st.rel)),
            }
        }
        if let Some(st) = s.latest() {
            if let Some(l) = &st.line {
                line.push_str(&format!(
                    "｜最新: {}:{}（{}）「{}」",
                    st.rel,
                    l.line,
                    dates::format(l.date),
                    snippet(l.text.trim(), LATEST_SNIPPET)
                ));
            }
        } else {
            let why = match s.end {
                timeline::ChainEnd::NoLink => {
                    "変更先へのリンクがなく、同じページ・返した範囲にも変更先の日付の行がない"
                        .to_string()
                }
                timeline::ChainEnd::NotFound => match s.chain.last().and_then(|st| st.date) {
                    Some(d) => format!("リンク先に {} の行がない", dates::format(d)),
                    None => "変更先の日付が読めず、リンク先の行が決まらない".to_string(),
                },
                timeline::ChainEnd::BrokenLink => "リンク先のページがない".to_string(),
                timeline::ChainEnd::Cycle => "変更の連鎖が輪になっている".to_string(),
                timeline::ChainEnd::Max => format!("{} 段たどっても印が続く", s.chain.len()),
                timeline::ChainEnd::Latest => String::new(),
            };
            line.push_str(&format!("｜最新は不明（{why}）"));
        }
    }
    for p in &e.previous {
        line.push_str(&format!(
            "｜← 前: {}:{}（{}「{}」）",
            p.rel,
            p.line,
            dates::format(p.date),
            snippet(p.text.trim(), LATEST_SNIPPET)
        ));
    }
    if e.back {
        line.push_str("｜（前の行として足した行）");
    }
    let _ = writeln!(out, "{line}");
}

/// 範囲の見出しに付ける注記（日付・見出し・frontmatter の値・切り出し）。
fn range_notes(rg: &ranges::Range<'_>, cfg: &crate::config::SearchConfig) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(d) = rg.date {
        notes.push(dates::format(d));
    }
    // 見出しは親 1 つまで（同じ見出しが別の親の下にあっても区別できるように）
    match rg.headings().as_slice() {
        [.., parent, h] if !h.is_empty() && !parent.is_empty() => {
            notes.push(format!("§{parent} > {h}"))
        }
        [.., h] if !h.is_empty() => notes.push(format!("§{h}")),
        _ => {}
    }
    for k in &cfg.show_keys {
        if let Some(v) = rg.page.frontmatter().string(k) {
            notes.push(format!("{k}: {v}"));
        }
    }
    if rg.partial {
        notes.push(format!("節 {}-{} の一部", rg.section.0, rg.section.1));
    }
    if let Some(t) = rg.open_issue {
        notes.push(format!("未解決: {t} に効く"));
    }
    if let Some(t) = rg.back_of {
        notes.push(format!("置き換えた前: {t} の前"));
    }
    let st = Status::of(rg.page);
    if st.is_not_current() {
        notes.push(format!("status: {}", st.raw().unwrap_or_default()));
    }
    match page_stale(rg.page) {
        Some(crate::stale::State::Stale(_)) => notes.push(format!(
            "stale_after 切れ（{}）",
            rg.page
                .frontmatter()
                .string(crate::stale::KEY)
                .unwrap_or_default()
        )),
        Some(crate::stale::State::Malformed) => notes.push("stale_after の書式の誤り".to_string()),
        _ => {}
    }
    notes
}

/// `deprecated` のページの範囲に添える置き換え先（OKF 0.3 §5.4 の `superseded_by` をたどったもの）。
struct Follow<'a> {
    rep: Replacement<'a>,
    /// 現在の置き換え先の範囲（相対パス, 最初の行, 最後の行, 見出し）。結果にそのページの範囲があれば
    /// 点のいちばん高いもの、なければページの最初の節。
    latest: Option<(&'a str, usize, usize, Option<&'a str>)>,
}

impl Follow<'_> {
    /// テキストの出力の 1 行。
    fn describe(&self) -> String {
        let mut via: Vec<&str> = self.rep.chain.iter().map(|t| t.rel()).collect();
        if let Some((rel, from, to, heading)) = self.latest {
            via.pop();
            let mut s = String::from("→ 置き換え先（superseded_by）: ");
            for v in &via {
                s.push_str(v);
                s.push_str(" → ");
            }
            s.push_str(&format!("{rel}:{from}-{to}"));
            if let Some(h) = heading {
                s.push_str(&format!("［§{h}］"));
            }
            return s;
        }
        let why = match self.rep.end {
            timeline::ChainEnd::BrokenLink => {
                format!("置き換え先のページがない（{}）", via.last().unwrap_or(&""))
            }
            timeline::ChainEnd::Cycle => "置き換え先が輪になっている".to_string(),
            timeline::ChainEnd::Max => format!("{} 段たどっても deprecated が続く", via.len()),
            _ => format!(
                "置き換え先 {} に superseded_by がない",
                via.last().unwrap_or(&"")
            ),
        };
        format!("→ 置き換え先をたどれない: {why}")
    }
}

/// 範囲のページが `deprecated` で `superseded_by` があれば、置き換え先をたどる（`[search.status] follow`）。
fn follow_of<'a>(
    rg: &ranges::Range<'a>,
    r: &ranges::RangeResult<'a>,
    bundle: &'a Bundle,
    cfg: &crate::config::SearchConfig,
) -> Option<Follow<'a>> {
    if !cfg.status.follow {
        return None;
    }
    let rep = crate::status::replacement(bundle, rg.page, cfg.timeline.chain_max)?;
    let latest = rep.latest().map(|page| page_span(page, r, cfg).0);
    Some(Follow { rep, latest })
}

/// 範囲（相対パス, 最初の行, 最後の行, 見出し）。
type Span<'a> = (&'a str, usize, usize, Option<&'a str>);

/// ページを指すときの範囲と日付: 結果（上位・ほかの範囲）にそのページの範囲（見出しだけの範囲を除く）が
/// あれば点のいちばん高いもの、なければページの冒頭（日付は `generated.at`）。
fn page_span<'a>(
    page: &'a crate::bundle::Page,
    r: &ranges::RangeResult<'a>,
    cfg: &crate::config::SearchConfig,
) -> (Span<'a>, Option<dates::Date>) {
    let best = r
        .ranges
        .iter()
        .chain(&r.rest)
        .filter(|x| {
            x.rel == page.rel
                && x.body()
                    .any(|(_, t)| !t.trim().is_empty() && crate::sections::heading_of(t).is_none())
        })
        .max_by(|a, b| a.score.total_cmp(&b.score).then(b.from.cmp(&a.from)));
    if let Some(x) = best {
        return ((page.rel.as_str(), x.from, x.to, x.heading), x.date);
    }
    let o = page.outline();
    let first = page.body_line();
    let span = match ranges::head_span(page, cfg.sections.max_lines) {
        Some((start, end)) => (
            page.rel.as_str(),
            first + start,
            first + end,
            o.sections
                .first()
                .and_then(|s| s.heading)
                .map(|h| o.headings[h].text.as_str()),
        ),
        None => (page.rel.as_str(), first, first, None),
    };
    (span, dates::generated_at(page))
}

/// 範囲のページが置き換えた前のページ（`superseded_by` の逆。`[search.status] back`）。
#[derive(Default)]
struct Backs<'a> {
    items: Vec<(crate::status::Back<'a, 'a>, Span<'a>, Option<dates::Date>)>,
    /// `chain_max` 段で止めたが、さらに前がある。
    more: bool,
}

impl Backs<'_> {
    /// テキストの出力の行: `← 置き換えた前（superseded_by の逆）: パス:開始行-終了行［日付｜§見出し］（status: …）`。
    /// 2 段目からは矢印を重ね、何段前かを添える。
    fn describe(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .items
            .iter()
            .map(|(b, (rel, from, to, heading), date)| {
                let via = match b.via {
                    crate::status::BackVia::SupersededBy => "superseded_by の逆",
                    crate::status::BackVia::Key(k) => k,
                };
                let mut s = "←".repeat(b.depth);
                s.push_str(" 置き換えた前（");
                s.push_str(via);
                if b.depth > 1 {
                    s.push_str(&format!("・{} 段前", b.depth));
                }
                s.push_str(&format!("）: {rel}:{from}-{to}"));
                let mut notes: Vec<String> = Vec::new();
                if let Some(d) = date {
                    notes.push(dates::format(*d));
                }
                if let Some(h) = heading {
                    notes.push(format!("§{h}"));
                }
                if !notes.is_empty() {
                    s.push_str(&format!("［{}］", notes.join("｜")));
                }
                let st = Status::of(b.page);
                if let Some(v) = st.raw() {
                    s.push_str(&format!("（status: {v}）"));
                }
                s
            })
            .collect();
        if self.more {
            out.push(format!(
                "← さらに前がある（{} 段までで止めた。[search.timeline] chain_max）",
                self.items.iter().map(|x| x.0.depth).max().unwrap_or(0)
            ));
        }
        out
    }
}

fn backs_of<'a>(
    rg: &ranges::Range<'a>,
    r: &ranges::RangeResult<'a>,
    preds: &crate::status::Predecessors<'a, 'a>,
    cfg: &crate::config::SearchConfig,
) -> Backs<'a> {
    if preds.is_empty() {
        return Backs::default();
    }
    let (chain, more) = preds.chain(rg.rel, cfg.timeline.chain_max);
    Backs {
        items: chain
            .into_iter()
            .map(|b| {
                let (span, date) = page_span(b.page, r, cfg);
                (b, span, date)
            })
            .collect(),
        more,
    }
}

/// ページの `stale_after`（OKF 0.3 §5.5）の今の状態。切れたか書式の誤り（新しいものとして扱わない）なら返す。
fn page_stale(page: &crate::bundle::Page) -> Option<crate::stale::State> {
    crate::stale::page_state(page, dates::Timestamp::now(), 0).filter(|s| !s.is_fresh())
}

/// 範囲の本文の 1 行の文字数の上限（極端に長い行だけを切る）。
const BODY_COLUMNS: usize = 2000;
/// 範囲の抜粋に出す当たった行の数。
const RANGE_EXCERPT: usize = 2;
/// 範囲の抜粋の 1 行の文字数。
const RANGE_SNIPPET: usize = 160;
/// 時系列の一覧の、最新の行の抜粋の文字数。
const LATEST_SNIPPET: usize = 80;

/// 1 つの範囲: `パス:開始行-終了行［注記］` と、点の高い当たった行（行の順）。
fn print_range(
    rg: &ranges::Range<'_>,
    cfg: &crate::config::SearchConfig,
    body: BodyChoice,
    out: &mut impl Write,
) {
    let notes = range_notes(rg, cfg);
    let mut head = format!("{}:{}-{}", rg.rel, rg.from, rg.to);
    if !notes.is_empty() {
        head.push_str(&format!("［{}］", notes.join("｜")));
    }
    let _ = writeln!(out, "{head}");
    if body == BodyChoice::Shown {
        for (line, text) in rg.body() {
            let _ = writeln!(out, "  {line}: {}", clip(text, BODY_COLUMNS));
        }
        return;
    }
    if body == BodyChoice::OverLimit {
        let _ = writeln!(
            out,
            "  （本文は --body-lines の上限を超えるため出さない。Read で読む）"
        );
    }
    if rg.hits.is_empty() {
        let _ = writeln!(out, "  （語の当たりはない）");
        return;
    }
    let mut best: Vec<&ranges::RangeHit<'_>> = rg.hits.iter().collect();
    best.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.line.cmp(&b.line)));
    best.truncate(RANGE_EXCERPT);
    best.sort_by_key(|h| h.line);
    for h in best {
        let _ = writeln!(
            out,
            "  {}: {}",
            h.line,
            snippet(h.text.trim(), RANGE_SNIPPET)
        );
    }
    if rg.hits.len() > RANGE_EXCERPT {
        let _ = writeln!(
            out,
            "  （ほかに当たった行 {}）",
            rg.hits.len() - RANGE_EXCERPT
        );
    }
}

/// 範囲ごとの本文の選び方・時系列・置き換え先・置き換えた前（search の出力に添えるもの）。
type RangeExtras<'s, 'a> = (
    &'s [BodyChoice],
    &'s [timeline::Entry<'a>],
    &'s [Option<Follow<'a>>],
    &'s [Backs<'a>],
);

/// 結果を 1 行の JSON で出す。書式は README の「search の JSON」。
fn print_ranges_json(
    q: &Query,
    r: &ranges::RangeResult<'_>,
    cfg: &crate::config::SearchConfig,
    dict: &Dictionary,
    paths: &[String],
    (bodies, tl, follows, backs): RangeExtras<'_, '_>,
    out: &mut impl Write,
) {
    use serde::Serialize;
    use std::collections::BTreeMap;

    #[derive(Serialize)]
    struct Out<'a> {
        terms: Vec<JTerm<'a>>,
        total_lines: usize,
        total_ranges: usize,
        total_pages: usize,
        searched: usize,
        excluded: usize,
        exclude: &'a [String],
        paths: &'a [String],
        topics: Vec<JTopic<'a>>,
        ranges: Vec<JRange<'a>>,
        rest: Vec<JRest<'a>>,
        timeline: Vec<JEntry<'a>>,
        outline: Vec<JOutline<'a>>,
        explain: Option<JExplain<'a>>,
    }
    #[derive(Serialize)]
    struct JOutline<'a> {
        rel: &'a str,
        total: usize,
        sections: Vec<JOutlineSection<'a>>,
    }
    #[derive(Serialize)]
    struct JOutlineSection<'a> {
        heading: Option<&'a str>,
        headings: &'a [&'a str],
        from: usize,
        to: usize,
        date: Option<String>,
        groups: usize,
        hits: usize,
        returned: bool,
    }
    #[derive(Serialize)]
    struct JExplain<'a> {
        topic_idf: &'static str,
        weight_sum: f64,
        topics: Vec<JTopicExplain<'a>>,
    }
    #[derive(Serialize)]
    struct JTopicExplain<'a> {
        rank: usize,
        rel: &'a str,
        family: Option<&'a str>,
        terms: Vec<JTermExplain<'a>>,
        raw: f64,
        status: f64,
        share: f64,
        weight: f64,
        order: f64,
        hits: usize,
        mult: f64,
    }
    #[derive(Serialize)]
    struct JTermExplain<'a> {
        term: &'a str,
        weight: f64,
        matched: bool,
        keys: &'a [String],
        boost: bool,
    }
    #[derive(Serialize)]
    struct JEntry<'a> {
        date: String,
        rel: &'a str,
        line: usize,
        kind: Option<&'a str>,
        superseded: bool,
        superseded_by: Option<JTarget<'a>>,
        chain: Vec<JTarget<'a>>,
        chain_end: Option<&'static str>,
        latest: Option<JLatest<'a>>,
        previous: Vec<JPrev<'a>>,
        back: bool,
        text: std::borrow::Cow<'a, str>,
    }
    #[derive(Serialize)]
    struct JPrev<'a> {
        date: String,
        rel: &'a str,
        line: usize,
        text: std::borrow::Cow<'a, str>,
    }
    #[derive(Serialize)]
    struct JLatest<'a> {
        date: String,
        rel: &'a str,
        line: usize,
        kind: Option<&'a str>,
        text: std::borrow::Cow<'a, str>,
    }
    #[derive(Serialize)]
    struct JTarget<'a> {
        date: Option<String>,
        rel: Option<&'a str>,
        line: Option<usize>,
    }
    #[derive(Serialize)]
    struct JLine<'a> {
        line: usize,
        text: std::borrow::Cow<'a, str>,
    }
    #[derive(Serialize)]
    struct JTopic<'a> {
        rel: &'a str,
        topic: f64,
        family: Option<&'a str>,
    }
    #[derive(Serialize)]
    struct JFollow<'a> {
        chain: Vec<&'a str>,
        chain_end: &'static str,
        latest: Option<JSpan<'a>>,
    }
    #[derive(Serialize)]
    struct JBack<'a> {
        rel: &'a str,
        from: usize,
        to: usize,
        heading: Option<&'a str>,
        date: Option<String>,
        status: Option<String>,
        depth: usize,
        via: &'a str,
    }
    #[derive(Serialize)]
    struct JSpan<'a> {
        rel: &'a str,
        from: usize,
        to: usize,
        heading: Option<&'a str>,
    }
    #[derive(Serialize)]
    struct JTerm<'a> {
        term: &'a str,
        added: &'a [String],
        conditional: Vec<JCond<'a>>,
        boost: &'a [String],
        lines: usize,
    }
    #[derive(Serialize)]
    struct JCond<'a> {
        when: &'a str,
        names: &'a [String],
    }
    #[derive(Serialize)]
    struct JRange<'a> {
        rel: &'a str,
        from: usize,
        to: usize,
        title: std::borrow::Cow<'a, str>,
        heading: Option<&'a str>,
        headings: Vec<&'a str>,
        section: [usize; 2],
        partial: bool,
        date: Option<String>,
        meta: BTreeMap<&'a str, std::borrow::Cow<'a, str>>,
        score: f64,
        terms: u32,
        boosted: bool,
        topic: f64,
        must: bool,
        recent: bool,
        stale: bool,
        status: Option<String>,
        superseded_by: Option<JFollow<'a>>,
        supersedes: Vec<JBack<'a>>,
        supersedes_more: bool,
        back_of: Option<&'a str>,
        open_issue: Option<&'a str>,
        also: Vec<String>,
        hits: Vec<JHit<'a>>,
        body: Option<Vec<JLine<'a>>>,
        body_over_limit: bool,
    }
    #[derive(Serialize)]
    struct JHit<'a> {
        line: usize,
        text: std::borrow::Cow<'a, str>,
        score: f64,
        date: Option<String>,
    }
    #[derive(Serialize)]
    struct JRest<'a> {
        rel: &'a str,
        from: usize,
        to: usize,
        score: f64,
        date: Option<String>,
    }
    let round = |x: f64| (x * 1000.0).round() / 1000.0;

    let terms = q
        .terms
        .iter()
        .zip(&r.lines_per_term)
        .map(|(t, &lines)| {
            let e = &t.expansion;
            JTerm {
                term: &t.label,
                added: &e.added,
                conditional: e
                    .conditional
                    .iter()
                    .map(|c| JCond {
                        when: dict.whens()[c.when].description(),
                        names: &c.names,
                    })
                    .collect(),
                boost: &e.boost,
                lines,
            }
        })
        .collect();
    let ranges = r
        .ranges
        .iter()
        .zip(bodies)
        .zip(follows)
        .zip(backs)
        .map(|(((x, &b), f), bk)| JRange {
            rel: x.rel,
            from: x.from,
            to: x.to,
            title: x.page.title(),
            heading: x.heading,
            headings: x.headings(),
            section: [x.section.0, x.section.1],
            partial: x.partial,
            date: x.date.map(dates::format),
            meta: cfg
                .show_keys
                .iter()
                .filter_map(|k| x.page.frontmatter().string(k).map(|v| (k.as_str(), v)))
                .collect(),
            score: round(x.score),
            terms: x.terms.count_ones(),
            boosted: x.boosted,
            topic: round(x.topic),
            must: x.kind == Kind::Must,
            recent: x.kind == Kind::Recent,
            stale: page_stale(x.page).is_some(),
            status: Status::of(x.page).raw().map(str::to_string),
            superseded_by: f.as_ref().map(|f| JFollow {
                chain: f.rep.chain.iter().map(|t| t.rel()).collect(),
                chain_end: f.rep.end.as_str(),
                latest: f.latest.map(|(rel, from, to, heading)| JSpan {
                    rel,
                    from,
                    to,
                    heading,
                }),
            }),
            supersedes: bk
                .items
                .iter()
                .map(|(b, (rel, from, to, heading), date)| JBack {
                    rel,
                    from: *from,
                    to: *to,
                    heading: *heading,
                    date: date.map(dates::format),
                    status: Status::of(b.page).raw().map(str::to_string),
                    depth: b.depth,
                    via: match b.via {
                        crate::status::BackVia::SupersededBy => "superseded_by",
                        crate::status::BackVia::Key(k) => k,
                    },
                })
                .collect(),
            supersedes_more: bk.more,
            back_of: x.back_of,
            open_issue: x.open_issue,
            also: x
                .also
                .iter()
                .map(|(rel, a, b)| format!("{rel}:{a}-{b}"))
                .collect(),
            hits: x
                .hits
                .iter()
                .map(|h| JHit {
                    line: h.line,
                    text: clip(h.text, GrepOptions::MAX_COLUMNS),
                    score: round(h.score),
                    date: h.date.map(dates::format),
                })
                .collect(),
            body: (b == BodyChoice::Shown).then(|| {
                x.body()
                    .map(|(line, text)| JLine {
                        line,
                        text: clip(text, BODY_COLUMNS),
                    })
                    .collect()
            }),
            body_over_limit: b == BodyChoice::OverLimit,
        })
        .collect();
    let rest = r
        .rest
        .iter()
        .map(|x| JRest {
            rel: x.rel,
            from: x.from,
            to: x.to,
            score: round(x.score),
            date: x.date.map(dates::format),
        })
        .collect();
    let v = Out {
        terms,
        total_lines: r.total_lines,
        total_ranges: r.total_ranges(),
        total_pages: r.total_pages,
        searched: r.searched,
        excluded: r.excluded,
        exclude: if r.excluded > 0 && paths.is_empty() {
            &cfg.exclude
        } else {
            &[]
        },
        paths,
        topics: r
            .topics
            .iter()
            .map(|t| JTopic {
                rel: t.rel,
                topic: round(t.share),
                family: t.family,
            })
            .collect(),
        ranges,
        rest,
        timeline: tl
            .iter()
            .map(|e| JEntry {
                date: dates::format(e.date),
                rel: e.rel,
                line: e.line,
                kind: e.kind,
                superseded: e.superseded.is_some(),
                superseded_by: e.superseded.as_ref().map(|s| match s.chain.first() {
                    Some(st) => JTarget {
                        date: s.date.map(dates::format),
                        rel: Some(&st.rel),
                        line: st.line.map(|l| l.line),
                    },
                    None => JTarget {
                        date: s.date.map(dates::format),
                        rel: None,
                        line: None,
                    },
                }),
                chain: e.superseded.as_ref().map_or_else(Vec::new, |s| {
                    s.chain
                        .iter()
                        .map(|st| JTarget {
                            date: st.date.map(dates::format),
                            rel: Some(&st.rel),
                            line: st.line.map(|l| l.line),
                        })
                        .collect()
                }),
                chain_end: e.superseded.as_ref().map(|s| s.end.as_str()),
                latest: e.superseded.as_ref().and_then(|s| {
                    let st = s.latest()?;
                    let l = st.line?;
                    Some(JLatest {
                        date: dates::format(l.date),
                        rel: &st.rel,
                        line: l.line,
                        kind: l.kind,
                        text: clip(l.text, GrepOptions::MAX_COLUMNS),
                    })
                }),
                previous: e
                    .previous
                    .iter()
                    .map(|p| JPrev {
                        date: dates::format(p.date),
                        rel: p.rel,
                        line: p.line,
                        text: clip(p.text, GrepOptions::MAX_COLUMNS),
                    })
                    .collect(),
                back: e.back,
                text: clip(e.text, GrepOptions::MAX_COLUMNS),
            })
            .collect(),
        outline: r
            .outline
            .iter()
            .map(|pg| JOutline {
                rel: pg.rel,
                total: pg.total,
                sections: pg
                    .sections
                    .iter()
                    .map(|x| JOutlineSection {
                        heading: x.headings.last().copied(),
                        headings: &x.headings,
                        from: x.from,
                        to: x.to,
                        date: x.date.map(dates::format),
                        groups: x.groups,
                        hits: x.hits,
                        returned: x.returned,
                    })
                    .collect(),
            })
            .collect(),
        explain: r.explain.as_ref().map(|x| JExplain {
            topic_idf: match x.topic_idf {
                crate::config::TopicIdf::Lines => "lines",
                crate::config::TopicIdf::Pages => "pages",
            },
            weight_sum: round(x.weight_sum),
            topics: x
                .topics
                .iter()
                .enumerate()
                .map(|(i, t)| JTopicExplain {
                    rank: i + 1,
                    rel: t.rel,
                    family: t.family,
                    terms: q
                        .terms
                        .iter()
                        .zip(&t.terms)
                        .map(|(qt, e)| JTermExplain {
                            term: &qt.label,
                            weight: round(e.weight),
                            matched: e.matched(),
                            keys: &e.keys,
                            boost: e.boost,
                        })
                        .collect(),
                    raw: round(t.raw),
                    status: round(t.status),
                    share: round(t.share),
                    weight: round(t.weight),
                    order: round(t.order),
                    hits: t.hits,
                    mult: round(t.mult),
                })
                .collect(),
        }),
    };
    let _ = serde_json::to_writer(&mut *out, &v);
    let _ = writeln!(out);
}

/// 連鎖が止まった理由の説明。
fn chain_end_reason(end: timeline::ChainEnd, chain: &[timeline::Step<'_>]) -> String {
    use timeline::ChainEnd;
    let last = chain.last();
    match end {
        ChainEnd::Latest => String::new(),
        ChainEnd::NoLink => {
            "変更先へのリンクがなく、同じページにも変更先の日付の行がない".to_string()
        }
        ChainEnd::NotFound => match last {
            Some(st) => match st.date {
                Some(d) => format!("リンク先 {} に {} の行がない", st.rel, dates::format(d)),
                None => format!("変更先の日付が読めず、リンク先 {} の行が決まらない", st.rel),
            },
            None => "リンク先に変更先の日付の行がない".to_string(),
        },
        ChainEnd::BrokenLink => match last {
            Some(st) => format!("リンク先のページがない（{}）", st.rel),
            None => "リンク先のページがない".to_string(),
        },
        ChainEnd::Cycle => "変更の連鎖が輪になっている".to_string(),
        ChainEnd::Max => format!("{} 段たどっても印が続く", chain.len()),
    }
}

fn eval(o: &EvalOptions, cx: &Context<'_>, out: &mut impl Write) -> Result<u8> {
    use crate::eval::{self as ev, Gold, SetResult};
    let src = std::fs::read_to_string(&o.gold).map_err(|e| crate::Error::Io {
        path: o.gold.clone().into(),
        source: e,
    })?;
    let gold = Gold::parse(&src, cx.bundle)?;
    let mut ks = if o.ks.is_empty() {
        EvalOptions::KS.to_vec()
    } else {
        o.ks.clone()
    };
    ks.sort_unstable();
    ks.dedup();
    if ks.contains(&0) {
        return Err(crate::Error::Query("--k に 0 は使えない".into()));
    }
    let opt = ev::Options {
        ks: &ks,
        per_page: o.per_page,
        recent: o.recent,
        include_all: o.all,
        paths: &o.paths,
        no_aliases: o.no_aliases,
    };
    let a = ev::evaluate(cx.bundle, cx.dict, cx.config, &gold, &opt)?;
    let b = match &o.compare {
        None => None,
        Some(p) => {
            let cfg = Config::load(std::path::Path::new(p))?;
            let dict = Dictionary::build(cx.bundle, &cfg.aliases)?;
            Some(ev::evaluate(cx.bundle, &dict, &cfg, &gold, &opt)?)
        }
    };
    let facts: usize = gold.items.iter().map(|it| it.facts.len()).sum();
    /// 項目あたりの読む行（四捨五入）。
    fn per_item(read: usize, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (read as f64 / n as f64).round() as usize
        }
    }
    if o.json {
        use serde::Serialize;
        #[derive(Serialize)]
        struct Out<'a> {
            gold: &'a str,
            items: usize,
            facts: usize,
            warnings: &'a [String],
            ks: &'a [usize],
            sets: Vec<JSet<'a>>,
            compare: Option<JCompare<'a>>,
        }
        #[derive(Serialize)]
        struct JCompare<'a> {
            config: &'a str,
            sets: Vec<JSet<'a>>,
        }
        #[derive(Serialize)]
        struct JSet<'a> {
            name: &'a str,
            items: usize,
            facts: usize,
            ks: Vec<JK<'a>>,
            topic: JTopic<'a>,
        }
        #[derive(Serialize)]
        struct JK<'a> {
            k: usize,
            found: usize,
            read: usize,
            misses: &'a [String],
        }
        #[derive(Serialize)]
        struct JTopic<'a> {
            searches: usize,
            top1: usize,
            top2: usize,
            misses: &'a [String],
        }
        fn sets(r: &[SetResult]) -> Vec<JSet<'_>> {
            r.iter()
                .map(|s| JSet {
                    name: &s.name,
                    items: s.items,
                    facts: s.facts,
                    ks: s
                        .ks
                        .iter()
                        .map(|k| JK {
                            k: k.k,
                            found: k.found,
                            read: per_item(k.read, s.items),
                            misses: &k.misses,
                        })
                        .collect(),
                    topic: JTopic {
                        searches: s.topic.searches,
                        top1: s.topic.top1,
                        top2: s.topic.top2,
                        misses: &s.topic.misses,
                    },
                })
                .collect()
        }
        let v = Out {
            gold: &o.gold,
            items: gold.items.len(),
            facts,
            warnings: &gold.warnings,
            ks: opt.ks,
            sets: sets(&a),
            compare: o
                .compare
                .as_deref()
                .zip(b.as_deref())
                .map(|(c, b)| JCompare {
                    config: c,
                    sets: sets(b),
                }),
        };
        let _ = serde_json::to_writer(&mut *out, &v);
        let _ = writeln!(out);
        return Ok(0);
    }
    let _ = writeln!(
        out,
        "# eval: {}（項目 {}・正解 {}）",
        o.gold,
        gold.items.len(),
        facts
    );
    for w in &gold.warnings {
        let _ = writeln!(out, "# 警告: {w}");
    }
    let name_a = "今の設定";
    let name_b = o
        .compare
        .as_deref()
        .map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p));
    let cell = |k: &ev::KResult, s: &SetResult| {
        let pct = if s.facts == 0 {
            0
        } else {
            (100.0 * k.found as f64 / s.facts as f64).round() as usize
        };
        format!(
            "{}/{}（{pct}%）／{} 行",
            k.found,
            s.facts,
            per_item(k.read, s.items)
        )
    };
    for (si, s) in a.iter().enumerate() {
        let sb = b.as_ref().map(|b| &b[si]);
        let _ = writeln!(out, "## {}（{} 問・正解 {} 件）", s.name, s.items, s.facts);
        let mut head = "| 設定 |".to_string();
        let mut rule = "|---|".to_string();
        for k in &s.ks {
            head.push_str(&format!(" 上位 {} で拾えた／読む行 |", k.k));
            rule.push_str("---|");
        }
        if s.topic.searches > 0 {
            head.push_str(&format!(
                " 主題のページの 1 位／上位 2 件（{} 回の検索） |",
                s.topic.searches
            ));
            rule.push_str("---|");
        }
        let _ = writeln!(out, "{head}");
        let _ = writeln!(out, "{rule}");
        for (name, r) in std::iter::once((name_a, s)).chain(name_b.zip(sb)) {
            let mut row = format!("| {name} |");
            for k in &r.ks {
                row.push_str(&format!(" {} |", cell(k, r)));
            }
            if r.topic.searches > 0 {
                row.push_str(&format!(" {}／{} |", r.topic.top1, r.topic.top2));
            }
            let _ = writeln!(out, "{row}");
        }
        if o.detail {
            for (name, r) in std::iter::once((name_a, s)).chain(name_b.zip(sb)) {
                let tag = if name_b.is_some() {
                    format!("（{name}）")
                } else {
                    String::new()
                };
                for k in &r.ks {
                    let _ = writeln!(
                        out,
                        "- 上位 {} で取りこぼし{tag}: {}",
                        k.k,
                        if k.misses.is_empty() {
                            "なし".to_string()
                        } else {
                            k.misses.join("、")
                        }
                    );
                }
                if r.topic.searches > 0 {
                    let _ = writeln!(
                        out,
                        "- 主題のページが上位 2 件に入らなかった{tag}: {}",
                        if r.topic.misses.is_empty() {
                            "なし".to_string()
                        } else {
                            r.topic.misses.join("、")
                        }
                    );
                }
            }
        }
    }
    Ok(0)
}

fn stale(o: &StaleOptions, cx: &Context<'_>, out: &mut impl Write) -> Result<u8> {
    use crate::stale::{self as st, Options};
    let at = match &o.at {
        None => dates::Timestamp::now(),
        Some(s) => dates::parse_timestamp(s.trim()).ok_or_else(|| {
            crate::Error::Query(format!(
                "--at の「{s}」は OKF 0.3 §5 の時刻（2026-06-30T14:00:00Z・2026-06-30T23:00:00+09:00・2026-06-30）として読めない"
            ))
        })?,
    };
    let within_secs = match &o.within {
        None => 0,
        Some(s) => st::parse_within(s).ok_or_else(|| {
            crate::Error::Query(format!(
                "--within の「{s}」は期間（30d・12h・2w）として読めない"
            ))
        })?,
    };
    let cfg = cx.config;
    let r = st::stale(
        cx.bundle,
        cfg,
        &Options {
            at,
            within_secs,
            paths: &o.paths,
            include_all: o.all,
        },
    )?;
    let days = |a: i64, b: i64| (a - b).div_euclid(86_400);
    if o.json {
        use serde::Serialize;
        #[derive(Serialize)]
        struct Out<'a> {
            at: String,
            within: Option<&'a str>,
            searched: usize,
            excluded: usize,
            exclude: &'a [String],
            paths: &'a [String],
            with_key: usize,
            fresh: usize,
            stale: Vec<JEntry<'a>>,
            soon: Vec<JEntry<'a>>,
            malformed: Vec<JEntry<'a>>,
        }
        #[derive(Serialize)]
        struct JEntry<'a> {
            rel: &'a str,
            line: usize,
            title: std::borrow::Cow<'a, str>,
            stale_after: &'a str,
            days: Option<i64>,
        }
        let list = |kind| {
            r.of(kind)
                .map(|e| JEntry {
                    rel: &e.page.rel,
                    line: e.line,
                    title: e.page.title(),
                    stale_after: &e.value,
                    days: match e.state {
                        st::State::Stale(t) => Some(days(r.at.secs, t.secs)),
                        st::State::Soon(t) => Some(days(t.secs, r.at.secs)),
                        _ => None,
                    },
                })
                .collect::<Vec<_>>()
        };
        let v = Out {
            at: r.at.to_utc_string(),
            within: o.within.as_deref(),
            searched: r.searched,
            excluded: r.excluded,
            exclude: if r.excluded > 0 {
                &cfg.search.exclude
            } else {
                &[]
            },
            paths: &o.paths,
            with_key: r.entries.len(),
            fresh: r.count("fresh"),
            stale: list("stale"),
            soon: list("soon"),
            malformed: list("malformed"),
        };
        let _ = serde_json::to_writer(&mut *out, &v);
        let _ = writeln!(out);
        return Ok(0);
    }
    let mut head = format!(
        "# stale: stale_after のあるページ {}・切れた {}",
        r.entries.len(),
        r.count("stale")
    );
    if let Some(w) = &o.within {
        head.push_str(&format!("・まもなく {}（{w} 以内）", r.count("soon")));
    }
    head.push_str(&format!(
        "・書式の誤り {}（時点 {}）",
        r.count("malformed"),
        r.at.to_utc_string()
    ));
    let _ = writeln!(out, "{head}");
    let mut summary = format!("# 見たページ {}", r.searched);
    if !o.paths.is_empty() {
        summary.push_str(&format!("（--path {} のページだけ）", o.paths.join(", ")));
    }
    if r.excluded > 0 {
        summary.push_str(&format!(
            "、除外 {}: {} — --all で含める",
            r.excluded,
            cfg.search.exclude.join(", ")
        ));
    }
    let _ = writeln!(out, "{summary}");
    let item = |e: &st::Entry<'_>, note: String| {
        format!(
            "{}:{}｜{}｜{}: {}{note}",
            e.page.rel,
            e.line,
            snippet(&e.page.title(), RANGE_SNIPPET),
            st::KEY,
            e.value
        )
    };
    if r.count("stale") > 0 {
        let _ = writeln!(
            out,
            "## 切れた（stale_after を過ぎた。誤りという意味ではなく、もう一度確かめる。期限の古い順）"
        );
        for e in r.of("stale") {
            if let st::State::Stale(t) = e.state {
                let _ = writeln!(
                    out,
                    "{}",
                    item(e, format!("（{} 日前）", days(r.at.secs, t.secs)))
                );
            }
        }
    }
    if r.count("soon") > 0 {
        let _ = writeln!(out, "## まもなく切れる（期限の早い順）");
        for e in r.of("soon") {
            if let st::State::Soon(t) = e.state {
                let _ = writeln!(
                    out,
                    "{}",
                    item(e, format!("（あと {} 日）", days(t.secs, r.at.secs)))
                );
            }
        }
    }
    if r.count("malformed") > 0 {
        let _ = writeln!(
            out,
            "## 書式の誤り（読めない値は新しいものとして扱わない。2026-06-30T00:00:00Z のようなオフセットつきの日時か、2026-06-30 で書き直す）"
        );
        for e in r.of("malformed") {
            let _ = writeln!(out, "{}", item(e, String::new()));
        }
    }
    let _ = writeln!(
        out,
        "# 判定はしない。中身を確かめ、まだ正しければ stale_after を先に延ばす（違っていれば直す）"
    );
    Ok(0)
}

fn drift(o: &DriftOptions, cx: &Context<'_>, out: &mut impl Write) -> Result<u8> {
    use crate::drift::{self as st, Options};
    let kinds = DriftKinds::parse(&o.kinds)?;
    let min_score = match &o.min_score {
        None => None,
        Some(s) => match s.trim().parse::<f64>() {
            Ok(v) if (0.0..=1.0).contains(&v) => Some(v),
            _ => {
                return Err(crate::Error::Query(format!(
                    "--min-score の「{s}」は 0 から 1 までの数として読めない"
                )));
            }
        },
    };
    let cfg = cx.config;
    let r = if kinds.marks {
        st::drift(
            cx.bundle,
            cfg,
            &Options {
                include_all: o.all,
                paths: &o.paths,
                min_score,
            },
        )?
    } else {
        st::DriftResult {
            marks: Vec::new(),
            candidates: Vec::new(),
            searched: 0,
            excluded: 0,
            min_score: min_score.unwrap_or(cfg.drift.min_score),
        }
    };
    let fam = Families::new(cx.bundle, &cfg.families);
    let conclusions = match (&cfg.drift.conclusions, kinds.conclusions) {
        (Some(c), true) => Some(crate::freshness::conclusions(cx.bundle, c, &fam, &o.paths)?),
        _ => None,
    };
    let deps = match (&cfg.drift.deps, kinds.deps) {
        (Some(d), true) => Some(crate::freshness::deps(cx.bundle, d, &o.paths)?),
        _ => None,
    };
    let max = o.max.unwrap_or(cfg.drift.max);
    let shown = if max == 0 {
        r.candidates.len()
    } else {
        r.candidates.len().min(max)
    };
    if o.json {
        print_drift_json(
            &r,
            (&kinds, conclusions.as_ref(), deps.as_ref()),
            cfg,
            &o.paths,
            shown,
            out,
        );
        return Ok(0);
    }
    if kinds.marks {
        print_drift_marks(&r, o, cfg, shown, out);
    }
    if kinds.conclusions {
        match &conclusions {
            Some(c) => print_drift_conclusions(c, out),
            None if kinds.explicit => {
                let _ = writeln!(
                    out,
                    "# 結論の節の検査は設定にないため、しない（[drift.conclusions]）"
                );
            }
            None => {}
        }
    }
    if kinds.deps {
        match &deps {
            Some(d) => print_drift_deps(d, out),
            None if kinds.explicit => {
                let _ = writeln!(out, "# 依存の検査は設定にないため、しない（[drift.deps]）");
            }
            None => {}
        }
    }
    Ok(0)
}

/// drift で調べる種類（`--kind`。空ならすべて）。
struct DriftKinds {
    marks: bool,
    conclusions: bool,
    deps: bool,
    /// `--kind` で挙げたか。
    explicit: bool,
}

impl DriftKinds {
    /// drift の種類の名前。
    const NAMES: [&'static str; 3] = ["marks", "conclusions", "deps"];

    fn parse(kinds: &[String]) -> Result<Self> {
        let names: Vec<&str> = kinds
            .iter()
            .flat_map(|k| k.split(','))
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .collect();
        if let Some(bad) = names.iter().find(|k| !Self::NAMES.contains(k)) {
            return Err(crate::Error::Query(format!(
                "--kind の「{bad}」は知らない種類（{}）",
                Self::NAMES.join("・")
            )));
        }
        let all = names.is_empty();
        Ok(DriftKinds {
            marks: all || names.contains(&"marks"),
            conclusions: all || names.contains(&"conclusions"),
            deps: all || names.contains(&"deps"),
            explicit: !all,
        })
    }

    fn names(&self) -> Vec<&'static str> {
        let on = [self.marks, self.conclusions, self.deps];
        Self::NAMES
            .iter()
            .zip(on)
            .filter(|(_, b)| *b)
            .map(|(n, _)| *n)
            .collect()
    }
}

/// drift の結論の節の検査の結果（テキスト）。
fn print_drift_conclusions(c: &crate::freshness::Conclusions<'_>, out: &mut impl Write) {
    let _ = writeln!(
        out,
        "## 結論の節より新しい節（{} ページ。結論の節のあるページ {}・時点の読めないもの {}）",
        c.newer.len(),
        c.with_heading,
        c.undated.len()
    );
    for n in &c.newer {
        let place = if n.newer_rel == n.rel {
            format!("{} 行目", n.newer_line)
        } else {
            format!("{}:{}", n.newer_rel, n.newer_line)
        };
        let _ = writeln!(
            out,
            "{}:{}｜{} 時点｜{place}「{}」が {}",
            n.rel,
            n.line,
            dates::format(n.as_of),
            snippet(n.heading.trim(), LATEST_SNIPPET),
            dates::format(n.newer)
        );
    }
    for u in &c.undated {
        let _ = writeln!(out, "{}:{}｜時点が読めない", u.rel, u.line);
    }
    if !c.newer.is_empty() || !c.undated.is_empty() {
        let _ = writeln!(
            out,
            "# 判定はしない。新しい節で触れた論点を結論の節と比べ、直したら時点を進める"
        );
    }
}

/// drift の依存の検査の結果（テキスト）。
fn print_drift_deps(d: &crate::freshness::Deps<'_>, out: &mut impl Write) {
    let pages = {
        let mut v: Vec<&str> = d.stale.iter().map(|s| s.from).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    };
    let _ = writeln!(
        out,
        "## 前提が後から変わったページ（{pages} ページ・{} 件。見た依存 {}・先のないもの {}）",
        d.stale.len(),
        d.edges,
        d.missing.len()
    );
    for s in &d.stale {
        let _ = writeln!(
            out,
            "{}｜前提 {}（{}）が {} 日後に更新（{} → {}）",
            s.from,
            s.to,
            s.via,
            s.days,
            dates::format(s.from_at.date),
            dates::format(s.to_at.date)
        );
    }
    for m in &d.missing {
        let _ = writeln!(out, "{}｜{} の先のページがない: {}", m.rel, m.via, m.target);
    }
    if !d.stale.is_empty() {
        let _ = writeln!(
            out,
            "# 判定はしない。前提のページの変更を読み、響くなら直して generated.at を進める"
        );
    }
}

/// drift の印の行の検査の結果（テキスト）。
fn print_drift_marks(
    r: &crate::drift::DriftResult<'_>,
    o: &DriftOptions,
    cfg: &Config,
    shown: usize,
    out: &mut impl Write,
) {
    use crate::drift as st;
    let problems: Vec<&st::Mark<'_>> = r.problems().collect();
    let _ = writeln!(
        out,
        "# drift: 印の行 {}（連鎖の不備 {}）・候補 {}（似ている度合い {:.2} 以上）",
        r.marks.len(),
        problems.len(),
        r.candidates.len(),
        r.min_score
    );
    if cfg.search.timeline.superseded.is_empty() {
        let _ = writeln!(
            out,
            "# 変更の印が設定にないため、候補は探さない（[search.timeline] superseded）"
        );
        return;
    }
    let mut summary = format!("# 見たページ {}", r.searched);
    if !o.paths.is_empty() {
        summary.push_str(&format!(
            "（候補は --path {} のページだけ）",
            o.paths.join(", ")
        ));
    }
    if r.excluded > 0 {
        summary.push_str(&format!(
            "、除外 {}: {} — --all で含める",
            r.excluded,
            cfg.search.exclude.join(", ")
        ));
    }
    let _ = writeln!(out, "{summary}");
    if shown > 0 {
        let _ = writeln!(
            out,
            "## 候補（印のない行のうち、印の行と同じ出典で中身が似ているもの。種類の付いた行が先、似ている順）"
        );
        for c in &r.candidates[..shown] {
            let m = &r.marks[c.mark];
            let mut line = format!(
                "{}:{}｜{}｜{}｜{:.2} ≒ {}:{}",
                c.rel,
                c.line,
                c.kind.unwrap_or("-"),
                snippet(c.text.trim(), RANGE_SNIPPET),
                c.score,
                m.rel,
                m.line
            );
            match m.changed {
                Some(d) => line.push_str(&format!("（{} に変更）", dates::format(d))),
                None => line.push_str("（変更あり）"),
            }
            match m.latest().and_then(|s| s.line.map(|l| (s, l))) {
                Some((s, l)) => line.push_str(&format!(
                    "｜最新: {}:{}（{}）「{}」",
                    s.rel,
                    l.line,
                    dates::format(l.date),
                    snippet(l.text.trim(), LATEST_SNIPPET)
                )),
                None => line.push_str(&format!(
                    "｜最新は不明（{}）",
                    chain_end_reason(m.end, &m.chain)
                )),
            }
            let _ = writeln!(out, "{line}");
        }
        if shown < r.candidates.len() {
            let _ = writeln!(
                out,
                "# ほかの候補 {}（--max で増やす。--path で絞る）",
                r.candidates.len() - shown
            );
        }
    }
    if !problems.is_empty() {
        let _ = writeln!(
            out,
            "## 連鎖の不備（変更の印の行から最新の行まで、たどれないもの）"
        );
        for m in &problems {
            let midway = m.chain.iter().any(|s| s.line.is_some());
            let mut why = chain_end_reason(m.end, &m.chain);
            if midway {
                why = format!("{} 段目の先で切れた: {why}", m.chain.len());
            }
            let _ = writeln!(
                out,
                "{}:{}｜{}｜{why}",
                m.rel,
                m.line,
                snippet(m.text.trim(), RANGE_SNIPPET)
            );
        }
    }
    let _ = writeln!(
        out,
        "# 判定はしない。候補の行と最新の行を読み、古いままなら印を付ける（またはその行を直す）"
    );
}

/// drift の結果を 1 行の JSON で出す。書式は README の「drift の JSON」。
fn print_drift_json(
    r: &crate::drift::DriftResult<'_>,
    (kinds, conclusions, deps): (
        &DriftKinds,
        Option<&crate::freshness::Conclusions<'_>>,
        Option<&crate::freshness::Deps<'_>>,
    ),
    cfg: &Config,
    paths: &[String],
    shown: usize,
    out: &mut impl Write,
) {
    use serde::Serialize;
    #[derive(Serialize)]
    struct JNewer<'a> {
        kind: &'static str,
        rel: &'a str,
        line: usize,
        as_of: String,
        newer: String,
        newer_rel: &'a str,
        newer_line: usize,
        heading: &'a str,
    }
    #[derive(Serialize)]
    struct JUndated<'a> {
        rel: &'a str,
        line: usize,
    }
    #[derive(Serialize)]
    struct JDep<'a> {
        kind: &'static str,
        from: &'a str,
        to: &'a str,
        via: crate::freshness::Via<'a>,
        days: f64,
        from_at: String,
        to_at: String,
    }
    #[derive(Serialize)]
    struct JMissing<'a> {
        rel: &'a str,
        target: &'a str,
        via: crate::freshness::Via<'a>,
    }
    #[derive(Serialize)]
    struct Out<'a> {
        kinds: Vec<&'static str>,
        conclusions: Option<Vec<JNewer<'a>>>,
        undated: Option<Vec<JUndated<'a>>>,
        deps: Option<Vec<JDep<'a>>>,
        missing: Option<Vec<JMissing<'a>>>,
        marks: usize,
        total_candidates: usize,
        searched: usize,
        excluded: usize,
        exclude: &'a [String],
        paths: &'a [String],
        min_score: f64,
        candidates: Vec<JCand<'a>>,
        problems: Vec<JProblem<'a>>,
    }
    #[derive(Serialize)]
    struct JCand<'a> {
        rel: &'a str,
        line: usize,
        date: Option<String>,
        kind: Option<&'a str>,
        text: std::borrow::Cow<'a, str>,
        score: f64,
        superseded: JMark<'a>,
        latest: Option<JLatest<'a>>,
    }
    #[derive(Serialize)]
    struct JMark<'a> {
        rel: &'a str,
        line: usize,
        date: Option<String>,
        changed: Option<String>,
        text: std::borrow::Cow<'a, str>,
    }
    #[derive(Serialize)]
    struct JLatest<'a> {
        date: String,
        rel: &'a str,
        line: usize,
        kind: Option<&'a str>,
        text: std::borrow::Cow<'a, str>,
    }
    #[derive(Serialize)]
    struct JStep<'a> {
        date: Option<String>,
        rel: &'a str,
        line: Option<usize>,
    }
    #[derive(Serialize)]
    struct JProblem<'a> {
        rel: &'a str,
        line: usize,
        text: std::borrow::Cow<'a, str>,
        problem: &'static str,
        chain: Vec<JStep<'a>>,
    }
    let round = |x: f64| (x * 1000.0).round() / 1000.0;
    let v = Out {
        kinds: kinds.names(),
        conclusions: conclusions.map(|c| {
            c.newer
                .iter()
                .map(|n| JNewer {
                    kind: "conclusions",
                    rel: n.rel,
                    line: n.line,
                    as_of: dates::format(n.as_of),
                    newer: dates::format(n.newer),
                    newer_rel: n.newer_rel,
                    newer_line: n.newer_line,
                    heading: n.heading,
                })
                .collect()
        }),
        undated: conclusions.map(|c| {
            c.undated
                .iter()
                .map(|u| JUndated {
                    rel: u.rel,
                    line: u.line,
                })
                .collect()
        }),
        deps: deps.map(|d| {
            d.stale
                .iter()
                .map(|s| JDep {
                    kind: "deps",
                    from: s.from,
                    to: s.to,
                    via: s.via,
                    days: s.days,
                    from_at: s.from_at.to_utc_string(),
                    to_at: s.to_at.to_utc_string(),
                })
                .collect()
        }),
        missing: deps.map(|d| {
            d.missing
                .iter()
                .map(|m| JMissing {
                    rel: m.rel,
                    target: &m.target,
                    via: m.via,
                })
                .collect()
        }),
        marks: r.marks.len(),
        total_candidates: r.candidates.len(),
        searched: r.searched,
        excluded: r.excluded,
        exclude: if r.excluded > 0 {
            &cfg.search.exclude
        } else {
            &[]
        },
        paths,
        min_score: r.min_score,
        candidates: r.candidates[..shown]
            .iter()
            .map(|c| {
                let m = &r.marks[c.mark];
                JCand {
                    rel: c.rel,
                    line: c.line,
                    date: c.date.map(dates::format),
                    kind: c.kind,
                    text: clip(c.text, GrepOptions::MAX_COLUMNS),
                    score: round(c.score),
                    superseded: JMark {
                        rel: m.rel,
                        line: m.line,
                        date: m.date.map(dates::format),
                        changed: m.changed.map(dates::format),
                        text: clip(m.text, GrepOptions::MAX_COLUMNS),
                    },
                    latest: m.latest().and_then(|s| {
                        let l = s.line?;
                        Some(JLatest {
                            date: dates::format(l.date),
                            rel: &s.rel,
                            line: l.line,
                            kind: l.kind,
                            text: clip(l.text, GrepOptions::MAX_COLUMNS),
                        })
                    }),
                }
            })
            .collect(),
        problems: r
            .problems()
            .map(|m| JProblem {
                rel: m.rel,
                line: m.line,
                text: clip(m.text, GrepOptions::MAX_COLUMNS),
                problem: m.end.as_str(),
                chain: m
                    .chain
                    .iter()
                    .map(|s| JStep {
                        date: s.date.map(dates::format),
                        rel: &s.rel,
                        line: s.line.map(|l| l.line),
                    })
                    .collect(),
            })
            .collect(),
    };
    let _ = serde_json::to_writer(&mut *out, &v);
    let _ = writeln!(out);
}

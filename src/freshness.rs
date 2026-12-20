//! 鮮度の検査（`okfast drift` の `conclusions`・`deps`）。判定はせず、候補と理由を返す。
//!
//! - `conclusions`（`[drift.conclusions]`）: 結論の節（表）の時点と、それより後の見出しの日付を比べる。
//!   `[families]` の家族に付随するページの見出しも見る（付随するページそのものは代表のページの側で比べる）
//! - `deps`（`[drift.deps]`）: 前提のページの `generated.at` が、それを前提にするページより `grace_days` を
//!   超えて新しいものを出す。前提は `keys`（このページが前提にするページ）・`reverse`（このページが響くページ）・
//!   `sources`（`resource`・`sources[].resource`）から取る。`deprecated` のページは見直さないので出さない

use std::borrow::Cow;
use std::collections::HashMap;

use crate::bundle::{Bundle, Page};
use crate::config::{AsOf, ConclusionsConfig, DepsConfig};
use crate::dates::{self, Date};
use crate::error::Result;
use crate::families::Families;
use crate::markdown::{PathTarget, resolve_path, split_row};
use crate::selector::compile_globset;
use crate::status::Status;
use crate::timeline::read_mark;

/// 結論の節より新しい節。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newer<'a> {
    /// 結論の節のあるページ。
    pub rel: &'a str,
    /// 結論の節の見出しの行（ファイル上、1 始まり）。
    pub line: usize,
    /// 結論の節の時点。
    pub as_of: Date,
    /// 新しい節の日付。
    pub newer: Date,
    /// 新しい節のあるページ（家族に付随するページのこともある）。
    pub newer_rel: &'a str,
    /// 新しい節の見出しの行（ファイル上、1 始まり）。
    pub newer_line: usize,
    /// 新しい節の見出し。
    pub heading: &'a str,
}

/// 時点の読めない結論の節。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undated<'a> {
    /// ページ。
    pub rel: &'a str,
    /// 結論の節の見出しの行（ファイル上、1 始まり）。
    pub line: usize,
}

/// 結論の節の検査の結果。
#[derive(Debug, Clone, Default)]
pub struct Conclusions<'a> {
    /// 時点より新しい節があるもの（新しい節の日付の新しい順）。
    pub newer: Vec<Newer<'a>>,
    /// 時点の読めないもの。
    pub undated: Vec<Undated<'a>>,
    /// 結論の節を探したページの数。
    pub pages: usize,
    /// 結論の節があったページの数。
    pub with_heading: usize,
}

/// 結論の節を調べる。`paths` が空でなければ、その glob に当たるページだけ。
pub fn conclusions<'a>(
    bundle: &'a Bundle,
    cfg: &ConclusionsConfig,
    fam: &Families<'a>,
    paths: &[String],
) -> Result<Conclusions<'a>> {
    let scope = compile_globset(&cfg.paths)?;
    let only = compile_globset(paths)?;
    let skip: Vec<&str> = cfg
        .skip_headings
        .iter()
        .map(|w| w.trim())
        .filter(|w| !w.is_empty())
        .collect();
    // 時点の書式は空白を除いて照合するので、先に除いておく
    let ways: Vec<Way<'_>> = cfg
        .as_of
        .iter()
        .map(|w| match w {
            AsOf::Pattern(p) => Way::Pattern(p.split_whitespace().collect()),
            AsOf::Column { column } => Way::Column(column),
        })
        .collect();
    // 代表のページ → 家族に付随するページ
    let mut members: HashMap<&str, Vec<&'a Page>> = HashMap::new();
    if !fam.is_empty() {
        for m in &bundle.pages {
            if let Some(r) = fam.rep_of(&m.rel) {
                members.entry(r).or_default().push(m);
            }
        }
    }
    let mut out = Conclusions::default();
    for p in &bundle.pages {
        let rel = p.rel.as_str();
        if (!cfg.paths.is_empty() && !scope.is_match(rel))
            || (!paths.is_empty() && !only.is_match(rel))
            || fam.rep_of(rel).is_some()
        {
            continue;
        }
        out.pages += 1;
        let o = p.outline();
        let Some(hi) = o
            .headings
            .iter()
            .position(|h| h.text.trim_start().starts_with(cfg.heading.as_str()))
        else {
            continue;
        };
        out.with_heading += 1;
        let h = &o.headings[hi];
        let first = p.body_line();
        // 節: 見出しから、同じか上のレベルの次の見出しの手前まで
        let end = o.headings[hi + 1..]
            .iter()
            .find(|x| x.level <= h.level)
            .map_or(usize::MAX, |x| x.line);
        let sec: Vec<&str> = p
            .body()
            .lines()
            .skip(h.line)
            .take(end.saturating_sub(h.line))
            .collect();
        let base = dates::generated_at(p).unwrap_or_else(|| dates::Timestamp::now().date);
        let Some(as_of) = as_of(&sec, &ways, base) else {
            out.undated.push(Undated {
                rel,
                line: first + h.line,
            });
            continue;
        };
        // 節より後の見出しと、家族に付随するページの見出しの日付
        let mut latest: Option<(Date, &'a str, usize, &'a str)> = None;
        let mut scan = |page: &'a Page, from: usize| {
            let o = page.outline();
            for x in o.headings.iter().filter(|x| x.line >= from) {
                if skip.iter().any(|w| x.text.contains(w)) {
                    continue;
                }
                for d in loose_dates(&x.text, as_of) {
                    if latest.is_none_or(|l| d > l.0) {
                        latest = Some((
                            d,
                            page.rel.as_str(),
                            page.body_line() + x.line,
                            x.text.as_str(),
                        ));
                    }
                }
            }
        };
        scan(p, end);
        for &m in members.get(rel).into_iter().flatten() {
            scan(m, 0);
        }
        if let Some((d, newer_rel, newer_line, heading)) = latest {
            if d > as_of {
                out.newer.push(Newer {
                    rel,
                    line: first + h.line,
                    as_of,
                    newer: d,
                    newer_rel,
                    newer_line,
                    heading,
                });
            }
        }
    }
    out.newer
        .sort_by(|a, b| b.newer.cmp(&a.newer).then(a.rel.cmp(b.rel)));
    Ok(out)
}

/// 時点の取り方（[`AsOf`] の書式は空白を除いたもの）。
enum Way<'c> {
    Pattern(String),
    Column(&'c str),
}

/// 結論の節の時点。`as_of` を順に試す。
fn as_of(sec: &[&str], ways: &[Way<'_>], base: Date) -> Option<Date> {
    let mut squeezed = String::new();
    for w in ways {
        let found = match w {
            Way::Pattern(pat) => {
                // 文字の並びの空白は、あってもなくてもよい
                sec.iter().find_map(|l| {
                    squeezed.clear();
                    squeezed.extend(l.split_whitespace());
                    read_mark(pat, &squeezed, None).flatten()
                })
            }
            Way::Column(column) => {
                let mut col: Option<usize> = None;
                let mut best: Option<Date> = None;
                for l in sec {
                    let t = l.trim();
                    if !t.starts_with('|') {
                        col = None;
                        continue;
                    }
                    let cells = split_row(t);
                    match col {
                        None => col = cells.iter().position(|c| c == column),
                        Some(c) => {
                            if cells
                                .iter()
                                .all(|x| x.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
                            {
                                continue;
                            }
                            for d in cells.get(c).map_or(Vec::new(), |x| loose_dates(x, base)) {
                                best = best.max(Some(d));
                            }
                        }
                    }
                }
                best
            }
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// 文字列の中の日付（`YYYY-M-D`・`YYYY/M/D`・`YYYY年M月D日`、年のない `M/D`・`M月D日`）。年のない日付は
/// `base` の年で読み、`base` より 60 日を超えて先なら前の年とする。
pub fn loose_dates(s: &str, base: Date) -> Vec<Date> {
    let c: Vec<char> = s.chars().collect();
    let num = |i: usize, max: usize| -> (u32, usize) {
        let n = c[i..]
            .iter()
            .take(max + 1)
            .take_while(|x| x.is_ascii_digit())
            .count();
        let v = c[i..i + n]
            .iter()
            .fold(0, |v, x| v * 10 + x.to_digit(10).unwrap_or(0));
        (v, n)
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() || (i > 0 && c[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        // 年のある日付
        let (y, yn) = num(i, 4);
        if yn == 4 && matches!(c.get(i + 4), Some('-' | '/' | '年')) {
            let (m, mn) = num(i + 5, 2);
            if (1..=2).contains(&mn) && matches!(c.get(i + 5 + mn), Some('-' | '/' | '月')) {
                let (d, dn) = num(i + 6 + mn, 2);
                if (1..=2).contains(&dn) {
                    if let Some(x) = dates::ymd(y, m, d) {
                        out.push(x);
                    }
                    let mut j = i + 6 + mn + dn;
                    if c.get(j) == Some(&'日') {
                        j += 1;
                    }
                    i = j;
                    continue;
                }
            }
        }
        // 年のない日付（前が : / . でない。後ろが数字・: でない）
        let (m, mn) = num(i, 2);
        let prev_ok = i == 0 || !matches!(c[i - 1], ':' | '/' | '.');
        if prev_ok && (1..=2).contains(&mn) && matches!(c.get(i + mn), Some('/' | '月')) {
            let (d, dn) = num(i + mn + 1, 2);
            let next_bad = c
                .get(i + mn + 1 + dn)
                .is_some_and(|x| x.is_ascii_digit() || *x == ':');
            if (1..=2).contains(&dn) && !next_bad {
                let by = base / 10000;
                let ahead = |y: u32| {
                    dates::days_from_civil(y, m, d)
                        - dates::days_from_civil(by, base / 100 % 100, base % 100)
                };
                let y = if ahead(by) > 60 { by - 1 } else { by };
                if let Some(x) = dates::ymd(y, m, d) {
                    out.push(x);
                }
                i += mn + 1 + dn;
                continue;
            }
        }
        i += mn.max(1);
    }
    out
}

/// 依存をどこでつないだか。表示は `キー`・`出典`・`キー（書いてあるページ から）`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via<'a> {
    /// `keys` のキー。
    Key(&'a str),
    /// `resource`・`sources[].resource`。
    Source,
    /// `reverse` のキーと、それを書いたページ。
    Reverse(&'a str, &'a str),
}

impl std::fmt::Display for Via<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Via::Key(k) => f.write_str(k),
            Via::Source => f.write_str("出典"),
            Via::Reverse(k, rel) => write!(f, "{k}（{rel} から）"),
        }
    }
}

impl serde::Serialize for Via<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// 前提が後から変わったページ。
#[derive(Debug, Clone, PartialEq)]
pub struct Stale<'a> {
    /// 前提にするページ。
    pub from: &'a str,
    /// 前提のページ。
    pub to: &'a str,
    /// どのキーでつないだか（`reverse` のキーなら、書いてあるページも）。
    pub via: Via<'a>,
    /// `from` の `generated.at`。
    pub from_at: dates::Timestamp,
    /// `to` の `generated.at`。
    pub to_at: dates::Timestamp,
    /// 差の日数（小数 1 桁）。
    pub days: f64,
}

/// 先のない依存。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing<'a> {
    /// 値を書いたページ。
    pub rel: &'a str,
    /// 解決したパス（ページがない）。
    pub target: String,
    /// キー。
    pub via: Via<'a>,
}

/// 依存の検査の結果。
#[derive(Debug, Clone, Default)]
pub struct Deps<'a> {
    /// 前提が後から変わったもの（差の大きい順）。
    pub stale: Vec<Stale<'a>>,
    /// 先のない依存。
    pub missing: Vec<Missing<'a>>,
    /// 見た依存の数。
    pub edges: usize,
}

/// ページ間の依存を調べる。`paths` が空でなければ、前提にするページ（`from`）がその glob に当たるものだけ。
pub fn deps<'a>(bundle: &'a Bundle, cfg: &'a DepsConfig, paths: &[String]) -> Result<Deps<'a>> {
    let exclude = compile_globset(&cfg.exclude)?;
    let only = compile_globset(paths)?;
    let wanted = |from: &str, to: &str| -> bool {
        (paths.is_empty() || only.is_match(from)) && !exclude.is_match(to)
    };
    let mut edges: Vec<(&'a str, &'a str, Via<'a>)> = Vec::new();
    let mut out = Deps::default();
    let mut add = |from: &'a str, to: &'a str, via: Via<'a>| {
        if !edges.iter().any(|e| e.0 == from && e.1 == to) {
            edges.push((from, to, via));
        }
    };
    for p in &bundle.pages {
        let rel = p.rel.as_str();
        let fm = p.frontmatter();
        let mut targets: Vec<(Cow<'a, str>, Via<'a>)> = Vec::new();
        for k in &cfg.keys {
            targets.extend(fm.strings(k).into_iter().map(|v| (v, Via::Key(k))));
        }
        if cfg.sources {
            if let Some(v) = fm.string("resource") {
                targets.push((v, Via::Source));
            }
            if let Some(yaml_rust2::Yaml::Array(a)) = fm.get("sources") {
                for s in a {
                    if let Some(v) = s["resource"].as_str() {
                        targets.push((Cow::Borrowed(v), Via::Source));
                    }
                }
            }
        }
        for (v, via) in targets {
            let Some(PathTarget::Bundle(t)) = resolve_path(rel, &v) else {
                continue;
            };
            match bundle.page(&t) {
                Some(b) => add(rel, b.rel.as_str(), via),
                None if (v.trim_end().ends_with(".md") || via != Via::Source)
                    && wanted(rel, &t) =>
                {
                    out.missing.push(Missing {
                        rel,
                        target: t,
                        via,
                    })
                }
                None => {}
            }
        }
        for k in &cfg.reverse {
            for v in fm.strings(k) {
                if let Some(PathTarget::Bundle(t)) = resolve_path(rel, &v) {
                    match bundle.page(&t) {
                        Some(a) => add(a.rel.as_str(), rel, Via::Reverse(k, rel)),
                        None if wanted(&t, rel) => out.missing.push(Missing {
                            rel,
                            target: t,
                            via: Via::Key(k),
                        }),
                        None => {}
                    }
                }
            }
        }
    }
    let grace = cfg.grace_days * 86_400.0;
    for (from, to, via) in edges {
        if !wanted(from, to) {
            continue;
        }
        out.edges += 1;
        let (Some(a), Some(b)) = (bundle.page(from), bundle.page(to)) else {
            continue;
        };
        if Status::of(a) == Status::Deprecated {
            continue;
        }
        let (Some(ta), Some(tb)) = (dates::generated_timestamp(a), dates::generated_timestamp(b))
        else {
            continue;
        };
        let diff = (tb.secs - ta.secs) as f64 + (f64::from(tb.nanos) - f64::from(ta.nanos)) / 1e9;
        if diff > grace {
            out.stale.push(Stale {
                from,
                to,
                via,
                from_at: ta,
                to_at: tb,
                days: (diff / 86_400.0 * 10.0).round() / 10.0,
            });
        }
    }
    out.stale.sort_by(|a, b| {
        b.days
            .total_cmp(&a.days)
            .then(a.from.cmp(b.from))
            .then(a.to.cmp(b.to))
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loose_dates_follow_the_rules() {
        let base = 20_261_220;
        assert_eq!(
            loose_dates("## 2026-11-20 の確認会", base),
            vec![20_261_120]
        );
        assert_eq!(
            loose_dates("## 11/20 のプロト確認会", base),
            vec![20_261_120]
        );
        assert_eq!(
            loose_dates("12月3日と2027年1月5日", base),
            vec![20_261_203, 20_270_105]
        );
        // base より 60 日を超えて先なら前の年
        assert_eq!(loose_dates("12/20 の会", 20_260_105), vec![20_251_220]);
        assert_eq!(loose_dates("3/1 の会", 20_260_105), vec![20_260_301]);
        // 時刻・小数・分数のようなもの
        assert!(loose_dates("10:30/12", base).is_empty());
        assert!(loose_dates("v1.2/3", base).is_empty());
        assert_eq!(loose_dates("1/2/3", base), vec![20_260_102]);
    }
}

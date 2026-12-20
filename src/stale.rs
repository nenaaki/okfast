//! `stale_after`（OKF 0.3 §5.5）を過ぎたページ（`okfast stale`）。
//!
//! - ページが stale なのは `now >= stale_after` のとき。stale は「中身をもう一度確かめる必要がある」の意味で、
//!   誤りという意味ではない
//! - 鮮度は `stale_after` だけから決める（§5.5 の SHOULD）。本文や `generated.at` から推測した候補は
//!   `okfast drift` が出す
//! - 読めない値（§5 の書式でないもの）は、新しいものとして扱わない（§5.5 の MUST NOT）。書式の誤りとして別に出す
//! - null・空の値はキーがないのと同じ（§11.2）

use crate::bundle::{Bundle, Page};
use crate::config::Config;
use crate::dates::{Timestamp, parse_timestamp};
use crate::error::Result;
use crate::selector::compile_globset;
use yaml_rust2::Yaml;

/// frontmatter のキー。
pub const KEY: &str = "stale_after";

/// stale の指定。
#[derive(Debug, Clone)]
pub struct Options<'o> {
    /// どの時点で調べるか。
    pub at: Timestamp,
    /// 0 より大きければ、`at` からこの秒数のうちに切れるページも出す。
    pub within_secs: i64,
    /// 空でなければ、この glob に当たるページだけを見る（`exclude` に当たるページも含める）。
    pub paths: &'o [String],
    /// `[search] exclude` を無視する。
    pub include_all: bool,
}

/// ページの `stale_after` の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// `at >= stale_after`。
    Stale(Timestamp),
    /// まだ切れていないが、`within_secs` のうちに切れる。
    Soon(Timestamp),
    /// まだ切れていない。
    Fresh(Timestamp),
    /// §5 の書式で読めない。新しいものとしては扱わない。
    Malformed,
}

impl State {
    /// JSON の `state` の値。
    pub fn as_str(self) -> &'static str {
        match self {
            State::Stale(_) => "stale",
            State::Soon(_) => "soon",
            State::Fresh(_) => "fresh",
            State::Malformed => "malformed",
        }
    }

    /// 新しいものとして扱ってよいか（切れていない、かつ読めた）。
    pub fn is_fresh(self) -> bool {
        matches!(self, State::Fresh(_) | State::Soon(_))
    }
}

/// `stale_after` を持つ 1 ページ。
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    /// ページ。
    pub page: &'a Page,
    /// `stale_after: ` の行（ファイル上の行番号。見つからなければ 1）。
    pub line: usize,
    /// 書かれたままの値（スカラーでなければ YAML の種類の名前）。
    pub value: String,
    /// 状態。
    pub state: State,
}

/// stale の結果。
#[derive(Debug, Clone)]
pub struct StaleResult<'a> {
    /// 調べた時点。
    pub at: Timestamp,
    /// まもなく切れるとみなす秒数（0 は出さない）。
    pub within_secs: i64,
    /// 見たページの数。
    pub searched: usize,
    /// `[search] exclude` で除いたページの数。
    pub excluded: usize,
    /// `stale_after` を持つページ（見たページのうち）。順は、切れた・まもなく（古い期限が先）、書式の誤り、
    /// 新しいもの（期限の早い順）。同じ期限ならパス順。
    pub entries: Vec<Entry<'a>>,
}

impl<'a> StaleResult<'a> {
    /// 指定した種類の項目。
    pub fn of(&self, kind: &'static str) -> impl Iterator<Item = &Entry<'a>> {
        self.entries
            .iter()
            .filter(move |e| e.state.as_str() == kind)
    }

    /// 指定した種類の数。
    pub fn count(&self, kind: &'static str) -> usize {
        self.of(kind).count()
    }
}

/// ページの `stale_after` の状態を `at` の時点で調べる。キーがない（空の値を含む）なら `None`。
pub fn page_state(page: &Page, at: Timestamp, within_secs: i64) -> Option<State> {
    let v = page.frontmatter().get(KEY)?;
    Some(match v {
        Yaml::String(s) => match parse_timestamp(s) {
            Some(t) if at >= t => State::Stale(t),
            Some(t) if within_secs > 0 && t.secs - at.secs <= within_secs => State::Soon(t),
            Some(t) => State::Fresh(t),
            None => State::Malformed,
        },
        _ => State::Malformed,
    })
}

/// `stale_after` を持つページを調べる。
pub fn stale<'a>(
    bundle: &'a Bundle,
    config: &Config,
    opt: &Options<'_>,
) -> Result<StaleResult<'a>> {
    let exclude = compile_globset(&config.search.exclude)?;
    let paths = compile_globset(opt.paths)?;
    let pages: Vec<&Page> = bundle
        .pages
        .iter()
        .map(|p| &**p)
        .filter(|p| {
            if opt.paths.is_empty() {
                opt.include_all || !exclude.is_match(&p.rel)
            } else {
                paths.is_match(&p.rel)
            }
        })
        .collect();
    let searched = pages.len();
    let excluded = if opt.paths.is_empty() {
        bundle.pages.len() - searched
    } else {
        0
    };
    let mut entries: Vec<Entry<'a>> = pages
        .into_iter()
        .filter_map(|page| {
            let state = page_state(page, opt.at, opt.within_secs)?;
            Some(Entry {
                page,
                line: key_line(page),
                value: raw_value(page),
                state,
            })
        })
        .collect();
    let rank = |s: State| match s {
        State::Stale(t) | State::Soon(t) => (0, Some(t)),
        State::Malformed => (1, None),
        State::Fresh(t) => (2, Some(t)),
    };
    entries.sort_by(|a, b| {
        rank(a.state)
            .cmp(&rank(b.state))
            .then_with(|| a.page.rel.cmp(&b.page.rel))
    });
    Ok(StaleResult {
        at: opt.at,
        within_secs: opt.within_secs,
        searched,
        excluded,
        entries,
    })
}

/// frontmatter の中の `stale_after:` の行番号。
fn key_line(page: &Page) -> usize {
    page.text()
        .lines()
        .take(page.body_line().saturating_sub(1))
        .position(|l| {
            l.strip_prefix(KEY)
                .is_some_and(|r| r.trim_start().starts_with(':'))
        })
        .map_or(1, |i| i + 1)
}

fn raw_value(page: &Page) -> String {
    match page.frontmatter().get(KEY) {
        Some(Yaml::String(s)) | Some(Yaml::Real(s)) => s.clone(),
        Some(Yaml::Integer(i)) => i.to_string(),
        Some(Yaml::Boolean(b)) => b.to_string(),
        Some(Yaml::Array(_)) => "（リスト）".to_string(),
        Some(Yaml::Hash(_)) => "（マッピング）".to_string(),
        _ => String::new(),
    }
}

/// `--within` の値（`30d`・`12h`・`2w`）を秒にする。
pub fn parse_within(s: &str) -> Option<i64> {
    let s = s.trim();
    let (n, unit) = s.split_at(s.len().checked_sub(1)?);
    let n: i64 = n.parse().ok().filter(|n| *n >= 0)?;
    let k = match unit {
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        _ => return None,
    };
    n.checked_mul(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn within() {
        assert_eq!(parse_within("30d"), Some(30 * 86_400));
        assert_eq!(parse_within("12h"), Some(12 * 3600));
        assert_eq!(parse_within("2w"), Some(14 * 86_400));
        assert_eq!(parse_within("0d"), Some(0));
        for bad in ["", "d", "30", "-1d", "1.5d", "3m"] {
            assert_eq!(parse_within(bad), None, "{bad}");
        }
    }
}

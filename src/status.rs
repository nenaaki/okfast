//! ページの状態（OKF 0.3 §5.4 の `status` と `superseded_by`）。
//!
//! - `status` がなければ `stable`。`draft`・`stable`・`deprecated` のほかの値は `stable` ではない
//! - `superseded_by` は `status: deprecated` のときだけ意味を持つパスの欄（§6.2）。置き換え先がまた
//!   `deprecated` なら、その `superseded_by` をたどる

use std::borrow::Cow;
use std::collections::HashMap;

use crate::bundle::{Bundle, Page};
use crate::markdown::{PathTarget, resolve_path};
use crate::timeline::ChainEnd;

/// `status` のキー。
pub const STATUS: &str = "status";
/// `superseded_by` のキー。
pub const SUPERSEDED_BY: &str = "superseded_by";

/// ページの状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status<'a> {
    /// `stable`（`status` がないときも）。
    Stable,
    /// `draft`。
    Draft,
    /// `deprecated`。
    Deprecated,
    /// 一覧にない値（そのまま）。`stable` ではない。
    Other(Cow<'a, str>),
}

impl<'a> Status<'a> {
    /// ページの状態を読む。
    pub fn of(page: &'a Page) -> Status<'a> {
        match page.frontmatter().string(STATUS) {
            None => Status::Stable,
            Some(v) => match v.trim() {
                "stable" => Status::Stable,
                "draft" => Status::Draft,
                "deprecated" => Status::Deprecated,
                _ => Status::Other(v),
            },
        }
    }

    /// 現在の知識ではないか（`deprecated` か一覧にない値）。
    pub fn is_not_current(&self) -> bool {
        matches!(self, Status::Deprecated | Status::Other(_))
    }

    /// 書かれている値（`status` がなければ `None`）。
    pub fn raw(&self) -> Option<&str> {
        match self {
            Status::Stable => None,
            Status::Draft => Some("draft"),
            Status::Deprecated => Some("deprecated"),
            Status::Other(v) => Some(v),
        }
    }
}

/// 置き換え先をたどった結果。
#[derive(Debug, Clone)]
pub struct Replacement<'a> {
    /// たどった置き換え先（直接の置き換え先から順に。リンク切れなら最後は解決したパスで、ページはない）。
    pub chain: Vec<Target<'a>>,
    /// たどるのを止めた理由。`Latest` なら最後が現在の置き換え先。
    pub end: ChainEnd,
}

/// 置き換え先の 1 段。
#[derive(Debug, Clone)]
pub enum Target<'a> {
    /// バンドルの中のページ。
    Page(&'a Page),
    /// ページがない（リンク切れ。解決したパスか、外部の値）。
    Missing(String),
}

impl Target<'_> {
    /// 相対パス（外部なら値そのもの）。
    pub fn rel(&self) -> &str {
        match self {
            Target::Page(p) => &p.rel,
            Target::Missing(s) => s,
        }
    }
}

impl<'a> Replacement<'a> {
    /// 現在の置き換え先（たどり着いたときだけ）。
    pub fn latest(&self) -> Option<&'a Page> {
        match (self.end, self.chain.last()) {
            (ChainEnd::Latest, Some(Target::Page(p))) => Some(p),
            _ => None,
        }
    }
}

/// `deprecated` のページの `superseded_by` を、置き換え先が `deprecated` でなくなるまでたどる（`max` 段まで）。
/// `deprecated` でないか、`superseded_by` がなければ `None`。
pub fn replacement<'a>(bundle: &'a Bundle, page: &Page, max: usize) -> Option<Replacement<'a>> {
    if Status::of(page) != Status::Deprecated {
        return None;
    }
    page.frontmatter().string(SUPERSEDED_BY)?;
    let mut chain: Vec<Target<'a>> = Vec::new();
    let mut seen: Vec<&str> = vec![page.rel.as_str()];
    let mut cur_rel = page.rel.as_str();
    let mut cur_value = page.frontmatter().string(SUPERSEDED_BY);
    loop {
        let Some(v) = cur_value else {
            // deprecated なのに置き換え先がない
            return Some(Replacement {
                chain,
                end: ChainEnd::NoLink,
            });
        };
        if chain.len() >= max.max(1) {
            return Some(Replacement {
                chain,
                end: ChainEnd::Max,
            });
        }
        let next = match resolve_path(cur_rel, &v) {
            Some(PathTarget::Bundle(t)) => bundle.page(&t).ok_or(t),
            Some(PathTarget::External(s)) => Err(s),
            None => Err(v.into_owned()),
        };
        let next = match next {
            Ok(p) => p,
            Err(missing) => {
                chain.push(Target::Missing(missing));
                return Some(Replacement {
                    chain,
                    end: ChainEnd::BrokenLink,
                });
            }
        };
        if seen.contains(&next.rel.as_str()) {
            return Some(Replacement {
                chain,
                end: ChainEnd::Cycle,
            });
        }
        seen.push(next.rel.as_str());
        chain.push(Target::Page(next));
        if Status::of(next) != Status::Deprecated {
            return Some(Replacement {
                chain,
                end: ChainEnd::Latest,
            });
        }
        cur_rel = next.rel.as_str();
        cur_value = next.frontmatter().string(SUPERSEDED_BY);
    }
}

/// 置き換えた前のページを、どのキーで知ったか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackVia<'k> {
    /// 前のページの `superseded_by`（前のページが `deprecated` のときだけ）。
    SupersededBy,
    /// このページの、前のページを指すキー（`[search.status] supersedes_keys`）。
    Key(&'k str),
}

/// 置き換えた前のページ。
#[derive(Debug, Clone, Copy)]
pub struct Back<'a, 'k> {
    /// 前のページ。
    pub page: &'a Page,
    /// 何段さかのぼったか（直接の前が 1）。
    pub depth: usize,
    /// どのキーで知ったか。
    pub via: BackVia<'k>,
}

/// `superseded_by` の逆引き（置き換え先 → 置き換えられた前のページ）。
#[derive(Debug, Default)]
pub struct Predecessors<'a, 'k> {
    map: HashMap<&'a str, Vec<(&'a Page, BackVia<'k>)>>,
}

impl<'a, 'k> Predecessors<'a, 'k> {
    /// バンドル全体から作る。`superseded_by` は `deprecated` のページのものだけを使う（OKF 0.3 §5.4）。
    /// `keys` はバンドル独自の、置き換えた前のページを指すキー（どの状態のページでも使う）。
    pub fn new(bundle: &'a Bundle, keys: &'k [String]) -> Self {
        let mut map: HashMap<&'a str, Vec<(&'a Page, BackVia<'k>)>> = HashMap::new();
        let mut add = |to: &'a str, from: &'a Page, via: BackVia<'k>| {
            if to == from.rel {
                return;
            }
            let v = map.entry(to).or_default();
            if !v.iter().any(|(p, _)| p.rel == from.rel) {
                v.push((from, via));
            }
        };
        for p in &bundle.pages {
            let fm = p.frontmatter();
            if Status::of(p) == Status::Deprecated {
                if let Some(v) = fm.string(SUPERSEDED_BY) {
                    if let Some(PathTarget::Bundle(t)) = resolve_path(&p.rel, &v) {
                        if let Some(to) = bundle.page(&t) {
                            add(to.rel.as_str(), p, BackVia::SupersededBy);
                        }
                    }
                }
            }
            for k in keys {
                for v in fm.strings(k) {
                    if let Some(PathTarget::Bundle(t)) = resolve_path(&p.rel, &v) {
                        if let Some(prev) = bundle.page(&t) {
                            add(p.rel.as_str(), prev, BackVia::Key(k));
                        }
                    }
                }
            }
        }
        for v in map.values_mut() {
            v.sort_by(|a, b| a.0.rel.cmp(&b.0.rel));
        }
        Predecessors { map }
    }

    /// 逆引きが空か。
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `rel` を直接置き換え先とする前のページ（パスの順）。
    pub fn direct(&self, rel: &str) -> &[(&'a Page, BackVia<'k>)] {
        self.map.get(rel).map_or(&[], Vec::as_slice)
    }

    /// `rel` から前のページを `max` 段までさかのぼる（近い段から、同じ段はパスの順）。輪になったページは
    /// 1 度だけ出す。2 つ目は `max` 段で止めたときに、さらに前のページがあるか。
    pub fn chain(&self, rel: &str, max: usize) -> (Vec<Back<'a, 'k>>, bool) {
        let mut out: Vec<Back<'a, 'k>> = Vec::new();
        let mut seen: Vec<&str> = vec![rel];
        let mut frontier: Vec<&str> = vec![rel];
        for depth in 1..=max.max(1) {
            let mut next = Vec::new();
            for r in &frontier {
                for &(p, via) in self.direct(r) {
                    if seen.contains(&p.rel.as_str()) {
                        continue;
                    }
                    seen.push(p.rel.as_str());
                    out.push(Back {
                        page: p,
                        depth,
                        via,
                    });
                    next.push(p.rel.as_str());
                }
            }
            if next.is_empty() {
                return (out, false);
            }
            frontier = next;
        }
        let more = frontier.iter().any(|r| {
            self.direct(r)
                .iter()
                .any(|(p, _)| !seen.contains(&p.rel.as_str()))
        });
        (out, more)
    }
}

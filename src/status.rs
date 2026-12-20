//! ページの状態（OKF 0.3 §5.4 の `status` と `superseded_by`）。
//!
//! - `status` がなければ `stable`。`draft`・`stable`・`deprecated` のほかの値は `stable` ではない
//! - `superseded_by` は `status: deprecated` のときだけ意味を持つパスの欄（§6.2）。置き換え先がまた
//!   `deprecated` なら、その `superseded_by` をたどる

use std::borrow::Cow;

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

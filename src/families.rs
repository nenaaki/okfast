//! ページのまとまり（家族）。
//!
//! 1 つの主題が複数のページにまたがるとき（結論のページと経緯のページなど）、代表のページと付随するページを
//! `[families]` の宣言でつなぐ。
//!
//! - `link_keys`: 代表のページの frontmatter のキー。値（パスの欄。OKF 0.3 §6 の規則で解決する）が指すページは
//!   代表のページに付随する
//! - `suffix`: `<名前><接尾辞>.md` は、同じディレクトリの `<名前>.md` に付随する
//!
//! 付随するページが別のページの代表でもあるときは、いちばん上の代表にまとめる。1 つのページを複数の代表が
//! 指すときは、先に見つけた方（`link_keys` → `suffix`、それぞれページの相対パスの順）を使う。輪になるつなぎは
//! 使わない。

use crate::bundle::Bundle;
use crate::config::FamiliesConfig;
use crate::markdown::{PathTarget, resolve_path};
use std::collections::HashMap;

/// 解決した家族。
#[derive(Debug, Clone, Default)]
pub struct Families<'a> {
    /// 付随するページ → 代表のページ（いちばん上）。
    rep: HashMap<&'a str, &'a str>,
    /// `link_keys` の値でバンドルの中のページに解決できなかったもの（値を書いたページ, 値）。
    pub missing: Vec<(&'a str, String)>,
}

impl<'a> Families<'a> {
    /// バンドルの家族を解決する。宣言がなければ空。
    pub fn new(bundle: &'a Bundle, cfg: &FamiliesConfig) -> Self {
        let mut direct: HashMap<&'a str, &'a str> = HashMap::new();
        let mut missing = Vec::new();
        for p in &bundle.pages {
            for k in &cfg.link_keys {
                for v in p.frontmatter().strings(k) {
                    let target = match resolve_path(&p.rel, &v) {
                        Some(PathTarget::Bundle(t)) => bundle.page(&t),
                        _ => None,
                    };
                    match target {
                        Some(t) if t.rel != p.rel => {
                            direct.entry(t.rel.as_str()).or_insert(p.rel.as_str());
                        }
                        Some(_) => {}
                        None => missing.push((p.rel.as_str(), v.to_string())),
                    }
                }
            }
        }
        for p in &bundle.pages {
            let Some(stem) = p.rel.strip_suffix(".md") else {
                continue;
            };
            for s in cfg.suffix.iter().filter(|s| !s.is_empty()) {
                let Some(base) = stem.strip_suffix(s.as_str()) else {
                    continue;
                };
                if base.is_empty() || base.ends_with('/') {
                    continue;
                }
                if let Some(b) = bundle.page(&format!("{base}.md")) {
                    direct.entry(p.rel.as_str()).or_insert(b.rel.as_str());
                }
            }
        }
        // いちばん上の代表にまとめる（輪になるつなぎは使わない）
        let mut rep = HashMap::with_capacity(direct.len());
        for (&m, &r) in &direct {
            let mut top = r;
            let mut steps = 0;
            while let Some(&up) = direct.get(top) {
                if up == m || steps > direct.len() {
                    top = m;
                    break;
                }
                top = up;
                steps += 1;
            }
            if top != m {
                rep.insert(m, top);
            }
        }
        Families { rep, missing }
    }

    /// 家族が 1 つもないか。
    pub fn is_empty(&self) -> bool {
        self.rep.is_empty()
    }

    /// 付随するページの数。
    pub fn members(&self) -> usize {
        self.rep.len()
    }

    /// 代表のページの数。
    pub fn representatives(&self) -> usize {
        let mut v: Vec<&str> = self.rep.values().copied().collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    }

    /// 付随するページなら代表のページ。
    pub fn rep_of(&self, rel: &str) -> Option<&'a str> {
        self.rep.get(rel).copied()
    }

    /// ページが家族に入っていれば代表のページ（代表のページ自身ならそのページ）。
    pub fn family_of(&self, rel: &'a str) -> Option<&'a str> {
        if let Some(r) = self.rep_of(rel) {
            return Some(r);
        }
        self.rep.values().any(|r| *r == rel).then_some(rel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(name: &str, pages: &[(&str, &str)]) -> (std::path::PathBuf, Bundle) {
        let root =
            std::env::temp_dir().join(format!("okfast-families-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (rel, text) in pages {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let b = Bundle::load(&root).unwrap();
        (root, b)
    }

    #[test]
    fn suffix_and_links() {
        let (root, b) = bundle(
            "links",
            &[
                (
                    "req/a.md",
                    "---\ntype: Req\nx-depends-on: [a_hist.md, /req/c.md, none.md]\n---\n",
                ),
                ("req/a_hist.md", "---\ntype: Req\n---\n"),
                ("req/b.md", "---\ntype: Req\n---\n"),
                ("req/b_経緯.md", "---\ntype: Req\n---\n"),
                ("req/c.md", "---\ntype: Req\n---\n"),
                ("req/c_経緯.md", "---\ntype: Req\n---\n"),
                ("req/d_経緯.md", "---\ntype: Req\n---\n"),
            ],
        );
        let f = Families::new(
            &b,
            &FamiliesConfig {
                link_keys: vec!["x-depends-on".into()],
                suffix: vec!["_経緯".into()],
            },
        );
        assert_eq!(f.rep_of("req/a_hist.md"), Some("req/a.md"));
        assert_eq!(f.rep_of("req/b_経緯.md"), Some("req/b.md"));
        // c は a に付随するので、c の経緯も a にまとめる
        assert_eq!(f.rep_of("req/c.md"), Some("req/a.md"));
        assert_eq!(f.rep_of("req/c_経緯.md"), Some("req/a.md"));
        // 代表のページがない
        assert_eq!(f.rep_of("req/d_経緯.md"), None);
        assert_eq!(f.family_of("req/a.md"), Some("req/a.md"));
        assert_eq!(f.family_of("req/d_経緯.md"), None);
        assert_eq!(f.missing, vec![("req/a.md", "none.md".to_string())]);
        assert_eq!((f.representatives(), f.members()), (2, 4));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cycles_are_ignored() {
        let (root, b) = bundle(
            "cycle",
            &[
                ("a.md", "---\ntype: N\nrel: [b.md]\n---\n"),
                ("b.md", "---\ntype: N\nrel: [a.md]\n---\n"),
            ],
        );
        let f = Families::new(
            &b,
            &FamiliesConfig {
                link_keys: vec!["rel".into()],
                suffix: vec![],
            },
        );
        assert!(f.is_empty(), "{f:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

//! 同じ文の範囲を見分ける（`okfast search` の `[search.sections] merge_same`）。
//!
//! 決定の一覧の行と決定のページの本文、要件のページに写した会議の結論のように、同じ文がいくつかのページに
//! 入ることがある。範囲の当たった行の中身（表の行なら、いちばん長いセル）を正規化し、それがすべて別の範囲の
//! 本文に含まれていれば、その範囲は新しい中身を足さないとみなす。
//!
//! 正規化: 脚注参照を除き、リンクは表示の文字にし、NFKC・小文字にして、文字と数字だけを残す。

use crate::markdown::{cell_text, split_row};
use crate::normalize::fold;

/// 比べる中身の最小の文字数（これより短い行は、見出しや日付だけのことが多いので比べない）。
pub const MIN_UNIT: usize = 10;

/// 行を正規化する。
pub fn normalize(line: &str) -> String {
    fold(&cell_text(line))
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// 当たった行の中身（表の行なら、いちばん長いセル）。正規化して `MIN_UNIT` 文字以上のものだけ。
pub fn units<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        let t = line.trim();
        let u = if t.starts_with('|') {
            split_row(t)
                .iter()
                .map(|c| normalize(c))
                .max_by_key(|c| c.chars().count())
                .unwrap_or_default()
        } else {
            normalize(t)
        };
        if u.chars().count() >= MIN_UNIT && !out.contains(&u) {
            out.push(u);
        }
    }
    out
}

/// 範囲の本文を正規化してつないだもの。
pub fn text<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for l in lines {
        out.push_str(&normalize(l));
        out.push('\n');
    }
    out
}

/// `units` がすべて `text` に含まれるか（`units` が空なら含まれない）。
pub fn covered(units: &[String], text: &str) -> bool {
    !units.is_empty() && units.iter().all(|u| text.contains(u.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_and_body_line_are_the_same() {
        let row = "| 05-29 | 価格の上限を **1 万円**に決めた[^m1] | 定例 #7 | [DEC-1](/decisions/DEC-1.md) |";
        let body = ["## 決定", "価格の上限を 1 万円に決めた。"];
        let u = units([row].into_iter());
        assert_eq!(u, vec!["価格の上限を1万円に決めた".to_string()]);
        assert!(covered(&u, &text(body.into_iter())));
        // 短い行は比べない
        assert!(units(["## 決定"].into_iter()).is_empty());
        assert!(!covered(&[], "何でも"));
        // 違う文
        let other = units(["価格の上限を 2 万円に決めた。"].into_iter());
        assert!(!covered(&other, &text(body.into_iter())));
    }
}

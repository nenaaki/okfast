//! 行の日付の取り出し。
//!
//! OKF 0.3 には本文の日付をどこに書くかの決まりがないので、どこから取るかは設定（`[search.recent] date_sources`）で
//! 宣言させる。日付の書式は `YYYY-MM-DD` と `YYYY/MM/DD`（月・日は 1 桁も可）。表のセルは、日付で始まるときだけ
//! その日付を使い（[`cell_date`]）、年のない日付（`M-D`・`M/D`）はページを書いた日（`generated.at`）の年で読む。
//!
//! frontmatter の時刻のキー（`generated.at`・`stale_after` など）は、OKF 0.3 §5 の書式（RFC 3339 の
//! `date-time` か `full-date`）だけを読む（[`parse_timestamp`]）。

use crate::bundle::Page;
use crate::markdown::{self, footnote_def};
use crate::sections::Outline;
use std::collections::HashMap;

/// 日付（`YYYYMMDD` の整数。大小がそのまま新旧になる）。
pub type Date = u32;

/// ページの本文の各行の日付（使い回すため共有する）。
pub type LineDates = std::sync::Arc<[Option<Date>]>;

/// 日付の取り出し元。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DateSource {
    /// 表のデータ行の 1 列目（と、設定で名前を挙げた列）。セルが日付で始まるときだけ使う（[`cell_date`]）。
    TableRow,
    /// frontmatter のキー（ページの全行に効く）。
    Frontmatter(String),
    /// 行が参照する脚注の本文（出典のパス・題名）。
    FootnoteSource,
    /// 行が属する見出し（祖先を含む）のうち、いちばん近い日付つきのもの。
    Heading,
}

impl DateSource {
    /// 設定の書き方（`table_row`・`frontmatter:<キー>`・`footnote_source`・`heading`）から読む。
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "table_row" => Some(DateSource::TableRow),
            "footnote_source" => Some(DateSource::FootnoteSource),
            "heading" => Some(DateSource::Heading),
            _ => s
                .strip_prefix("frontmatter:")
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(|k| DateSource::Frontmatter(k.to_string())),
        }
    }
}

/// 文字列の中の日付のうち、最も新しいもの。
pub fn newest_in(s: &str) -> Option<Date> {
    dates_in(s).max()
}

/// 文字列の中の日付（現れた順）。前後が数字のもの、ありえない月日は除く。
pub fn dates_in(s: &str) -> impl Iterator<Item = Date> + '_ {
    let b = s.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i + 8 <= b.len() {
            let at = i;
            i += 1;
            if !b[at].is_ascii_digit() || (at > 0 && b[at - 1].is_ascii_digit()) {
                continue;
            }
            if let Some((d, len)) = date_at(&b[at..]) {
                i = at + len;
                return Some(d);
            }
        }
        None
    })
}

/// 文字列全体が日付なら読む（`--since` 用）。
pub fn parse_exact(s: &str) -> Option<Date> {
    let s = s.trim();
    date_at(s.as_bytes())
        .filter(|&(_, len)| len == s.len())
        .map(|(d, _)| d)
}

/// `YYYY-MM-DD` の形にする。
pub fn format(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d / 10000, d / 100 % 100, d % 100)
}

/// 先頭から日付を読む。（日付, 読んだバイト数）。後ろに数字が続くものは除く。
fn date_at(b: &[u8]) -> Option<(Date, usize)> {
    let digits = |from: usize, max: usize| -> (u32, usize) {
        let mut v = 0u32;
        let mut n = 0;
        while n < max && from + n < b.len() && b[from + n].is_ascii_digit() {
            v = v * 10 + u32::from(b[from + n] - b'0');
            n += 1;
        }
        (v, n)
    };
    let (year, n) = digits(0, 4);
    if n != 4 {
        return None;
    }
    let sep = *b.get(4)?;
    if sep != b'-' && sep != b'/' {
        return None;
    }
    let (month, mn) = digits(5, 2);
    if mn == 0 || b.get(5 + mn) != Some(&sep) {
        return None;
    }
    let ds = 6 + mn;
    let (day, dn) = digits(ds, 2);
    let end = ds + dn;
    if dn == 0 || b.get(end).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    Some((ymd(year, month, day)?, end))
}

/// 年・月・日を日付にする。ありえない月日は `None`。
pub(crate) fn ymd(year: u32, month: u32, day: u32) -> Option<Date> {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if year == 0 || day == 0 || day > days {
        return None;
    }
    Some(year * 10000 + month * 100 + day)
}

/// ページを書いた日（OKF 0.3 §5.2 の `generated.at`）。年のない日付の年を決める基準にする。
/// §5 の書式で読めなければ `None`。日付は書かれたとおり（オフセットを UTC に直す前）の日付。
pub fn generated_at(page: &Page) -> Option<Date> {
    generated_timestamp(page).map(|t| t.date)
}

/// ページの `generated.at` の時刻（OKF 0.3 §5 の書式で読めるときだけ）。
pub fn generated_timestamp(page: &Page) -> Option<Timestamp> {
    match page.frontmatter().get_path(&["generated", "at"])? {
        yaml_rust2::Yaml::String(s) => parse_timestamp(s),
        _ => None,
    }
}

/// OKF 0.3 §5 の時刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timestamp {
    /// UTC の 1970-01-01T00:00:00Z からの秒。
    pub secs: i64,
    /// 秒の端数（ナノ秒）。
    pub nanos: u32,
    /// 書かれたとおりの日付（オフセットを UTC に直す前）。
    pub date: Date,
}

impl PartialOrd for Timestamp {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Timestamp {
    /// 時刻の前後（UTC に直した瞬間）で比べる。
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.secs, self.nanos).cmp(&(other.secs, other.nanos))
    }
}

/// OKF 0.3 §5 の時刻を読む。RFC 3339 の `date-time`（オフセット必須。例 `2026-06-30T14:00:00Z`・
/// `2026-06-30T23:00:00+09:00`）か `full-date`（例 `2026-06-30`。その日の UTC の 0 時）だけを読み、
/// ほかの書式（オフセットのない日時・`2026/06/30` など）は `None`。前後の空白は許さない。
pub fn parse_timestamp(s: &str) -> Option<Timestamp> {
    let b = s.as_bytes();
    let num = |from: usize, len: usize| -> Option<u32> {
        let d = b.get(from..from + len)?;
        d.iter()
            .all(u8::is_ascii_digit)
            .then(|| d.iter().fold(0u32, |v, c| v * 10 + u32::from(c - b'0')))
    };
    // full-date: YYYY-MM-DD（桁は固定）
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
        return None;
    }
    let date = ymd(year, month, day)?;
    let days = days_from_civil(year, month, day);
    if b.len() == 10 {
        return Some(Timestamp {
            secs: days * 86_400,
            nanos: 0,
            date,
        });
    }
    // date-time: full-date "T" HH:MM:SS [.frac] (Z | ±HH:MM)
    if !matches!(b.get(10), Some(b'T' | b't'))
        || b.get(13) != Some(&b':')
        || b.get(16) != Some(&b':')
    {
        return None;
    }
    let (h, mi, sec) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    // 秒は閏秒の 60 まで（RFC 3339 §5.6）
    if h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut i = 19;
    let mut nanos = 0u32;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            if i - start < 9 {
                nanos = nanos * 10 + u32::from(b[i] - b'0');
            }
            i += 1;
        }
        if i == start {
            return None;
        }
        for _ in (i - start).min(9)..9 {
            nanos *= 10;
        }
    }
    let offset = match b.get(i)? {
        b'Z' | b'z' if b.len() == i + 1 => 0i64,
        sign @ (b'+' | b'-') if b.len() == i + 6 && b[i + 3] == b':' => {
            let (oh, om) = (num(i + 1, 2)?, num(i + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let o = i64::from(oh * 3600 + om * 60);
            if *sign == b'-' { -o } else { o }
        }
        _ => return None,
    };
    let secs = days * 86_400 + i64::from(h * 3600 + mi * 60 + sec) - offset;
    Some(Timestamp { secs, nanos, date })
}

impl Timestamp {
    /// UTC の秒（と端数）から作る。日付は UTC の日付。
    pub fn from_secs(secs: i64, nanos: u32) -> Self {
        let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
        Timestamp {
            secs,
            nanos,
            date: y * 10000 + m * 100 + d,
        }
    }

    /// 今の時刻。
    pub fn now() -> Self {
        let d = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Self::from_secs(
            i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
            d.subsec_nanos(),
        )
    }

    /// UTC の `YYYY-MM-DDTHH:MM:SSZ`（秒の端数は切り捨てる）。
    pub fn to_utc_string(&self) -> String {
        let (y, m, d) = civil_from_days(self.secs.div_euclid(86_400));
        let t = self.secs.rem_euclid(86_400);
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
            t / 3600,
            t % 3600 / 60,
            t % 60
        )
    }
}

/// 1970-01-01 からの日数を（年, 月, 日）にする（[`days_from_civil`] の逆。0 年より前は 0 年 1 月 1 日にする）。
fn civil_from_days(days: i64) -> (u32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    if y < 0 {
        return (0, 1, 1);
    }
    (
        u32::try_from(y).unwrap_or(u32::MAX),
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// 1970-01-01 からの日数（先発グレゴリオ暦）。
pub(crate) fn days_from_civil(year: u32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 表のセルの日付。セル（前後の空白を除く）が日付で始まるときだけ、その日付を返す。文の途中の日付
/// （「第 6 回は 2027/6/14」など、先の予定のことが多い）は使わない。年のない日付（`M-D`・`M/D`）は、
/// `base`（ページを書いた日）があればその年で読む（[`month_day`]）。
pub fn cell_date(cell: &str, base: Option<Date>) -> Option<Date> {
    let t = cell.trim();
    date_at(t.as_bytes())
        .map(|(d, _)| d)
        .or_else(|| base.and_then(|b| month_day(t, b)))
}

/// 文字列（前後の空白を除く）が年のない日付（`M-D`・`M/D`。月・日は 1〜2 桁）で始まるなら、`base`（ページを
/// 書いた日）の年で読む。日付のすぐ後ろが数字・`-`・`/`・`.`・`:` なら日付としない（`1-2-3`・`10:30` など）。
/// 月が `base` の月より 6 か月を超えて先なら、前の年の話とみなす（1 月に書いたページの「12-20」は前年）。
pub fn month_day(s: &str, base: Date) -> Option<Date> {
    let b = s.trim().as_bytes();
    let digits = |from: usize| -> (u32, usize) {
        let n = b[from.min(b.len())..]
            .iter()
            .take(3)
            .take_while(|c| c.is_ascii_digit())
            .count();
        let v = b[from..from + n]
            .iter()
            .fold(0, |v, &c| v * 10 + u32::from(c - b'0'));
        (v, n)
    };
    let (month, mn) = digits(0);
    if !(1..=2).contains(&mn) || !matches!(b.get(mn), Some(b'-' | b'/')) {
        return None;
    }
    let (day, dn) = digits(mn + 1);
    if !(1..=2).contains(&dn) {
        return None;
    }
    if b.get(mn + 1 + dn)
        .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'/' | b'.' | b':'))
    {
        return None;
    }
    let mut year = base / 10000;
    if month > base / 100 % 100 + 6 {
        year -= 1;
    }
    ymd(year, month, day)
}

/// ページの本文の各行（0 始まり）の日付。`sources` の順に探し、最初に見つかったものを使う。
///
/// `table_columns` は、`table_row` で 1 列目より先に見る列の名前。
pub fn line_dates(
    page: &Page,
    outline: &Outline,
    sources: &[DateSource],
    table_columns: &[String],
) -> Vec<Option<Date>> {
    let ix = page.text_index();
    let body = page.body();
    let n = ix.lines();
    let mut out: Vec<Option<Date>> = vec![None; n];
    for src in sources {
        if out.iter().all(Option::is_some) {
            break;
        }
        match src {
            DateSource::TableRow => {
                let base = generated_at(page);
                let lines = (0..n).map(|i| (i, ix.line(body, i)));
                for t in markdown::tables(lines) {
                    let cols: Vec<usize> = table_columns
                        .iter()
                        .filter_map(|c| t.column(c))
                        .chain(std::iter::once(0))
                        .collect();
                    for row in &t.rows {
                        if out[row.line].is_some() {
                            continue;
                        }
                        out[row.line] = cols
                            .iter()
                            .filter_map(|&c| row.cells.get(c))
                            .find_map(|cell| cell_date(cell, base));
                    }
                }
            }
            DateSource::Frontmatter(key) => {
                if let Some(d) = page.frontmatter().string(key).and_then(|v| newest_in(&v)) {
                    out.iter_mut()
                        .filter(|d| d.is_none())
                        .for_each(|x| *x = Some(d));
                }
            }
            DateSource::FootnoteSource => {
                let mut defs: HashMap<&str, Date> = HashMap::new();
                for i in 0..n {
                    if let Some((id, text)) = footnote_def(ix.line(body, i)) {
                        if let Some(d) = newest_in(text) {
                            defs.insert(id, d);
                        }
                    }
                }
                if defs.is_empty() {
                    continue;
                }
                for (i, slot) in out.iter_mut().enumerate() {
                    if slot.is_some() {
                        continue;
                    }
                    let line = ix.line(body, i);
                    *slot = match footnote_def(line) {
                        Some((id, _)) => defs.get(id).copied(),
                        None => footnote_refs(line)
                            .filter_map(|id| defs.get(id))
                            .max()
                            .copied(),
                    };
                }
            }
            DateSource::Heading => {
                let own: Vec<Option<Date>> = outline
                    .headings
                    .iter()
                    .map(|h| newest_in(&h.text))
                    .collect();
                if own.iter().all(Option::is_none) {
                    continue;
                }
                for s in &outline.sections {
                    let Some(h) = s.heading else { continue };
                    let d = std::iter::successors(Some(h), |&k| outline.headings[k].parent)
                        .find_map(|k| own[k]);
                    if d.is_none() {
                        continue;
                    }
                    // 節の終わりの後ろの空行も同じ見出しに属する
                    let next = outline
                        .sections
                        .iter()
                        .find(|x| x.start > s.start)
                        .map_or(n, |x| x.start);
                    out[s.start..next]
                        .iter_mut()
                        .filter(|x| x.is_none())
                        .for_each(|x| *x = d);
                }
            }
        }
    }
    out
}

/// [`line_dates`] を、ページごとに覚えて使い回す（取り方が同じ間だけ）。ページは読み直すと作り直されるので、
/// 本文の変更で古い日付が残ることはない。
pub fn cached_line_dates(
    page: &Page,
    sources: &[DateSource],
    table_columns: &[String],
) -> LineDates {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    sources.hash(&mut h);
    table_columns.hash(&mut h);
    page.cached_dates(h.finish(), || {
        line_dates(page, page.outline(), sources, table_columns)
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle::Bundle;

    #[test]
    fn parse_dates() {
        assert_eq!(parse_exact("2026-03-02"), Some(20260302));
        assert_eq!(parse_exact("2026/3/2"), Some(20260302));
        assert_eq!(parse_exact("2026-3/2"), None);
        assert_eq!(parse_exact("2026-02-29"), None);
        assert_eq!(parse_exact("2024-02-29"), Some(20240229));
        assert_eq!(parse_exact("2026-13-01"), None);
        assert_eq!(parse_exact("2026-03"), None);
        assert_eq!(parse_exact("2026-03-02x"), None);
        let found: Vec<Date> =
            dates_in("12026-01-01 と 2026-01-015 と meetings/2026-01-15-kickoff.md、2025/12/1")
                .collect();
        assert_eq!(found, vec![20260115, 20251201]);
        assert_eq!(newest_in("2025-01-01 → 2026-02-03"), Some(20260203));
        assert_eq!(format(20260302), "2026-03-02");
        assert_eq!(
            DateSource::parse("frontmatter:date"),
            Some(DateSource::Frontmatter("date".into()))
        );
        assert_eq!(DateSource::parse("frontmatter:"), None);
        assert_eq!(DateSource::parse("tablerow"), None);
    }

    fn page_dates(text: &str, sources: &[DateSource], cols: &[String]) -> Vec<Option<Date>> {
        let root = std::env::temp_dir().join(format!(
            "okfast-dates-{}-{}",
            std::process::id(),
            text.len()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("p.md"), text).unwrap();
        let b = Bundle::load(&root).unwrap();
        let p = &b.pages[0];
        let o = Outline::build(p.body(), p.text_index());
        let d = line_dates(p, &o, sources, cols);
        let _ = std::fs::remove_dir_all(&root);
        d
    }

    #[test]
    fn sources_in_order() {
        let text = "---\ntype: Log\ndate: 2026-01-01\n---\n\
# 2026-04-01 定例\n\
## 議題\n\
価格を決めた[^1]\n\
| 日 | 内容 | 記録日 |\n\
|---|---|---|\n\
| 2026-03-02 | 改定 | 2026-03-05 |\n\
| — | なし | |\n\
# 別の節\n\
本文\n\
[^1]: meetings/2026-02-10-review.md\n";
        let all = [
            DateSource::TableRow,
            DateSource::FootnoteSource,
            DateSource::Heading,
            DateSource::Frontmatter("date".into()),
        ];
        let d = page_dates(text, &all, &[]);
        assert_eq!(d[0], Some(20260401)); // 見出しそのもの
        assert_eq!(d[1], Some(20260401)); // 祖先の見出し
        assert_eq!(d[2], Some(20260210)); // 脚注が見出しより先
        assert_eq!(d[5], Some(20260302)); // 表の 1 列目
        assert_eq!(d[6], Some(20260401)); // 表の 1 列目が日付でない → 見出し
        assert_eq!(d[8], Some(20260101)); // frontmatter
        assert_eq!(d[9], Some(20260210)); // 脚注の定義そのもの
        let d = page_dates(text, &[DateSource::TableRow], &["記録日".to_string()]);
        assert_eq!(d[5], Some(20260305));
        assert_eq!(d[0], None);
        let d = page_dates(text, &[], &[]);
        assert!(d.iter().all(Option::is_none));
    }
    #[test]
    fn month_day_uses_generated_year() {
        assert_eq!(month_day("04-08", 20261123), Some(20260408));
        assert_eq!(month_day(" 11/20 ", 20261123), Some(20261120));
        assert_eq!(month_day("12-30", 20261123), Some(20261230)); // 先の予定も同じ年
        assert_eq!(month_day("12-20", 20270110), Some(20261220)); // 1 月に書いた 12 月は前年
        assert_eq!(month_day("7/1", 20270110), Some(20270701)); // 6 か月先までは同じ年
        assert_eq!(month_day("8/1", 20270110), Some(20260801));
        assert_eq!(month_day("2-29", 20261123), None);
        assert_eq!(month_day("2-29", 20241123), Some(20240229));
        for s in [
            "13-01",
            "1-2-3",
            "123-4",
            "4-",
            "a-1",
            "1.5",
            "2026-04-08",
            "10:30",
            "1/2/3",
            "4-100",
        ] {
            assert_eq!(month_day(s, 20261123), None, "{s}");
        }
        assert_eq!(month_day("11/20（木）", 20261123), Some(20261120));
        assert_eq!(month_day("11-20 定例", 20261123), Some(20261120));

        // セルは日付で始まるときだけ。文の途中の日付（先の予定）は使わない
        assert_eq!(cell_date("2026-03-02", None), Some(20260302));
        assert_eq!(cell_date(" 2026/3/2（月）", None), Some(20260302));
        assert_eq!(
            cell_date("2026-03-02 → 2027-01-01 に延期", None),
            Some(20260302)
        );
        assert_eq!(cell_date("第 6 回は 2027/6/14", None), None);
        assert_eq!(cell_date("11/20", None), None);
        assert_eq!(cell_date("11/20", Some(20261123)), Some(20261120));

        let text = "---\ntype: Log\ngenerated: { by: human:someone, at: 2027-01-10T09:00:00Z }\n---\n\
| 日 | 内容 |\n\
|---|---|\n\
| 12-20 | 前年の話 |\n\
| 01-05 | 今年の話 |\n\
| 2026-03-02 | 年あり |\n\
| 1 月 5 日 | 読まない |\n\
| 予定は 2027-06-14 | 読まない |\n";
        let d = page_dates(text, &[DateSource::TableRow], &[]);
        assert_eq!(d[2], Some(20261220));
        assert_eq!(d[3], Some(20270105));
        assert_eq!(d[4], Some(20260302));
        assert_eq!(d[5], None);
        assert_eq!(d[6], None);
        // generated.at がなければ年のない日付は読まない
        let d = page_dates(
            "---\ntype: Log\n---\n| 日 | 内容 |\n|---|---|\n| 12-20 | 話 |\n",
            &[DateSource::TableRow],
            &[],
        );
        assert_eq!(d[2], None);
    }

    #[test]
    fn timestamps() {
        let t = |s| parse_timestamp(s);
        assert_eq!(t("1970-01-01").map(|x| x.secs), Some(0));
        assert_eq!(t("2026-06-30").map(|x| x.secs), Some(1_782_777_600));
        assert_eq!(t("2026-06-30T00:00:00Z"), t("2026-06-30"));
        // オフセットは UTC に直して比べる。日付は書かれたとおり
        let jst = t("2026-07-01T09:00:00+09:00").unwrap();
        assert_eq!(jst.secs, t("2026-07-01T00:00:00Z").unwrap().secs);
        assert_eq!(jst.date, 20260701);
        assert_eq!(
            t("2026-06-30T19:00:00-05:00").unwrap().secs,
            t("2026-07-01T00:00:00z").unwrap().secs
        );
        let x = t("2026-07-01T09:30:05+09:00").unwrap();
        assert_eq!(x.to_utc_string(), "2026-07-01T00:30:05Z");
        assert_eq!(Timestamp::from_secs(x.secs, 0).date, 20260701);
        assert_eq!(
            Timestamp::from_secs(t("2024-02-29").unwrap().secs - 1, 0).to_utc_string(),
            "2024-02-28T23:59:59Z"
        );
        let f = t("2026-06-30T14:00:00.25Z").unwrap();
        assert_eq!(f.nanos, 250_000_000);
        assert!(f > t("2026-06-30T14:00:00Z").unwrap());
        assert_eq!(t("2024-02-29").map(|x| x.date), Some(20240229));
        // ほかの書式は読まない（§5）
        for bad in [
            "2026-06-30T14:00:00",
            "2026/06/30",
            "2026-6-30",
            "2023-02-29",
            "2026-06-30 14:00:00Z",
            " 2026-06-30",
            "2026-06-30T24:00:00Z",
            "2026-06-30T14:00:00+0900",
            "2026-06-30T14:00:00.Z",
            "2026-06-30Z",
        ] {
            assert_eq!(t(bad), None, "{bad}");
        }
    }

    #[test]
    fn cache_follows_sources() {
        let root = std::env::temp_dir().join(format!("okfast-dates-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("p.md"),
            "---\ntype: Log\ndate: 2026-01-01\n---\n# 2026-04-01 定例\n本文\n",
        )
        .unwrap();
        let b = Bundle::load(&root).unwrap();
        let p = &b.pages[0];
        let h = cached_line_dates(p, &[DateSource::Heading], &[]);
        assert_eq!(h[1], Some(20260401));
        let f = cached_line_dates(p, &[DateSource::Frontmatter("date".into())], &[]);
        assert_eq!(f[1], Some(20260101));
        let again = cached_line_dates(p, &[DateSource::Frontmatter("date".into())], &[]);
        assert!(std::sync::Arc::ptr_eq(&f, &again));
        let _ = std::fs::remove_dir_all(&root);
    }
}

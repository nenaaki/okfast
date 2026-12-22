//! 設定（okfast.toml）の確かめ。`okfast config check` の中身。
//!
//! 設定が文法として正しくても、当たるページがない・列名が違う、といった誤りは黙って辞書が空になるだけになる。
//! 取り出しの内訳から、何が当たって何が当たらなかったかと、直し方の手がかりを返す。

use crate::aliases::{BuildReport, Dictionary};
use crate::bundle::Bundle;
use crate::config::{Config, TopicIdf};
use crate::dates;
use crate::error::Result;
use crate::markdown;
use crate::normalize::{fold, is_short};
use crate::selector::compile_glob;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// 所見の重さ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// 情報。
    Info,
    /// 設定で直すもの（`config check` の終了コードを 1 にする）。
    Warn,
    /// 辞書の中身について、利用者に確かめるもの（意図どおりのこともある。終了コードには影響しない）。
    Content,
}

/// 1 つの所見。
#[derive(Debug, Clone)]
pub struct Finding {
    /// 重さ。
    pub level: Level,
    /// 内容。
    pub message: String,
}

/// 設定の節ごとの所見。
#[derive(Debug, Clone)]
pub struct Section {
    /// 節の見出し（例: `[[aliases.table]] #1`）。
    pub title: String,
    /// 所見。
    pub findings: Vec<Finding>,
}

/// 確かめの結果。
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// 節ごとの所見。
    pub sections: Vec<Section>,
}

impl Report {
    /// 設定で直す警告の数。
    pub fn warnings(&self) -> usize {
        self.count(Level::Warn)
    }

    /// 辞書の中身についての所見の数。
    pub fn content_notes(&self) -> usize {
        self.count(Level::Content)
    }

    fn count(&self, level: Level) -> usize {
        self.sections
            .iter()
            .flat_map(|s| &s.findings)
            .filter(|f| f.level == level)
            .count()
    }
}

struct SectionBuilder(Section);

impl SectionBuilder {
    fn new(title: impl Into<String>) -> Self {
        SectionBuilder(Section {
            title: title.into(),
            findings: Vec::new(),
        })
    }
    fn info(&mut self, m: impl Into<String>) {
        self.0.findings.push(Finding {
            level: Level::Info,
            message: m.into(),
        });
    }
    fn content(&mut self, m: impl Into<String>) {
        self.0.findings.push(Finding {
            level: Level::Content,
            message: m.into(),
        });
    }
    fn warn(&mut self, m: impl Into<String>) {
        self.0.findings.push(Finding {
            level: Level::Warn,
            message: m.into(),
        });
    }
}

const LIST_MAX: usize = 5;
/// これより長い呼び名は警告する（文字数）。
const LONG_NAME: usize = 20;

fn list<T: AsRef<str>>(items: &[T]) -> String {
    let mut s = items
        .iter()
        .take(LIST_MAX)
        .map(|x| x.as_ref().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > LIST_MAX {
        s.push_str(&format!(" ほか {} 件", items.len() - LIST_MAX));
    }
    s
}

/// 設定をバンドルに当てて確かめる。
pub fn check(bundle: &Bundle, config: &Config, config_path: Option<&Path>) -> Result<Report> {
    let mut report = Report::default();
    let (dict, build) = Dictionary::build_with_report(bundle, &config.aliases)?;

    let mut head = SectionBuilder::new("設定");
    match config_path {
        Some(p) => head.info(format!("設定ファイル: {}", p.display())),
        None => head.warn(
            "設定ファイルがない（<bundle>/okfast.toml も --config もない）。`okfast config init` で下書きを作れる",
        ),
    }
    head.info(format!("バンドル: {} ページ", bundle.pages.len()));
    check_bundle(bundle, &mut head)?;
    if config.aliases.table.is_empty() && config.aliases.frontmatter.is_empty() {
        head.warn("同義語の取り出し元（[[aliases.table]] か [[aliases.frontmatter]]）がない。言い換えはしない");
    }
    report.sections.push(head.0);

    check_tables(bundle, config, &dict, &build, &mut report);
    check_frontmatter(bundle, config, &build, &mut report);
    check_dictionary(&dict, config, &mut report);
    check_search(bundle, config, &mut report)?;
    check_search_ranges(bundle, config, &mut report)?;
    check_drift(bundle, config, &mut report)?;
    check_families(bundle, config, &mut report);
    Ok(report)
}

/// バンドルの版（OKF 0.3 §8.1）と、概念として読まない `.md`（§3.2）。
fn check_bundle(bundle: &Bundle, head: &mut SectionBuilder) -> Result<()> {
    let meta = crate::bundle::read_meta(&bundle.root)?;
    match (&meta.error, &meta.okf_version) {
        (Some(e), _) => head.content(format!("index.md の frontmatter が読めない: {e}")),
        (None, Some(v)) if v == crate::OKF_VERSION => head.info(format!("okf_version: {v}")),
        (None, Some(v)) => head.content(format!(
            "okf_version: {v}（okfast は OKF {} として読む。v0.2 以前の読み方の互換はない）",
            crate::OKF_VERSION
        )),
        (None, None) => head.info(format!(
            "okf_version の宣言がない（index.md の frontmatter）。OKF {} として読む",
            crate::OKF_VERSION
        )),
    }
    let mut no_fm = Vec::new();
    let mut no_type = Vec::new();
    let mut broken = Vec::new();
    for p in &bundle.skipped {
        match p.frontmatter_error() {
            Some(e) => broken.push(format!("{}（{e}）", p.rel)),
            None if p.frontmatter().is_present() => no_type.push(p.rel.as_str()),
            None => no_fm.push(p.rel.as_str()),
        }
    }
    if !no_type.is_empty() {
        head.content(format!(
            "type のない .md は概念ではないので読まない（OKF 0.3 §3.2）: {} 件。{}",
            no_type.len(),
            list(&no_type)
        ));
    }
    if !no_fm.is_empty() {
        head.content(format!(
            "frontmatter のない .md は概念ではないので読まない（OKF 0.3 §3.2）: {} 件。{}",
            no_fm.len(),
            list(&no_fm)
        ));
    }
    if !broken.is_empty() {
        head.content(format!(
            "frontmatter が YAML のマッピングとして読めないので読まない .md: {} 件。{}",
            broken.len(),
            list(&broken)
        ));
    }
    Ok(())
}

fn check_tables(
    bundle: &Bundle,
    config: &Config,
    dict: &Dictionary,
    build: &BuildReport,
    report: &mut Report,
) {
    for (i, (src, r)) in config.aliases.table.iter().zip(&build.tables).enumerate() {
        let mut s = SectionBuilder::new(format!(
            "[[aliases.table]] #{}  pages = {}",
            i + 1,
            r.selector
        ));
        let needed = src.required_columns();

        if r.matched.is_empty() {
            s.warn("当たるページがない");
            let hint = pages_with_columns(bundle, &needed);
            if hint.is_empty() {
                s.info(format!(
                    "列「{}」を持つ表は、バンドルのどこにもない",
                    needed.join("」と「")
                ));
                for col in &needed {
                    let near = similar_headers(bundle, col);
                    if !near.is_empty() {
                        s.info(format!("  「{col}」に似た見出し: {}", list(&near)));
                    }
                }
            } else {
                s.info(format!(
                    "列「{}」を持つ表があるページ: {}",
                    needed.join("」と「"),
                    list(&hint)
                ));
            }
        } else {
            s.info(format!(
                "当たったページ: {}（{}）",
                r.matched.len(),
                list(&r.matched)
            ));
        }
        if !r.untrusted.is_empty() {
            let key = config.aliases.trust.as_ref().map_or("", |t| t.key.as_str());
            s.warn(format!(
                "[aliases.trust] で除いたページ（{key} が許す値でない、またはキーがない）: {}",
                list(&r.untrusted)
            ));
        }

        for p in &r.pages {
            if p.used == 0 {
                if p.tables == 0 {
                    s.warn(format!("{}: 表がない", p.page));
                } else {
                    s.warn(format!(
                        "{}: 列「{}」を持つ表がない（表 {} 個）",
                        p.page,
                        needed.join("」と「"),
                        p.tables
                    ));
                    let mut seen: Vec<&Vec<String>> = Vec::new();
                    for (line, h) in &p.unused_headers {
                        if !seen.contains(&h) {
                            seen.push(h);
                            s.info(format!("  行 {line} の表の見出し: {}", h.join(" | ")));
                        }
                        if seen.len() >= 3 {
                            break;
                        }
                    }
                }
                continue;
            }
            s.info(format!(
                "{}: 表 {}/{} 個を使用、概念 {}",
                p.page, p.used, p.tables, p.groups
            ));
            for c in &p.missing_conditional {
                s.warn(format!("{}: 条件付きの列「{c}」が、使った表にない", p.page));
            }
            if p.missing_boost {
                s.warn(format!(
                    "{}: boost の列「{}」が、使った表にない",
                    p.page,
                    src.boost_columns().join("」「")
                ));
            }
        }

        let groups = &dict.groups()[r.groups.clone()];
        if !groups.is_empty() {
            s.info(format!("概念: {}", groups.len()));
            for g in groups.iter().filter(|g| g.names.len() > 1).take(2) {
                s.info(format!(
                    "  例: {} → {}（{}）",
                    g.concept.as_deref().unwrap_or(&g.names[0]),
                    g.names.join("、"),
                    g.origin
                ));
            }
            let no_names = groups.iter().filter(|g| g.names.is_empty()).count();
            if no_names > 0 {
                s.info(format!(
                    "呼び名の列が空の行: {no_names}（概念名だけでは言い換えない）"
                ));
            }
            let broken: Vec<String> = groups
                .iter()
                .flat_map(|g| {
                    g.boost
                        .iter()
                        .filter(|b| bundle.page(b).is_none())
                        .map(move |b| format!("{b}（行 {}）", g.origin.line))
                })
                .collect();
            if !broken.is_empty() {
                s.content(format!(
                    "主題のページのリンク切れ {}: {}",
                    broken.len(),
                    list(&broken)
                ));
            }
        }

        for (c, &w) in src.conditional.iter().zip(&r.whens) {
            let sel = &dict.whens()[w];
            let n = bundle
                .pages
                .iter()
                .filter(|p| sel.matches(&p.rel, p.frontmatter()))
                .count();
            if n == 0 {
                s.warn(format!(
                    "条件付きの列「{}」の when（{}）に当たるページがない。この列は使われない",
                    c.column,
                    sel.description()
                ));
            } else {
                s.info(format!(
                    "条件付きの列「{}」は {} ページ（{}）でだけ使う",
                    c.column,
                    n,
                    sel.description()
                ));
            }
        }
        report.sections.push(s.0);
    }
}

/// 表の見出しのうち、`col` に似たもの（正規化して一方が他方を含むか、編集距離 2 以下）。
fn similar_headers(bundle: &Bundle, col: &str) -> Vec<String> {
    let want = fold(col);
    let mut out: Vec<String> = Vec::new();
    for p in &bundle.pages {
        for t in markdown::tables(p.body_lines()) {
            for h in &t.header {
                let f = fold(h);
                let near = !f.is_empty()
                    && f != want
                    && (f.contains(&want) || want.contains(&f) || edit_distance(&f, &want) <= 2);
                if near && !out.contains(h) {
                    out.push(h.clone());
                }
            }
        }
    }
    out
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

fn pages_with_columns(bundle: &Bundle, cols: &[String]) -> Vec<String> {
    bundle
        .pages
        .iter()
        .filter(|p| {
            markdown::tables(p.body_lines())
                .iter()
                .any(|t| cols.iter().all(|c| t.column(c).is_some()))
        })
        .map(|p| p.rel.clone())
        .collect()
}

fn check_frontmatter(bundle: &Bundle, config: &Config, build: &BuildReport, report: &mut Report) {
    for (i, (src, r)) in config
        .aliases
        .frontmatter
        .iter()
        .zip(&build.frontmatter)
        .enumerate()
    {
        let mut s = SectionBuilder::new(format!(
            "[[aliases.frontmatter]] #{}  keys = [{}]  pages = {}",
            i + 1,
            src.keys.join(", "),
            r.selector
        ));
        s.info(format!("選び方に当たったページ: {}", r.matched));
        if r.with_keys.is_empty() && r.untrusted.is_empty() {
            s.warn(format!("キー {} を持つページがない", src.keys.join("・")));
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for p in &bundle.pages {
                for k in p.frontmatter().keys() {
                    if p.frontmatter().is_string_list(k) {
                        *counts.entry(k.to_string()).or_default() += 1;
                    }
                }
            }
            let mut v: Vec<(String, usize)> = counts.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            if !v.is_empty() {
                let shown: Vec<String> = v.iter().map(|(k, n)| format!("{k}({n})")).collect();
                s.info(format!(
                    "値が文字列の配列のキー（ページ数）: {}",
                    list(&shown)
                ));
            }
        } else {
            s.info(format!(
                "キーを持つページ: {}（{}）",
                r.with_keys.len(),
                list(&r.with_keys)
            ));
        }
        if !r.untrusted.is_empty() {
            s.warn(format!(
                "[aliases.trust] で除いたページ: {}",
                list(&r.untrusted)
            ));
        }
        report.sections.push(s.0);
    }
}

fn check_dictionary(dict: &Dictionary, config: &Config, report: &mut Report) {
    if dict.is_empty() && config.aliases.table.is_empty() && config.aliases.frontmatter.is_empty() {
        return;
    }
    let mut s = SectionBuilder::new("辞書全体");
    s.info(format!(
        "概念: {}、取り出し元のページ: {}",
        dict.len(),
        dict.source_pages.len()
    ));
    if dict.is_empty() {
        s.warn("辞書が空。上の節の警告を直す");
    }

    // 同じ語が複数の概念にあると、言い換えが両方に広がる
    let mut ambiguous: Vec<String> = dict
        .index()
        .iter()
        .filter(|(_, ids)| ids.len() > 1)
        .map(|(key, ids)| {
            let g = &dict.groups()[ids[0]];
            let name = g
                .names
                .iter()
                .chain(&g.concept)
                .find(|n| fold(n) == *key)
                .cloned()
                .unwrap_or_else(|| key.clone());
            let mut at: Vec<String> = ids
                .iter()
                .take(3)
                .map(|&i| dict.groups()[i].origin.to_string())
                .collect();
            if ids.len() > 3 {
                at.push(format!("ほか {} 行", ids.len() - 3));
            }
            format!("「{name}」({})", at.join(" と "))
        })
        .collect();
    ambiguous.sort();
    if !ambiguous.is_empty() {
        s.content(format!(
            "複数の概念にある語 {}（言い換えがすべての概念に広がる。同じものを別の行に書いているだけなら問題ない。別のものなら辞書を直す）: {}",
            ambiguous.len(),
            list(&ambiguous)
        ));
    }

    // 説明文が呼び名の列に入っていると、検索でまず当たらない語になる
    let mut long: Vec<String> = dict
        .groups()
        .iter()
        .flat_map(|g| g.names.iter().map(move |n| (n, &g.origin)))
        .filter(|(n, _)| n.chars().count() > LONG_NAME)
        .map(|(n, o)| {
            let head: String = n.chars().take(LONG_NAME).collect();
            format!("「{head}…」({o})")
        })
        .collect();
    long.dedup();
    if !long.is_empty() {
        s.content(format!(
            "{LONG_NAME} 文字を超える呼び名 {}（説明文や注記が入っていないか。括弧の注記なら設定の strip_notes で外せる）: {}",
            long.len(),
            list(&long)
        ));
    }

    let short_max = config.aliases.matching.short_max;
    let mut short: Vec<String> = dict
        .groups()
        .iter()
        .flat_map(|g| &g.names)
        .filter(|n| is_short(n, short_max))
        .cloned()
        .collect();
    short.sort();
    short.dedup();
    if !short.is_empty() {
        s.info(format!(
            "短い語 {}（{short_max} 文字以下。大文字小文字を区別し単語として当てる。ほかの意味でも当たりやすい）: {}",
            short.len(),
            list(&short)
        ));
    }
    report.sections.push(s.0);
}

fn check_search(bundle: &Bundle, config: &Config, report: &mut Report) -> Result<()> {
    if config.search.exclude.is_empty() {
        return Ok(());
    }
    let mut s = SectionBuilder::new("[search]");
    let mut total: HashMap<&str, ()> = HashMap::new();
    for pat in &config.search.exclude {
        let g = compile_glob(pat)?.compile_matcher();
        let hits: Vec<&str> = bundle
            .pages
            .iter()
            .filter(|p| g.is_match(&p.rel))
            .map(|p| p.rel.as_str())
            .collect();
        if hits.is_empty() {
            s.warn(format!("exclude「{pat}」に当たるページがない"));
        } else {
            s.info(format!("exclude「{pat}」: {} ページ", hits.len()));
        }
        for h in hits {
            total.insert(h, ());
        }
    }
    s.info(format!(
        "既定の検索対象: {} ページ（除外 {}。--all で含める）",
        bundle.pages.len() - total.len(),
        total.len()
    ));
    report.sections.push(s.0);
    Ok(())
}

/// `okfast search` の設定（show_keys・topic_keys・[search.recent]・[search.must_read]）を確かめる。
fn check_search_ranges(bundle: &Bundle, config: &Config, report: &mut Report) -> Result<()> {
    let sc = &config.search;
    let recent = &sc.recent;
    let must = &sc.must_read;

    {
        let mut s = SectionBuilder::new(format!(
            "[search] topic_keys = [{}]・topic_idf = {}",
            sc.topic_keys.join(", "),
            match sc.topic_idf {
                TopicIdf::Lines => "lines",
                TopicIdf::Pages => "pages",
            }
        ));
        if sc.topic_keys.is_empty() {
            s.info("主題のページは辞書の boost だけで決める");
        }
        for k in &sc.topic_keys {
            let n = bundle
                .pages
                .iter()
                .filter(|p| !p.frontmatter().strings(k).is_empty())
                .count();
            if n == 0 && k != "title" {
                s.warn(format!("キー {k} を持つページがない"));
            } else if k == "title" {
                s.info(format!(
                    "キー title を持つページ: {n}（ないページはファイル名を使う）"
                ));
            } else {
                s.info(format!("キー {k} を持つページ: {n}"));
            }
        }
        report.sections.push(s.0);
    }

    if !sc.show_keys.is_empty() {
        let mut s = SectionBuilder::new("[search] show_keys");
        for k in &sc.show_keys {
            let n = bundle
                .pages
                .iter()
                .filter(|p| p.frontmatter().string(k).is_some())
                .count();
            if n == 0 {
                s.warn(format!("キー {k} を持つページがない"));
            } else {
                s.info(format!("キー {k} を持つページ: {n}"));
            }
        }
        report.sections.push(s.0);
    }

    if !recent.date_sources.is_empty() || !recent.table_columns.is_empty() {
        let mut s = SectionBuilder::new(format!(
            "[search.recent] date_sources = [{}]",
            recent.date_sources.join(", ")
        ));
        if recent.date_sources.is_empty() {
            s.warn("table_columns があるが date_sources がない。日付は使わない");
        }
        let mut any = false;
        for (name, src) in recent.date_sources.iter().zip(recent.sources()) {
            let (mut lines, mut pages, mut example) = (0usize, 0usize, None);
            for p in &bundle.pages {
                let d = dates::line_dates(
                    p,
                    p.outline(),
                    std::slice::from_ref(&src),
                    &recent.table_columns,
                );
                let n = d.iter().flatten().count();
                if n > 0 {
                    lines += n;
                    pages += 1;
                    if example.is_none() {
                        let i = d.iter().position(Option::is_some).unwrap_or(0);
                        example = Some(format!(
                            "{}:{} → {}",
                            p.rel,
                            p.body_line() + i,
                            dates::format(d[i].unwrap_or_default())
                        ));
                    }
                }
            }
            if lines == 0 {
                s.warn(format!("{name}: 日付の取れた行がない"));
            } else {
                any = true;
                s.info(format!(
                    "{name}: 日付の取れた行 {lines}（{pages} ページ。例: {}）",
                    example.unwrap_or_default()
                ));
            }
        }
        if !any && !recent.date_sources.is_empty() {
            s.info("`okfast config init` が、バンドルにある日付の書き方を提案する");
        }
        if recent.sources().contains(&dates::DateSource::TableRow) {
            // 年のない日付（M-D・M/D）は generated.at の年で読む。generated.at がないページでは読めない
            let mut missing: Vec<String> = Vec::new();
            for p in bundle
                .pages
                .iter()
                .filter(|p| dates::generated_at(p).is_none())
            {
                for t in markdown::tables(p.body_lines()) {
                    if let Some(r) = t.rows.iter().find(|r| {
                        r.cells.first().is_some_and(|c| {
                            dates::cell_date(c, Some(20000101)).is_some()
                                && dates::cell_date(c, None).is_none()
                        })
                    }) {
                        missing.push(format!("{}:{}", p.rel, r.line));
                        break;
                    }
                }
            }
            if !missing.is_empty() {
                s.warn(format!(
                    "表の 1 列目に年のない日付があるが、generated.at がないので年が分からず読めないページ: {}（{}）",
                    missing.len(),
                    list(&missing)
                ));
            }
        }
        for c in &recent.table_columns {
            let found = bundle.pages.iter().any(|p| {
                markdown::tables(p.body_lines())
                    .iter()
                    .any(|t| t.column(c).is_some())
            });
            if !found {
                s.warn(format!("table_columns の列「{c}」を持つ表がない"));
                let near = similar_headers(bundle, c);
                if !near.is_empty() {
                    s.info(format!("  「{c}」に似た見出し: {}", list(&near)));
                }
            }
        }
        report.sections.push(s.0);
    }

    check_status(bundle, config, report);
    check_derived(bundle, config, report)?;
    check_topic(bundle, config, report)?;
    check_outline(config, report);

    if !must.headings.is_empty() || !must.pages.is_empty() || must.open_issues.is_some() {
        let mut s = SectionBuilder::new("[search.must_read]");
        if let Some(oi) = &must.open_issues {
            let typed: Vec<&crate::bundle::Page> = bundle
                .pages
                .iter()
                .map(|p| &**p)
                .filter(|p| p.frontmatter().okf_type().as_deref() == Some(oi.okf_type.as_str()))
                .collect();
            let open: Vec<&crate::bundle::Page> = match &oi.unresolved {
                Some(kv) => {
                    let v = kv.value_string();
                    typed
                        .iter()
                        .copied()
                        .filter(|p| p.frontmatter().string(&kv.key).as_deref() == Some(v.as_str()))
                        .collect()
                }
                None => typed.clone(),
            };
            let mut linked = 0;
            let mut broken: Vec<String> = Vec::new();
            for p in &open {
                let mut any = false;
                for v in p.frontmatter().strings(&oi.link_key) {
                    match crate::markdown::resolve_path(&p.rel, &v) {
                        Some(crate::markdown::PathTarget::Bundle(t))
                            if bundle.page(&t).is_some() =>
                        {
                            any = true
                        }
                        _ => broken.push(format!("{}: {v}", p.rel)),
                    }
                }
                if any {
                    linked += 1;
                }
            }
            if typed.is_empty() {
                s.warn(format!(
                    "open_issues: type が {} のページがない",
                    oi.okf_type
                ));
            } else {
                s.info(format!(
                    "open_issues: type {} のページ {}・未解決 {}・{} で効く先のあるもの {}",
                    oi.okf_type,
                    typed.len(),
                    open.len(),
                    oi.link_key,
                    linked
                ));
            }
            if !broken.is_empty() {
                s.warn(format!(
                    "open_issues: {} の値がバンドルの中のページに解決できない: {}",
                    oi.link_key,
                    list(&broken)
                ));
            }
        }
        if !must.headings.is_empty() {
            let words: Vec<String> = must.headings.iter().map(|w| fold(w)).collect();
            let mut found: Vec<String> = Vec::new();
            for p in &bundle.pages {
                for h in &p.outline().headings {
                    let f = fold(&h.text);
                    if words
                        .iter()
                        .any(|w| !w.is_empty() && f.contains(w.as_str()))
                    {
                        found.push(format!(
                            "{}:{}「{}」",
                            p.rel,
                            p.body_line() + h.line,
                            h.text
                        ));
                    }
                }
            }
            if found.is_empty() {
                s.warn(format!(
                    "見出しに「{}」を含む節が、バンドルのどこにもない",
                    must.headings.join("」「")
                ));
            } else {
                s.info(format!(
                    "見出しが当たる節: {}（{}）。主題のページのものだけを出す",
                    found.len(),
                    list(&found)
                ));
            }
        }
        for mp in &must.pages {
            let g = compile_glob(&mp.path)?.compile_matcher();
            let hits: Vec<&str> = bundle
                .pages
                .iter()
                .filter(|p| g.is_match(&p.rel))
                .map(|p| p.rel.as_str())
                .collect();
            if hits.is_empty() {
                s.warn(format!("pages の path「{}」に当たるページがない", mp.path));
            } else {
                let how = match mp.window {
                    None => String::new(),
                    Some(0) => "。当たった行だけ".to_string(),
                    Some(w) => format!("。当たった行の前後 {w} 行"),
                };
                s.info(format!(
                    "pages の path「{}」: {} ページ（上位 {} 範囲を出す{how}）",
                    mp.path,
                    hits.len(),
                    mp.top
                ));
            }
        }
        report.sections.push(s.0);
    }

    let tl = &sc.timeline;
    if !tl.kinds.is_empty() || !tl.superseded.is_empty() || !tl.kinds_only {
        let mut s = SectionBuilder::new(format!("[search.timeline] max = {}", tl.max));
        if recent.date_sources.is_empty() {
            s.warn("[search.recent] date_sources がないので、行の日付が取れず、一覧は出ない");
        }
        if tl.max == 0 {
            s.info("max = 0 なので、--timeline を指定しない限り一覧は出ない");
        }
        if tl.chain_max != 8 {
            s.info(format!(
                "chain_max = {}: 変更の印の行から変更先を {} 段までたどる",
                tl.chain_max, tl.chain_max
            ));
        }
        {
            use crate::config::{ChainFrom, Limit, Order};
            let def = crate::config::TimelineConfig::default();
            if (tl.chain_rows, tl.chain_depth, tl.chain_from, tl.order)
                != (def.chain_rows, def.chain_depth, def.chain_from, def.order)
            {
                let from = match tl.chain_from {
                    ChainFrom::Latest => "最新の結論",
                    ChainFrom::Earliest => "最初の結論",
                };
                let order = match tl.order {
                    Order::Desc => "新しい順",
                    Order::Asc => "古い順",
                };
                s.info(format!(
                    "chain_rows = {}・chain_depth = {}・chain_from: {from} から・order: {order}",
                    tl.chain_rows, tl.chain_depth
                ));
            }
            if tl.chain_rows == Limit::Rows(0) {
                s.info("chain_rows = 0: 変更のつながりを先に残さず、日付の新しい順だけで切る");
            }
        }
        match (tl.kinds_only, tl.hits_only) {
            (true, true) => {}
            (true, false) => s.info("hits_only = false: 語に当たっていない行も、種類があれば一覧に出す"),
            (false, true) => s.info("kinds_only = false: 語に当たった日付の取れる行をすべて一覧に出す"),
            (false, false) => s.info("kinds_only = false・hits_only = false: 返した範囲の日付の取れる行をすべて一覧に出す"),
        }
        // パターンに当たる行の数と例（バンドル全体。一覧は search が返した範囲の中だけから作る）
        let count = |hit: &dyn Fn(&crate::bundle::Page, &str) -> bool| {
            let (mut n, mut example) = (0usize, None);
            for p in &bundle.pages {
                for (line, text) in p.body_lines() {
                    if hit(p, text) {
                        n += 1;
                        if example.is_none() {
                            example = Some(format!("{}:{line}", p.rel));
                        }
                    }
                }
            }
            (n, example)
        };
        for k in &tl.kinds {
            let (n, ex) = count(&|_, t: &str| t.contains(k.pattern.as_str()));
            if n == 0 {
                s.warn(format!(
                    "kinds の {}（「{}」）に当たる行がない",
                    k.name, k.pattern
                ));
            } else {
                s.info(format!(
                    "kinds の {}（「{}」）に当たる行: {n}（例: {}）",
                    k.name,
                    k.pattern,
                    ex.unwrap_or_default()
                ));
            }
        }
        for pat in &tl.superseded {
            let (n, ex) = count(&|_, t: &str| crate::timeline::read_mark(pat, t, None).is_some());
            // 年のない日付は generated.at の年、それがなければ行の日付の年で読む（search と同じ）
            let (mut unread, mut ex_unread) = (0usize, None);
            if pat.contains(crate::timeline::DATE_SLOT) {
                let sources = recent.sources();
                for p in &bundle.pages {
                    let line_dates = (!sources.is_empty())
                        .then(|| dates::cached_line_dates(p, &sources, &recent.table_columns));
                    let base = dates::generated_at(p);
                    for (line, t) in p.body_lines() {
                        let own = line_dates
                            .as_ref()
                            .and_then(|d| d.get(line - p.body_line()).copied().flatten());
                        if crate::timeline::read_mark(pat, t, base.or(own)) == Some(None) {
                            unread += 1;
                            if ex_unread.is_none() {
                                ex_unread = Some(format!("{}:{line}", p.rel));
                            }
                        }
                    }
                }
            }
            if n == 0 {
                s.warn(format!("superseded の「{pat}」に当たる行がない"));
                continue;
            }
            s.info(format!(
                "superseded の「{pat}」に当たる行: {n}（例: {}）",
                ex.unwrap_or_default()
            ));
            if unread > 0 {
                s.warn(format!(
                    "superseded の「{pat}」の {{date}} の部分が日付として読めない行: {unread}（例: {}）。年のない日付はページの generated.at の年、それがなければ行の日付の年で読む",
                    ex_unread.unwrap_or_default()
                ));
            }
            // 変更先へのリンク（search は印の行のリンクをたどって最新の行を探す）
            let page_links = |p: &crate::bundle::Page, t: &str| -> Vec<String> {
                crate::markdown::link_targets(t, &p.rel)
                    .into_iter()
                    .filter(|l| crate::bundle::is_page_path(l))
                    .collect()
            };
            let marked = |t: &str| crate::timeline::read_mark(pat, t, None).is_some();
            let (linked, _) = count(&|p, t: &str| marked(t) && !page_links(p, t).is_empty());
            s.info(format!(
                "superseded の「{pat}」の行のうち、ページへのリンクがある行: {linked}/{n}（search はリンクをたどって最新の行を探す。リンクのない行は、同じページと返した範囲の中から探す）"
            ));
            let (broken, ex_broken) = count(&|p, t: &str| {
                marked(t) && page_links(p, t).iter().any(|l| bundle.page(l).is_none())
            });
            if broken > 0 {
                s.warn(format!(
                    "superseded の「{pat}」の行のリンク先のページがない: {broken}（例: {}）",
                    ex_broken.unwrap_or_default()
                ));
            }
        }
        report.sections.push(s.0);
    }
    Ok(())
}

/// `[drift]`（既定から変えたときだけ）。
/// `[search.topic] weights`: 重みごとに当たるページの数。
fn check_topic(bundle: &Bundle, config: &Config, report: &mut Report) -> Result<()> {
    let ws = &config.search.topic.weights;
    if ws.is_empty() {
        return Ok(());
    }
    let mut s = SectionBuilder::new("[search.topic] weights");
    for w in ws {
        let sel = crate::selector::Selector::compile(&w.pages)?;
        let n = bundle
            .pages
            .iter()
            .filter(|p| sel.matches(&p.rel, p.frontmatter()))
            .count();
        if n == 0 {
            s.warn(format!(
                "{}（weight = {}）に当たるページがない",
                sel.description(),
                w.weight
            ));
        } else {
            s.info(format!(
                "{}（weight = {}）: {n} ページ",
                sel.description(),
                w.weight
            ));
        }
    }
    s.info("重みは主題のページの並び（と必ず読む範囲）にだけ効き、行の点は変えない。効き方は okfast search --explain で見る");
    report.sections.push(s.0);
    Ok(())
}

/// `[search.outline]`: 既定から変えたときだけ、一覧を出すかと、節の日付が取れるか。
fn check_outline(config: &Config, report: &mut Report) {
    let o = &config.search.outline;
    let d = crate::config::OutlineConfig::default();
    if (o.enabled, o.topics, o.min_sections, o.max) == (d.enabled, d.topics, d.min_sections, d.max)
    {
        return;
    }
    let mut s = SectionBuilder::new(format!(
        "[search.outline] enabled = {}・topics = {}・min_sections = {}・max = {}",
        o.enabled, o.topics, o.min_sections, o.max
    ));
    if !o.enabled || o.topics == 0 || o.max == 0 {
        s.info("節の見出しの一覧は出さない（okfast search --outline・--outline-max で出せる）");
    } else {
        s.info(format!(
            "主題のページの上位 {} 件のうち、当たった節が {} 以上のページで、{} 行まで出す",
            o.topics, o.min_sections, o.max
        ));
        if config.search.recent.date_sources.is_empty() {
            s.info("[search.recent] date_sources がないので、一覧に節の日付は付かない");
        }
    }
    report.sections.push(s.0);
}

/// `[search.derived]`: 宣言に当たるページと、元のページへのリンクのある表の行の数。
fn check_derived(bundle: &Bundle, config: &Config, report: &mut Report) -> Result<()> {
    let d = &config.search.derived;
    if d.pages.is_empty() {
        return Ok(());
    }
    let mut s = SectionBuilder::new("[search.derived]");
    for dp in &d.pages {
        let g = compile_glob(&dp.path)?.compile_matcher();
        let hit: Vec<&crate::bundle::Page> = bundle
            .pages
            .iter()
            .map(|p| &**p)
            .filter(|p| g.is_match(&p.rel))
            .collect();
        if hit.is_empty() {
            s.warn(format!("path「{}」に当たるページがない", dp.path));
            continue;
        }
        let (mut rows, mut linked, mut broken) = (0, 0, Vec::new());
        for p in &hit {
            for (no, line) in p.body_lines() {
                let t = line.trim();
                if !t.starts_with('|') {
                    continue;
                }
                let cells = crate::markdown::split_row(t);
                let Some(cell) = cells.get(dp.link_column - 1) else {
                    continue;
                };
                if !cell.contains("](") {
                    continue;
                }
                rows += 1;
                match crate::markdown::link_targets(cell, &p.rel).first() {
                    Some(t) if bundle.page(t).is_some() => linked += 1,
                    _ => broken.push(format!("{}:{no}", p.rel)),
                }
            }
        }
        if rows == 0 {
            s.warn(format!(
                "path「{}」: {} 列めにリンクのある表の行がない",
                dp.path, dp.link_column
            ));
        } else {
            s.info(format!(
                "path「{}」: {} ページ・{} 列めにリンクのある行 {}（元のページに解決できたもの {linked}）",
                dp.path,
                hit.len(),
                dp.link_column,
                rows
            ));
        }
        if !broken.is_empty() {
            s.warn(format!("元のページに解決できない行: {}", list(&broken)));
        }
    }
    report.sections.push(s.0);
    Ok(())
}

/// ページの状態（OKF 0.3 §5.4）: deprecated・一覧にない status のページの数と、たどれない superseded_by。
fn check_status(bundle: &Bundle, config: &Config, report: &mut Report) {
    use crate::status::{Status, replacement};
    use crate::timeline::ChainEnd;
    let sc = &config.search.status;
    let (mut deprecated, mut other, mut broken) = (0, Vec::new(), Vec::new());
    for p in &bundle.pages {
        match Status::of(p) {
            Status::Deprecated => {
                deprecated += 1;
                if let Some(r) = replacement(bundle, p, config.search.timeline.chain_max) {
                    if r.end != ChainEnd::Latest {
                        let last = r
                            .chain
                            .last()
                            .map(|t| t.rel().to_string())
                            .unwrap_or_default();
                        broken.push(format!("{}（{}: {last}）", p.rel, r.end.as_str()));
                    }
                }
            }
            Status::Other(v) => other.push(format!("{}（{v}）", p.rel)),
            _ => {}
        }
    }
    if deprecated == 0 && other.is_empty() && sc.supersedes_keys.is_empty() {
        return;
    }
    let mut s = SectionBuilder::new(format!(
        "[search.status] demote = {}・follow = {}・back = {}・back_ranges = {}",
        sc.demote, sc.follow, sc.back, sc.back_ranges
    ));
    s.info(format!(
        "deprecated のページ {deprecated}・一覧にない status のページ {}{}",
        other.len(),
        if sc.demote < 1.0 {
            "（search で点を下げる）"
        } else {
            "（demote = 1.0 なので点は下げない）"
        }
    ));
    if !other.is_empty() {
        s.info(format!(
            "一覧にない status（draft・stable・deprecated のほか。stable ではない）: {}",
            list(&other)
        ));
    }
    if !broken.is_empty() {
        s.warn(format!(
            "superseded_by をたどって現在のページに着かない: {}",
            list(&broken)
        ));
    }
    // 逆引き（置き換えた前のページ）
    let preds = crate::status::Predecessors::new(bundle, &sc.supersedes_keys);
    let (mut by_superseded, mut by_key) = (0usize, 0usize);
    for p in &bundle.pages {
        for (_, via) in preds.direct(&p.rel) {
            match via {
                crate::status::BackVia::SupersededBy => by_superseded += 1,
                crate::status::BackVia::Key(_) => by_key += 1,
            }
        }
    }
    if by_superseded + by_key > 0 {
        s.info(format!(
            "置き換えた前のページへの逆引き: superseded_by から {by_superseded}・supersedes_keys から {by_key}"
        ));
    }
    if !sc.supersedes_keys.is_empty() && by_key == 0 {
        s.warn(format!(
            "supersedes_keys（{}）の値で、バンドルの中のページを指すものがない",
            sc.supersedes_keys.join("、")
        ));
    }
    report.sections.push(s.0);
}

/// `[families]` の宣言でつながったページの数と、つなぎ先の見つからない値。
fn check_families(bundle: &Bundle, config: &Config, report: &mut Report) {
    let fc = &config.families;
    if fc.is_empty() {
        return;
    }
    let mut s = SectionBuilder::new(format!(
        "[families] link_keys = [{}]・suffix = [{}]",
        fc.link_keys.join(", "),
        fc.suffix.join(", ")
    ));
    let f = crate::families::Families::new(bundle, fc);
    if f.is_empty() {
        s.warn("宣言に当たるページの組がない。キーの名前・接尾辞を確かめる");
    } else {
        s.info(format!(
            "代表のページ {}・付随するページ {}",
            f.representatives(),
            f.members()
        ));
    }
    for (rel, v) in f.missing.iter().take(10) {
        s.warn(format!("{rel}: {v} はバンドルの中のページに解決できない"));
    }
    if f.missing.len() > 10 {
        s.warn(format!(
            "ほか {} 件の値が解決できない",
            f.missing.len() - 10
        ));
    }
    report.sections.push(s.0);
}

fn check_drift(bundle: &Bundle, config: &Config, report: &mut Report) -> Result<()> {
    let st = &config.drift;
    if let Some(c) = &st.conclusions {
        let fam = crate::families::Families::new(bundle, &config.families);
        let r = crate::freshness::conclusions(bundle, c, &fam, &[])?;
        let mut s = SectionBuilder::new(format!("[drift.conclusions] heading = {}", c.heading));
        if r.with_heading == 0 {
            s.warn(format!(
                "見出しが「{}」で始まる節のあるページがない（見たページ {}）",
                c.heading, r.pages
            ));
        } else {
            s.info(format!(
                "結論の節のあるページ {}（見たページ {}）・時点の読めないもの {}・時点より新しい節のあるもの {}",
                r.with_heading,
                r.pages,
                r.undated.len(),
                r.newer.len()
            ));
        }
        report.sections.push(s.0);
    }
    if let Some(d) = &st.deps {
        let r = crate::freshness::deps(bundle, d, &[])?;
        let mut s = SectionBuilder::new("[drift.deps]");
        if r.edges == 0 {
            s.warn("依存が 1 つもない。keys・reverse のキーの名前を確かめる");
        } else {
            s.info(format!(
                "依存 {}・前提が後から変わったもの {}",
                r.edges,
                r.stale.len()
            ));
        }
        if !r.missing.is_empty() {
            let items: Vec<String> = r
                .missing
                .iter()
                .map(|m| format!("{}: {}（{}）", m.rel, m.target, m.via))
                .collect();
            s.warn(format!("先のない依存: {}", list(&items)));
        }
        report.sections.push(s.0);
    }
    let def = crate::config::DriftConfig::default();
    if st.min_score == def.min_score && st.max == def.max {
        return Ok(());
    }
    let mut s = SectionBuilder::new(format!(
        "[drift] min_score = {}・max = {}",
        st.min_score, st.max
    ));
    if config.search.timeline.superseded.is_empty() {
        s.warn("[search.timeline] superseded がないので、okfast drift は候補を探さない");
    }
    if st.min_score < 0.2 {
        s.info(format!(
            "min_score = {}: 別の論点の行も候補に入りやすい（既定 {}）",
            st.min_score, def.min_score
        ));
    }
    if st.max == 0 {
        s.info("max = 0: 候補をすべて出す");
    }
    report.sections.push(s.0);
    Ok(())
}

//! OKF バンドルの読み込み。

use crate::cache::{self, Stamp};
use crate::error::{Error, Result};
use crate::frontmatter::{self, Frontmatter};
use crate::sections::Outline;
use crate::textindex::TextIndex;
use rayon::prelude::*;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// OKF 0.3 §3.1 の予約名（概念ではない）。
pub const RESERVED: [&str; 2] = ["index.md", "log.md"];

/// 1 つの概念ページ。frontmatter は初めて参照したときに解析する。
#[derive(Debug)]
pub struct Page {
    /// バンドル root からの相対パス（区切りは `/`）。
    pub rel: String,
    /// サイズと更新日時。
    pub stamp: Stamp,
    text: String,
    yaml: Option<(usize, usize)>,
    body_start: usize,
    body_line: usize,
    parsed: OnceLock<(Frontmatter, Option<String>)>,
    /// 概念か（キャッシュから取ったときは、frontmatter を解析せずに入れておく）。
    concept: OnceLock<bool>,
    index: OnceLock<TextIndex>,
    outline: OnceLock<Outline>,
    /// 行の日付（日付の取り方の鍵, 各行の日付）。取り方が変わったら作り直す。
    dates: Mutex<Option<(u64, crate::dates::LineDates)>>,
}

impl Page {
    /// 検索用に正規化した本文（初めて参照したときに作る）。
    pub fn text_index(&self) -> &TextIndex {
        self.index.get_or_init(|| TextIndex::build(self.body()))
    }

    /// 見出しと節（初めて参照したときに作る）。
    pub fn outline(&self) -> &Outline {
        self.outline
            .get_or_init(|| Outline::build(self.body(), self.text_index()))
    }

    /// 行の日付を、取り方の鍵 `key` が同じなら使い回し、違えば `make` で作って覚える。
    pub fn cached_dates(
        &self,
        key: u64,
        make: impl FnOnce() -> Vec<Option<crate::dates::Date>>,
    ) -> crate::dates::LineDates {
        if let Ok(g) = self.dates.lock() {
            if let Some((k, d)) = g.as_ref() {
                if *k == key {
                    return Arc::clone(d);
                }
            }
        }
        let d: crate::dates::LineDates = make().into();
        if let Ok(mut g) = self.dates.lock() {
            *g = Some((key, Arc::clone(&d)));
        }
        d
    }

    /// 本文（frontmatter を除く）。
    pub fn body(&self) -> &str {
        &self.text[self.body_start..]
    }

    /// ファイルの全文。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 本文の最初の行の、ファイル上の行番号（1 始まり）。
    pub fn body_line(&self) -> usize {
        self.body_line
    }

    /// 本文の行を、ファイル上の行番号とともに返す。
    pub fn body_lines(&self) -> impl Iterator<Item = (usize, &str)> {
        let first = self.body_line;
        self.body()
            .lines()
            .enumerate()
            .map(move |(i, l)| (first + i, l))
    }

    fn parsed(&self) -> &(Frontmatter, Option<String>) {
        self.parsed.get_or_init(|| match self.yaml {
            None => (Frontmatter::default(), None),
            Some((s, e)) => match Frontmatter::parse(&self.text[s..e]) {
                Ok(fm) => (fm, None),
                Err(err) => (Frontmatter::default(), Some(err)),
            },
        })
    }

    /// frontmatter（なければ空）。
    pub fn frontmatter(&self) -> &Frontmatter {
        &self.parsed().0
    }

    /// frontmatter を読めなかったときの理由。
    pub fn frontmatter_error(&self) -> Option<&str> {
        self.parsed().1.as_deref()
    }

    /// OKF 0.3 §3.2 の概念か。frontmatter が YAML のマッピングとして読め、空でない `type` を持つ。
    pub fn is_concept(&self) -> bool {
        *self.concept.get_or_init(|| {
            self.frontmatter_error().is_none() && self.frontmatter().okf_type().is_some()
        })
    }

    /// 題名（frontmatter の `title`、なければファイル名）。
    pub fn title(&self) -> Cow<'_, str> {
        self.frontmatter().string("title").unwrap_or_else(|| {
            let name = self.rel.rsplit('/').next().unwrap_or(&self.rel);
            Cow::Borrowed(name.strip_suffix(".md").unwrap_or(name))
        })
    }

    /// `concept` は、キャッシュに覚えてあった概念の判定（なければ初めて参照したときに判定する）。
    fn new(rel: String, stamp: Stamp, text: String, concept: Option<bool>) -> Self {
        let (yaml, body_start, body_line) = match frontmatter::split(&text) {
            Some((y, body_start, body_line)) => {
                let s = y.as_ptr() as usize - text.as_ptr() as usize;
                (Some((s, s + y.len())), body_start, body_line)
            }
            None => (None, 0, 1),
        };
        Page {
            rel,
            stamp,
            text,
            yaml,
            body_start,
            body_line,
            parsed: OnceLock::new(),
            concept: concept.map(OnceLock::from).unwrap_or_default(),
            index: OnceLock::new(),
            outline: OnceLock::new(),
            dates: Mutex::new(None),
        }
    }
}

/// キャッシュの使い方。
#[derive(Debug, Clone, Default)]
pub enum CacheMode {
    /// 既定の場所（[`cache::default_dir`]）を使う。
    #[default]
    Default,
    /// 指定したディレクトリを使う。
    Dir(PathBuf),
    /// 使わない。
    Off,
}

/// 読み込みの内訳。
#[derive(Debug, Clone, Default)]
pub struct LoadStats {
    /// キャッシュから取ったページ数。
    pub cached: usize,
    /// ファイルから読んだページ数。
    pub read: usize,
    /// キャッシュにあったが消えたページ数。
    pub removed: usize,
    /// 使ったキャッシュファイル。
    pub cache_file: Option<PathBuf>,
    /// キャッシュを書き直したか。
    pub cache_written: bool,
    /// キャッシュを書けなかった理由（検索は続ける）。
    pub cache_error: Option<String>,
}

/// 読み込んだバンドル。
#[derive(Debug)]
pub struct Bundle {
    /// バンドルの root。
    pub root: PathBuf,
    /// 概念ページ（相対パス順）。
    pub pages: Vec<Arc<Page>>,
    /// 概念でない `.md`（frontmatter か `type` がない、または frontmatter が読めない。OKF 0.3 §3.2）。
    /// 検索の対象にはしない。`config check` が警告に使う（相対パス順）。
    pub skipped: Vec<Arc<Page>>,
}

/// 読んだファイルを、概念のページとそれ以外に分ける（どちらも相対パス順のまま）。
fn partition(all: Vec<Arc<Page>>) -> (Vec<Arc<Page>>, Vec<Arc<Page>>) {
    all.into_iter().partition(|p| p.is_concept())
}

/// 相対パス順の 2 つの並びから `rel` を探す。
fn find_in<'a>(lists: [&'a [Arc<Page>]; 2], rel: &str) -> Option<&'a Arc<Page>> {
    lists.into_iter().find_map(|l| {
        l.binary_search_by(|p| p.rel.as_str().cmp(rel))
            .ok()
            .map(|i| &l[i])
    })
}

impl Bundle {
    /// キャッシュを使わずに読み込む。
    pub fn load(root: &Path) -> Result<Self> {
        Self::load_with(root, &CacheMode::Off).map(|(b, _)| b)
    }

    /// `root` 以下の `.md`（予約名と `.` で始まる名前を除く）を読み込み、概念のページ（OKF 0.3 §3.2）と
    /// それ以外に分ける。root の外を指すシンボリックリンクは読まない（§3.2）。
    pub fn load_with(root: &Path, mode: &CacheMode) -> Result<(Self, LoadStats)> {
        let mut files = Vec::new();
        walk(root, root, &mut files)?;
        files.sort_by(|a, b| a.0.cmp(&b.0));

        let cache_file = match mode {
            CacheMode::Off => None,
            CacheMode::Dir(d) => Some(cache::file_for(d, root)),
            CacheMode::Default => cache::default_dir().map(|d| cache::file_for(&d, root)),
        };
        let mut cached = cache_file.as_deref().and_then(cache::read);
        let had_cache = cached.is_some();
        let mut stats = LoadStats {
            cache_file: cache_file.clone(),
            ..LoadStats::default()
        };

        // キャッシュに同じサイズ・更新日時のものがあれば使い、なければ読む
        let slots: Vec<(String, PathBuf, Stamp, Option<cache::Entry>)> = files
            .into_iter()
            .map(|(rel, path, stamp)| {
                let hit = cached
                    .as_mut()
                    .and_then(|m| m.remove(&rel))
                    .filter(|e| stamp.is_cacheable() && e.stamp == stamp);
                (rel, path, stamp, hit)
            })
            .collect();
        stats.removed = cached.as_ref().map_or(0, |m| m.len());
        stats.cached = slots.iter().filter(|s| s.3.is_some()).count();
        stats.read = slots.len() - stats.cached;

        let all = slots
            .into_par_iter()
            .map(|(rel, path, stamp, hit)| {
                let page = match hit {
                    Some(e) => Page::new(rel, stamp, e.text, Some(e.concept)),
                    None => {
                        let page = Page::new(rel, stamp, read_text(&path)?, None);
                        // 概念かの判定で frontmatter を読む。読んだ結果は後の検索で使い回す
                        page.is_concept();
                        page
                    }
                };
                Ok(Arc::new(page))
            })
            .collect::<Result<Vec<_>>>()?;

        if let Some(cf) = &cache_file {
            if stats.read > 0 || stats.removed > 0 || !had_cache {
                let entries = all
                    .iter()
                    .filter(|p| p.stamp.is_cacheable())
                    .map(|p| (p.rel.as_str(), p.stamp, p.text.as_str(), p.is_concept()))
                    .collect::<Vec<_>>();
                match cache::write(cf, entries.into_iter()) {
                    Ok(()) => stats.cache_written = true,
                    Err(e) => stats.cache_error = Some(format!("{}: {e}", cf.display())),
                }
            }
        }

        let (pages, skipped) = partition(all);
        Ok((
            Bundle {
                root: root.to_path_buf(),
                pages,
                skipped,
            },
            stats,
        ))
    }

    /// 相対パスでページを引く。
    pub fn page(&self, rel: &str) -> Option<&Page> {
        self.pages
            .binary_search_by(|p| p.rel.as_str().cmp(rel))
            .ok()
            .map(|i| &*self.pages[i])
    }

    /// 本文の合計バイト数。
    pub fn total_bytes(&self) -> usize {
        self.pages.iter().map(|p| p.text.len()).sum()
    }

    /// ディレクトリを走査し直す。サイズと更新日時が同じページは使い回し、ほかは読み直す。
    /// 返す値の 2 つ目は読み直したページの数。
    pub fn rescan(&self) -> Result<(Bundle, usize)> {
        let mut files = Vec::new();
        walk(&self.root, &self.root, &mut files)?;
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let slots: Vec<_> = files
            .into_iter()
            .map(|(rel, path, stamp)| {
                let keep = find_in([&self.pages, &self.skipped], &rel)
                    .filter(|p| stamp.is_cacheable() && p.stamp == stamp)
                    .cloned();
                (rel, path, stamp, keep)
            })
            .collect();
        let reread = slots.iter().filter(|s| s.3.is_none()).count();
        let all = slots
            .into_par_iter()
            .map(|(rel, path, stamp, keep)| match keep {
                Some(p) => Ok(p),
                None => {
                    let page = Page::new(rel, stamp, read_text(&path)?, None);
                    page.is_concept();
                    Ok(Arc::new(page))
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let (pages, skipped) = partition(all);
        Ok((
            Bundle {
                root: self.root.clone(),
                pages,
                skipped,
            },
            reread,
        ))
    }

    /// 指定したページ（相対パス）だけを読み直す。消えていれば除き、新しければ加える。
    /// ページにならないパス（[`is_page_path`] が偽）は無視する。
    pub fn update(&self, rels: &[String]) -> Result<Bundle> {
        let mut pages = self.pages.clone();
        let mut skipped = self.skipped.clone();
        let canon_root = self.root.canonicalize().ok();
        for rel in rels {
            if !is_page_path(rel) {
                continue;
            }
            // 概念かどうかは書き換えで変わりうるので、両方から除いてから入れ直す
            for list in [&mut pages, &mut skipped] {
                if let Ok(i) = list.binary_search_by(|p| p.rel.as_str().cmp(rel)) {
                    list.remove(i);
                }
            }
            let path = self.root.join(rel);
            let is_link =
                std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
            if is_link && !inside(canon_root.as_deref(), &path) {
                continue;
            }
            if let Ok(m) = std::fs::metadata(&path) {
                if m.is_file() {
                    let page = Page::new(
                        rel.clone(),
                        Stamp::from_metadata(&m),
                        read_text(&path)?,
                        None,
                    );
                    let list = if page.is_concept() {
                        &mut pages
                    } else {
                        &mut skipped
                    };
                    let i = list
                        .binary_search_by(|p| p.rel.as_str().cmp(rel))
                        .unwrap_or_else(|i| i);
                    list.insert(i, Arc::new(page));
                }
            }
        }
        Ok(Bundle {
            root: self.root.clone(),
            pages,
            skipped,
        })
    }
}

/// バンドルの root の `index.md` の frontmatter（OKF 0.3 §8.1）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BundleMeta {
    /// バンドルが使う OKF の版（`okf_version`）。
    pub okf_version: Option<String>,
    /// バンドルの表示名。
    pub title: Option<String>,
    /// バンドルの範囲と使いどころの一文。
    pub description: Option<String>,
    /// 中身のライセンス（SPDX の式か、バンドルの中のファイルへのパス）。
    pub license: Option<String>,
    /// frontmatter を読めなかったときの理由。
    pub error: Option<String>,
}

/// root の `index.md` の frontmatter を読む。`index.md` や frontmatter がなければ空の値を返す。
pub fn read_meta(root: &Path) -> Result<BundleMeta> {
    let path = root.join(RESERVED[0]);
    if !path.is_file() {
        return Ok(BundleMeta::default());
    }
    let text = read_text(&path)?;
    let Some((yaml, _, _)) = frontmatter::split(&text) else {
        return Ok(BundleMeta::default());
    };
    Ok(match Frontmatter::parse(yaml) {
        Ok(fm) => BundleMeta {
            okf_version: fm.string("okf_version").map(Cow::into_owned),
            title: fm.string("title").map(Cow::into_owned),
            description: fm.string("description").map(Cow::into_owned),
            license: fm.string("license").map(Cow::into_owned),
            error: None,
        },
        Err(e) => BundleMeta {
            error: Some(e),
            ..BundleMeta::default()
        },
    })
}

/// 相対パス（区切り `/`）がページになる名前か。`.` で始まる要素を含まず、`.md` で終わり、予約名でない。
pub fn is_page_path(rel: &str) -> bool {
    let mut parts = rel.split('/');
    let name = parts.next_back().unwrap_or("");
    rel.split('/').all(|c| !c.is_empty() && !c.starts_with('.'))
        && name.ends_with(".md")
        && !RESERVED.contains(&name)
}

fn read_text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).map_err(|e| Error::Io {
        path: path.to_path_buf(),
        source: e,
    })?;
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

/// シンボリックリンク `path` の行き先が、root（正規化したもの）の中にあるか。root を正規化できなければ偽。
fn inside(canon_root: Option<&Path>, path: &Path) -> bool {
    match (canon_root, path.canonicalize()) {
        (Some(r), Ok(t)) => t.starts_with(r),
        _ => false,
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf, Stamp)>) -> Result<()> {
    let canon_root = root.canonicalize().ok();
    walk_in(root, canon_root.as_deref(), dir, out)
}

fn walk_in(
    root: &Path,
    canon_root: Option<&Path>,
    dir: &Path,
    out: &mut Vec<(String, PathBuf, Stamp)>,
) -> Result<()> {
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |e| Error::Io { path, source: e }
    };
    for entry in std::fs::read_dir(dir).map_err(io(dir))? {
        let entry = entry.map_err(io(dir))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let ft = entry.file_type().map_err(io(&path))?;
        if ft.is_dir() {
            walk_in(root, canon_root, &path, out)?;
        } else if name.ends_with(".md") && !RESERVED.contains(&name.as_ref()) {
            // §3.2: root の外へ出るシンボリックリンクはたどらない（ディレクトリのリンクはもともとたどらない）
            if ft.is_symlink() && !inside(canon_root, &path) {
                continue;
            }
            // Windows ではディレクトリの列挙で得た情報を返すので、ファイルを開かない
            let stamp = entry
                .metadata()
                .map(|m| Stamp::from_metadata(&m))
                .unwrap_or(Stamp {
                    size: 0,
                    mtime_ns: 0,
                });
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel, path, stamp));
        }
    }
    Ok(())
}

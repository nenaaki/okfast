//! 設定ファイル `okfast.toml`（バンドルの root に置く）。
//!
//! 同義語の取り出し方はバンドルごとに宣言する。okfast 本体は特定のバンドルの約束を持たない。

use crate::dates::DateSource;
use crate::error::{Error, Result};
use crate::selector::{OneOrMany, Selector, SelectorSpec};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// 設定の書式の説明（docs/config.md）。`okfast config reference` が出す。
pub const REFERENCE: &str = include_str!("../docs/config.md");

/// 設定ファイルの既定の名前。
pub const FILE_NAME: &str = "okfast.toml";

/// 設定全体。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// 同義語。
    #[serde(default)]
    pub aliases: AliasConfig,
    /// 検索。
    #[serde(default)]
    pub search: SearchConfig,
    /// 最新の結論に追いついていない記述の候補（`okfast drift`）。
    #[serde(default)]
    pub drift: DriftConfig,
    /// ページのまとまり（結論のページと経緯のページなど、同じ主題の家族）。
    #[serde(default)]
    pub families: FamiliesConfig,
}

/// ページのまとまり（家族）の宣言。代表のページと、それに付随するページをつなぐ。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FamiliesConfig {
    /// 代表のページの frontmatter で、付随するページを指すキー（値はパスの欄。OKF 0.3 §6 の規則で解決する）。
    #[serde(default)]
    pub link_keys: Vec<String>,
    /// 付随するページの名前の接尾辞（拡張子の前）。`<名前><接尾辞>.md` は、同じディレクトリの `<名前>.md` に付随する。
    #[serde(default)]
    pub suffix: Vec<String>,
}

impl FamiliesConfig {
    /// 何か宣言されているか。
    pub fn is_empty(&self) -> bool {
        self.link_keys.is_empty() && self.suffix.is_empty()
    }
}

/// `okfast drift` の設定。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriftConfig {
    /// 候補にする、印の行と似ている度合い（文字の 2-gram の Dice 係数、0〜1）の下限。
    #[serde(default = "default_drift_min_score")]
    pub min_score: f64,
    /// 出す候補の数の上限（0 は無制限）。
    #[serde(default = "default_drift_max")]
    pub max: usize,
    /// 結論の表の時点より新しい節の検査（宣言したときだけ）。
    #[serde(default)]
    pub conclusions: Option<ConclusionsConfig>,
    /// ページ間の依存の検査（宣言したときだけ）。
    #[serde(default)]
    pub deps: Option<DepsConfig>,
}

/// `[drift.conclusions]`: 結論の節（表）の時点と、それより後の見出しの日付を比べる。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConclusionsConfig {
    /// 結論の節の見出し（見出しの文字がこれで始まる最初の節）。
    pub heading: String,
    /// 時点の読み方（順に試す）。`"（{date} 時点）"` のような文字の並び（`{date}` が日付）か、
    /// `{ column = "時点" }`（節の表のその列の日付のいちばん新しいもの）。
    pub as_of: Vec<AsOf>,
    /// 見出しにこの語のどれかを含む節は、日付を見ない（「予定」など）。
    #[serde(default)]
    pub skip_headings: Vec<String>,
    /// 空でなければ、この glob に当たるページだけを見る。
    #[serde(default)]
    pub paths: Vec<String>,
}

/// 結論の節の時点の読み方。
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum AsOf {
    /// 文字の並び（`{date}` が日付）。
    Pattern(String),
    /// 表の列。
    Column {
        /// 列の見出し。
        column: String,
    },
}

/// `[drift.deps]`: 前提のページの `generated.at` が、それを前提にするページより新しいものを出す。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepsConfig {
    /// ページが前提にするページを指すキー（パスの欄）。
    #[serde(default)]
    pub keys: Vec<String>,
    /// 向きが逆のキー（このページが変わると、値のページに響く）。
    #[serde(default)]
    pub reverse: Vec<String>,
    /// `resource`・`sources[].resource`（OKF 0.3 §5.1・§6.2）がバンドルの中のページなら、前提にする。
    #[serde(default)]
    pub sources: bool,
    /// この日数までの差は見逃す。
    #[serde(default = "default_grace_days")]
    pub grace_days: f64,
    /// 前提のページがこの glob に当たる依存は見ない。
    #[serde(default)]
    pub exclude: Vec<String>,
}

fn default_grace_days() -> f64 {
    1.0
}

impl Default for DriftConfig {
    fn default() -> Self {
        DriftConfig {
            min_score: default_drift_min_score(),
            max: default_drift_max(),
            conclusions: None,
            deps: None,
        }
    }
}

fn default_drift_min_score() -> f64 {
    0.3
}
fn default_drift_max() -> usize {
    30
}

/// 同義語の取り出し方。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AliasConfig {
    /// 表から取り出す。
    #[serde(default)]
    pub table: Vec<TableSource>,
    /// frontmatter から取り出す。
    #[serde(default)]
    pub frontmatter: Vec<FrontmatterSource>,
    /// 照合の規則。
    #[serde(default, rename = "match")]
    pub matching: MatchConfig,
    /// 取り出し元のページを信頼度で絞る。
    #[serde(default)]
    pub trust: Option<TrustConfig>,
}

/// 表の 1 行を 1 つの概念として、同じ行の呼び名を同義語にする。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableSource {
    /// 対象のページ。
    pub pages: SelectorSpec,
    /// 概念名の列（省略時は概念名で引かない）。
    #[serde(default)]
    pub concept: Option<String>,
    /// 呼び名の列（同じものだと言える呼び名）。複数の列を並べると、どの列の語も呼び名にする。
    pub names: OneOrMany,
    /// セルの区切り。
    #[serde(default = "default_split")]
    pub split: Vec<String>,
    /// 呼び名から外す注記の開き括弧（例: `["（", "("]`）。対応する閉じ括弧までを外す。
    #[serde(default)]
    pub strip_notes: Vec<String>,
    /// この列（複数可）のリンク先を、検索結果の上位に出す。
    #[serde(default)]
    pub boost: Option<OneOrMany>,
    /// 特定のページを検索するときだけ使う列。
    #[serde(default)]
    pub conditional: Vec<ConditionalColumn>,
}

impl TableSource {
    /// 呼び名の列。
    pub fn names_columns(&self) -> Vec<String> {
        self.names.to_vec()
    }

    /// boost の列。
    pub fn boost_columns(&self) -> Vec<String> {
        self.boost
            .as_ref()
            .map(OneOrMany::to_vec)
            .unwrap_or_default()
    }

    /// 表を使うのに必要な列（呼び名の列と概念名の列）。
    pub fn required_columns(&self) -> Vec<String> {
        let mut v = self.names_columns();
        v.extend(self.concept.clone());
        v
    }
}

/// 条件付きの列。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionalColumn {
    /// 列名。
    pub column: String,
    /// 検索対象のページがこれに当たるときだけ使う。
    pub when: SelectorSpec,
}

/// ページの title と、frontmatter の指定キーの値を同義語にする。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrontmatterSource {
    /// 対象のページ（省略時はすべて）。
    #[serde(default)]
    pub pages: SelectorSpec,
    /// 別名のキー。
    pub keys: Vec<String>,
    /// title も呼び名に含めるか。
    #[serde(default = "default_true")]
    pub include_title: bool,
}

/// 照合の規則。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchConfig {
    /// この文字数以下の ASCII 英数字の語は、大文字小文字を区別し単語として当てる。
    #[serde(default = "default_short_max")]
    pub short_max: usize,
}

impl Default for MatchConfig {
    fn default() -> Self {
        MatchConfig {
            short_max: default_short_max(),
        }
    }
}

/// 取り出し元のページの frontmatter の値で絞る。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustConfig {
    /// キー（例: credibility）。
    pub key: String,
    /// 許す値。
    pub allow: Vec<String>,
}

/// 主題の度合い（`share`）の語の重さの測り方。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TopicIdf {
    /// 本文で語に当たった行の数の idf（BM25 の行の点と同じ重さ）。
    #[default]
    Lines,
    /// `topic_keys` の値（題名・説明・タグなど）に語が入るページの数の idf。観点の語（「経緯」「未決」など）が
    /// 主題の語より重くなりにくい。
    Pages,
}

/// 検索の設定。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchConfig {
    /// 既定で検索しないページ（glob）。`--all` で含める。
    #[serde(default)]
    pub exclude: Vec<String>,
    /// `search` で主題のページかを決める frontmatter のキー。値に語が当たったページの範囲は点が上がる
    /// （`title` がないページはファイル名を使う）。
    #[serde(default = "default_topic_keys")]
    pub topic_keys: Vec<String>,
    /// 主題の度合いの語の重さの測り方（`lines` は本文で当たった行の数、`pages` は `topic_keys` の値に語が
    /// 入るページの数）。
    #[serde(default)]
    pub topic_idf: TopicIdf,
    /// `search` の範囲の見出しに値を出す frontmatter のキー（例: `["credibility"]`）。
    #[serde(default)]
    pub show_keys: Vec<String>,
    /// `search` の節の切り方。
    #[serde(default)]
    pub sections: SectionsConfig,
    /// `search` で足す新しい記録と、行の日付の取り方。
    #[serde(default)]
    pub recent: RecentConfig,
    /// `search` で必ず出す範囲。
    #[serde(default)]
    pub must_read: MustReadConfig,
    /// `search` で出す、日付つきの行の時系列の一覧。
    #[serde(default)]
    pub timeline: TimelineConfig,
    /// ページの状態（OKF 0.3 §5.4 の `status`・`superseded_by`）の扱い。
    #[serde(default)]
    pub status: StatusConfig,
    /// ほかのページから作られたページ（決定の一覧など）。
    #[serde(default)]
    pub derived: DerivedConfig,
    /// 主題のページの並び（ページの種類ごとの重み）。
    #[serde(default)]
    pub topic: TopicConfig,
    /// 当たった節の多い主題のページの、節の見出しの一覧。
    #[serde(default)]
    pub outline: OutlineConfig,
}

/// 主題のページの並びの設定。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicConfig {
    /// ページの種類ごとに、主題のページを並べる値（`share`）に掛ける重み。複数に当たるページは掛け合わせる。
    /// 並び（と、それで決まる必ず読む範囲）にだけ効き、行の点（BM25）は変えない。
    #[serde(default)]
    pub weights: Vec<TopicWeight>,
}

/// ページの種類と重み。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicWeight {
    /// 対象のページ（`{ path = "<glob>", <frontmatter のキー> = "<値>" }`。キー同士は AND）。
    pub pages: SelectorSpec,
    /// 重み（0 以上。1 で変えない）。
    pub weight: f64,
}

/// 当たった節の多い主題のページの、節の見出しの一覧の設定。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutlineConfig {
    /// 一覧を出すか（`okfast search --no-outline` で止められる）。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 対象の主題のページの数（並びの上から。家族は 1 つと数える）。
    #[serde(default = "default_outline_topics")]
    pub topics: usize,
    /// 一覧を出す、当たった節の数の下限。
    #[serde(default = "default_outline_min_sections")]
    pub min_sections: usize,
    /// 1 ページの一覧の行数の上限（`--outline-max N` で変えられる。0 なら出さない）。
    #[serde(default = "default_outline_max")]
    pub max: usize,
}

impl Default for OutlineConfig {
    fn default() -> Self {
        OutlineConfig {
            enabled: true,
            topics: default_outline_topics(),
            min_sections: default_outline_min_sections(),
            max: default_outline_max(),
        }
    }
}

fn default_outline_topics() -> usize {
    1
}
fn default_outline_min_sections() -> usize {
    8
}
fn default_outline_max() -> usize {
    30
}

impl Default for SearchConfig {
    fn default() -> Self {
        SearchConfig {
            exclude: Vec::new(),
            topic_keys: default_topic_keys(),
            topic_idf: TopicIdf::default(),
            show_keys: Vec::new(),
            sections: SectionsConfig::default(),
            recent: RecentConfig::default(),
            must_read: MustReadConfig::default(),
            timeline: TimelineConfig::default(),
            status: StatusConfig::default(),
            derived: DerivedConfig::default(),
            topic: TopicConfig::default(),
            outline: OutlineConfig::default(),
        }
    }
}

/// 範囲の点の決め方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SectionScore {
    /// 当たった行の点を高い順に並べ、1・1/2・1/4… を掛けて足す（何行も当たる範囲が少し上がる）。
    #[default]
    Decay,
    /// 語ごとに範囲の中で最も高い行の点を取り、足す（同じ語の繰り返しを数えない）。
    Max,
}

/// BM25 の tf（行の中の語の数え方）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TermFrequency {
    /// 行の中の出現回数（言い換えの語もそれぞれ数えて足す）。効きは `k1` で頭打ちになる。
    #[default]
    Count,
    /// 当たったかどうかだけ（1 行 1 回）。
    Binary,
}

/// `search` の節の切り方。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SectionsConfig {
    /// これより長い節は、当たった行の前後だけを範囲にする。
    #[serde(default = "default_section_max_lines")]
    pub max_lines: usize,
    /// 長い節で、当たった行の前後に含める行の数。
    #[serde(default = "default_window")]
    pub window: usize,
    /// 本文（前後の空白を除く）がこの文字数より短い行は、当たりに数えない（見出しの行は数える）。
    #[serde(default)]
    pub min_chars: usize,
    /// 範囲の点の決め方。
    #[serde(default)]
    pub score: SectionScore,
    /// 脚注の定義の行（`[^id]: 出典`）を当たりに数えない（日付の取り出し元としては使う）。
    #[serde(default = "default_true")]
    pub skip_footnotes: bool,
    /// 行の点（BM25）の tf の数え方。
    #[serde(default)]
    pub tf: TermFrequency,
    /// BM25 の k1（tf の効きの頭打ち。0 なら回数を数えないのと同じ）。
    #[serde(default = "default_k1")]
    pub k1: f64,
    /// BM25 の b（行の長さの補正。0 なら長さによらない、1 なら長さに比例して軽くする）。
    #[serde(default = "default_b")]
    pub b: f64,
    /// 同じ文の範囲（当たった行の中身が上位の範囲の本文にすべて含まれるもの）を、上位・新しい記録の枠を使わず、
    /// 上位の範囲の `also` に回す。
    #[serde(default = "default_true")]
    pub merge_same: bool,
}

impl Default for SectionsConfig {
    fn default() -> Self {
        SectionsConfig {
            max_lines: default_section_max_lines(),
            window: default_window(),
            min_chars: 0,
            score: SectionScore::default(),
            skip_footnotes: true,
            tf: TermFrequency::default(),
            k1: default_k1(),
            b: default_b(),
            merge_same: true,
        }
    }
}

/// `search` で足す新しい記録と、行の日付の取り方。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentConfig {
    /// 関連度の上位のあとに足す、日付の新しい範囲の数。
    #[serde(default = "default_recent_count")]
    pub count: usize,
    /// 行の日付の取り出し元（先に書いたものから探す）。空なら日付を使わない。
    #[serde(default)]
    pub date_sources: Vec<String>,
    /// `table_row` で、1 列目より先に見る列の名前。
    #[serde(default)]
    pub table_columns: Vec<String>,
    /// 新しい記録を、関連度の上位の次の何範囲から選ぶか（0 は候補すべて）。
    #[serde(default = "default_recent_pool")]
    pub pool: usize,
}

impl Default for RecentConfig {
    fn default() -> Self {
        RecentConfig {
            count: default_recent_count(),
            date_sources: Vec::new(),
            table_columns: Vec::new(),
            pool: default_recent_pool(),
        }
    }
}

impl RecentConfig {
    /// 日付の取り出し元（読めないものは設定を読むときにエラーにしてある）。
    pub fn sources(&self) -> Vec<DateSource> {
        self.date_sources
            .iter()
            .filter_map(|s| DateSource::parse(s))
            .collect()
    }
}

/// `search` で必ず出す範囲。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MustReadConfig {
    /// 見出しを探す主題のページの数（順位の上から）。
    #[serde(default = "default_must_topics")]
    pub topics: usize,
    /// 見出しにこの語のどれかを含む節を、必ず出す。
    #[serde(default)]
    pub headings: Vec<String>,
    /// 必ず出す節の行数の上限（超えたら先頭から）。
    #[serde(default = "default_must_max_lines")]
    pub max_lines: usize,
    /// 決まったページで、当たった範囲の上位を必ず出す。
    #[serde(default)]
    pub pages: Vec<MustReadPage>,
    /// 主題のページに効く未解決のページ（食い違いなど）を必ず出す。
    #[serde(default)]
    pub open_issues: Option<OpenIssues>,
}

/// 主題のページに効く未解決のページの宣言（type・状態・主題のページを指すキーはバンドルが決める）。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenIssues {
    /// ページの `type`。
    #[serde(rename = "type")]
    pub okf_type: String,
    /// 未解決を表す frontmatter のキーと値（省略すれば、その type のページはすべて未解決）。
    #[serde(default)]
    pub unresolved: Option<KeyValue>,
    /// 効く先のページを指すキー（パスの欄。OKF 0.3 §6 の規則で解決する）。
    pub link_key: String,
}

/// frontmatter のキーと値。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyValue {
    /// キー。
    pub key: String,
    /// 値（文字列・真偽値・数）。frontmatter の値と文字列にして比べる。
    pub value: toml::Value,
}

impl KeyValue {
    /// 値を文字列にしたもの。
    pub fn value_string(&self) -> String {
        match &self.value {
            toml::Value::String(s) => s.clone(),
            v => v.to_string(),
        }
    }
}

/// ほかのページから作られたページの宣言。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedConfig {
    /// 表の 1 行が 1 ページから作られたページ。
    #[serde(default)]
    pub pages: Vec<DerivedPage>,
}

/// 表の行が、ある列のリンク先のページから作られたページ。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedPage {
    /// ページの glob。
    pub path: String,
    /// 元のページへのリンクがある列（1 始まり）。セルの最初のリンクを使う。
    pub link_column: usize,
}

/// ページの状態（OKF 0.3 §5.4）の扱い。キーの名前は仕様で決まっているので、宣言しなくても効く。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusConfig {
    /// `status: deprecated` と一覧にない値のページの点（と主題の度合い）に掛ける倍率（0〜1。1 で無効）。
    #[serde(default = "default_demote")]
    pub demote: f64,
    /// `deprecated` のページの範囲に、`superseded_by` をたどった置き換え先を添える。
    #[serde(default = "default_true")]
    pub follow: bool,
    /// 範囲のページを `superseded_by` で指している（置き換えられた）前のページを、`[search.timeline]
    /// chain_max` 段までさかのぼって範囲に添える。
    #[serde(default = "default_true")]
    pub back: bool,
    /// バンドル独自の「置き換えた前のページを指すキー」（値はパス）。`superseded_by` の逆向きとして扱う。
    #[serde(default)]
    pub supersedes_keys: Vec<String>,
    /// 必ず読む範囲・関連度の上位の範囲のページが置き換えた前のページ（1 段だけ）を、必ず読む範囲として足す
    /// （`[search.must_read] max_lines` 行まで）。
    #[serde(default)]
    pub back_ranges: bool,
}

impl Default for StatusConfig {
    fn default() -> Self {
        StatusConfig {
            demote: default_demote(),
            follow: true,
            back: true,
            supersedes_keys: Vec::new(),
            back_ranges: false,
        }
    }
}

fn default_demote() -> f64 {
    0.5
}

impl Default for MustReadConfig {
    fn default() -> Self {
        MustReadConfig {
            topics: default_must_topics(),
            headings: Vec::new(),
            max_lines: default_must_max_lines(),
            pages: Vec::new(),
            open_issues: None,
        }
    }
}

/// `search` で出す、日付つきの行の時系列の一覧。行の意味（決定・結論など）は okfast には分からないので、
/// 種類と変更の印はパターン（部分一致の文字列）で宣言させる。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineConfig {
    /// 一覧に出す行の数の上限（`okfast search --timeline N` で変えられる。0 なら出さない）。
    #[serde(default = "default_timeline_max")]
    pub max: usize,
    /// 行の種類。行にパターンがあれば、その名前を付ける（先に書いたものから）。
    #[serde(default)]
    pub kinds: Vec<TimelineKind>,
    /// 変更の印。行にこのパターンがあれば、後の日付の記録で変更されたとみなす。`{date}` の部分を変更先の
    /// 日付として読む。
    #[serde(default)]
    pub superseded: Vec<String>,
    /// 種類の付いた行（と変更の印のある行）だけを一覧に出す。`false` なら日付の取れる行すべて。
    #[serde(default = "default_true")]
    pub kinds_only: bool,
    /// 検索語に当たった行（と変更の印のある行）だけを一覧に出す。`false` なら返した範囲の行すべて。
    #[serde(default = "default_true")]
    pub hits_only: bool,
    /// 変更の印の行から変更先をたどる段数の上限（1 以上）。
    #[serde(default = "default_chain_max")]
    pub chain_max: usize,
    /// 一覧の行を変更先とする変更の印の行（前の行）を、バンドル全体から探して添える（`chain_max` 段まで）。
    /// 前の行が一覧にも返した範囲にもなければ、一覧に足す。
    #[serde(default = "default_true")]
    pub back: bool,
    /// 一覧を `max` 行に切るとき、変更のつながり（変更の印の行・その変更先の行・前の行）に先に使う行数の
    /// 合計（数か `"all"`。0 なら日付の順だけで切る）。
    #[serde(default = "default_chain_rows")]
    pub chain_rows: Limit,
    /// 変更のつながり 1 つから出す行数（数か `"all"`。1 なら `chain_from` の端の 1 行だけ）。
    #[serde(default)]
    pub chain_depth: Limit,
    /// 変更のつながりの行を、どちらの端から取るか（`latest`: 最新の結論から、`earliest`: 最初の結論から）。
    #[serde(default)]
    pub chain_from: ChainFrom,
    /// 一覧の並び（`desc`: 新しい順、`asc`: 古い順）。
    #[serde(default)]
    pub order: Order,
}

fn default_chain_rows() -> Limit {
    Limit::Rows(10)
}

/// 行数の上限（数か `"all"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Limit {
    /// この行数まで。
    Rows(usize),
    /// 上限なし。
    #[default]
    All,
}

impl Limit {
    /// 行数（`All` は `usize::MAX`）。
    pub fn get(self) -> usize {
        match self {
            Limit::Rows(n) => n,
            Limit::All => usize::MAX,
        }
    }
}

impl std::str::FromStr for Limit {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("all") {
            return Ok(Limit::All);
        }
        s.parse()
            .map(Limit::Rows)
            .map_err(|_| format!("「{s}」は 0 以上の数か all"))
    }
}

impl std::fmt::Display for Limit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Limit::Rows(n) => write!(f, "{n}"),
            Limit::All => f.write_str("all"),
        }
    }
}

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Rows(usize),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Rows(n) => Ok(Limit::Rows(n)),
            Raw::Text(s) => s.parse().map_err(serde::de::Error::custom),
        }
    }
}

/// 一覧の並び。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    /// 新しい順。
    #[default]
    Desc,
    /// 古い順。
    Asc,
}

impl std::str::FromStr for Order {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        match s.trim() {
            "desc" => Ok(Order::Desc),
            "asc" => Ok(Order::Asc),
            _ => Err(format!("「{s}」は desc か asc")),
        }
    }
}

/// 変更のつながりの行を取る端。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChainFrom {
    /// 最新の結論の側から。
    #[default]
    Latest,
    /// 最初の結論の側から。
    Earliest,
}

impl std::str::FromStr for ChainFrom {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        match s.trim() {
            "latest" => Ok(ChainFrom::Latest),
            "earliest" => Ok(ChainFrom::Earliest),
            _ => Err(format!("「{s}」は latest か earliest")),
        }
    }
}

impl Default for TimelineConfig {
    fn default() -> Self {
        TimelineConfig {
            max: default_timeline_max(),
            kinds: Vec::new(),
            superseded: Vec::new(),
            kinds_only: true,
            hits_only: true,
            chain_max: default_chain_max(),
            back: true,
            chain_rows: default_chain_rows(),
            chain_depth: Limit::All,
            chain_from: ChainFrom::Latest,
            order: Order::Desc,
        }
    }
}

impl TimelineConfig {
    /// 一覧に出せる行があるか（種類か変更の印が宣言されているか、`kinds_only = false`）。`hits_only` は見ない。
    pub fn is_declared(&self) -> bool {
        !self.kinds.is_empty() || !self.superseded.is_empty() || !self.kinds_only
    }
}

/// 時系列の一覧の行の種類。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineKind {
    /// 種類の名前（例: `decision`）。
    pub name: String,
    /// 行にこの文字列があれば、この種類にする。
    pub pattern: String,
}

/// 当たった範囲の上位を必ず出すページ。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MustReadPage {
    /// ページの glob。`exclude` に当たるページでもよい。
    pub path: String,
    /// 出す範囲の数。
    #[serde(default = "default_must_page_top")]
    pub top: usize,
    /// 当たった行の前後に含める行の数。指定すると節の長さによらず切り出す（0 なら当たった行だけ）。
    /// 省略すると `[search.sections]` と同じ切り方。
    #[serde(default)]
    pub window: Option<usize>,
}

fn default_topic_keys() -> Vec<String> {
    vec!["title".to_string()]
}
fn default_section_max_lines() -> usize {
    40
}
fn default_window() -> usize {
    4
}
fn default_recent_pool() -> usize {
    60
}
fn default_timeline_max() -> usize {
    30
}
fn default_chain_max() -> usize {
    8
}
fn default_k1() -> f64 {
    1.2
}
fn default_b() -> f64 {
    0.5
}
fn default_recent_count() -> usize {
    4
}
fn default_must_topics() -> usize {
    2
}
fn default_must_max_lines() -> usize {
    60
}
fn default_must_page_top() -> usize {
    3
}

fn default_split() -> Vec<String> {
    vec!["、".to_string(), ",".to_string()]
}
fn default_true() -> bool {
    true
}
fn default_short_max() -> usize {
    3
}

impl Config {
    /// 文字列から読む。
    pub fn parse(src: &str, path: Option<&Path>) -> Result<Self> {
        let err = |message: String| Error::Config {
            path: path.map(Path::to_path_buf),
            message,
        };
        let c: Config = toml::from_str(src).map_err(|e| {
            let mut m = e.to_string();
            // 0.7.0 で名前を変えた節
            if m.contains("unknown field `stale`") {
                m.push_str("\n[stale] は 0.7.0 で [drift] に名前を変えた（okfast stale は stale_after を見るコマンドになった）。[drift] に書き換える");
            }
            err(m)
        })?;
        for s in &c.search.recent.date_sources {
            if DateSource::parse(s).is_none() {
                return Err(err(format!(
                    "[search.recent] date_sources の「{s}」は読めない（table_row・frontmatter:<キー>・footnote_source・heading のどれか）"
                )));
            }
        }
        for p in &c.search.must_read.pages {
            crate::selector::compile_glob(&p.path)?;
        }
        let tl = &c.search.timeline;
        for k in &tl.kinds {
            if k.name.trim().is_empty() || k.pattern.is_empty() {
                return Err(err(format!(
                    "[search.timeline] kinds の name・pattern は空にできない（name = \"{}\", pattern = \"{}\"）",
                    k.name, k.pattern
                )));
            }
        }
        for p in &tl.superseded {
            if p.is_empty()
                || p == crate::timeline::DATE_SLOT
                || p.matches(crate::timeline::DATE_SLOT).count() > 1
            {
                return Err(err(format!(
                    "[search.timeline] superseded の「{p}」は読めない（{{date}} のほかに文字が要り、{{date}} は 1 つまで）"
                )));
            }
        }
        if let Some(d) = c.search.derived.pages.iter().find(|d| d.link_column == 0) {
            return Err(err(format!(
                "[search.derived] pages の link_column は 1 から数える（path = \"{}\"）",
                d.path
            )));
        }
        if tl.chain_max == 0 {
            return Err(err(
                "[search.timeline] chain_max は 1 以上（変更先をたどる段数の上限）".into(),
            ));
        }
        if !(0.0..=1.0).contains(&c.search.status.demote) {
            return Err(err(format!(
                "[search.status] demote は 0〜1（今 {}）",
                c.search.status.demote
            )));
        }
        if !(0.0..=1.0).contains(&c.drift.min_score) {
            return Err(err(format!(
                "[drift] min_score は 0 から 1 まで（{}）",
                c.drift.min_score
            )));
        }
        for w in &c.search.topic.weights {
            if !(w.weight.is_finite() && w.weight >= 0.0) {
                return Err(err(format!(
                    "[search.topic] weights の weight は 0 以上（今 {}）",
                    w.weight
                )));
            }
            Selector::compile(&w.pages)?;
        }
        let sc = &c.search.sections;
        if !(sc.k1.is_finite() && sc.k1 >= 0.0) {
            return Err(err(format!("[search.sections] k1 は 0 以上（{}）", sc.k1)));
        }
        if !(0.0..=1.0).contains(&sc.b) {
            return Err(err(format!(
                "[search.sections] b は 0 から 1 まで（{}）",
                sc.b
            )));
        }
        Ok(c)
    }

    /// ファイルから読む。
    pub fn load(path: &Path) -> Result<Self> {
        let src = std::fs::read_to_string(path).map_err(|e| Error::Io {
            path: path.to_path_buf(),
            source: e,
        })?;
        Self::parse(&src, Some(path))
    }

    /// `explicit` があればそれを、なければ `<bundle>/okfast.toml` を読む。どちらもなければ既定値。
    pub fn discover(bundle: &Path, explicit: Option<&Path>) -> Result<(Self, Option<PathBuf>)> {
        if let Some(p) = explicit {
            return Ok((Self::load(p)?, Some(p.to_path_buf())));
        }
        let p = bundle.join(FILE_NAME);
        if p.is_file() {
            Ok((Self::load(&p)?, Some(p)))
        } else {
            Ok((Self::default(), None))
        }
    }
}

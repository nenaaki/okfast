//! okfast — OKF 0.3 を最高速で扱うためのライブラリ。
//!
//! - [`bundle`] — バンドルの読み込み（frontmatter は未知のキーごと保持）
//! - [`config`] — バンドルごとの設定 `okfast.toml`
//! - [`aliases`] — 設定に従って同義語の辞書を作る
//! - [`search`] — 同義語で言い換える行単位の検索
//! - [`ranges`] — 見出しの節を単位に、読む範囲を BM25 の順位で返す検索
//! - [`sections`] — 本文を見出しで節に分ける
//! - [`dates`] — 行の日付の取り出し（設定の `date_sources` に従う）
//! - [`stale`] — `stale_after`（OKF 0.3 §5.5）を過ぎたページ
//! - [`drift`] — 最新の結論に追いついていない記述の候補（本文からの推測）
//! - [`timeline`] — search が返した範囲の、日付つきの行の時系列の一覧
//! - [`eval`] — 正解のファイルで、検索だけの評価（上位 k 件に正解の行が入るか）を流す
//! - [`daemon`] — すべてをメモリに持ち、ファイルの変更を監視して答える常駐プロセス
//! - [`mcp`] — AI のクライアントからツールとして呼ばれる MCP サーバー

pub mod aliases;
pub mod bundle;
pub mod cache;
pub mod check;
pub mod command;
pub mod config;
pub mod daemon;
pub mod dates;
pub mod dedupe;
pub mod drift;
pub mod error;
pub mod eval;
pub mod families;
pub mod freshness;
pub mod frontmatter;
pub mod init;
pub mod markdown;
pub mod mcp;
pub mod normalize;
pub mod ranges;
pub mod search;
pub mod sections;
pub mod selector;
pub mod stale;
pub mod status;
pub mod textindex;
pub mod timeline;

pub use error::{Error, Result};

/// 対応する OKF 仕様のバージョン。
pub const OKF_VERSION: &str = "0.3";

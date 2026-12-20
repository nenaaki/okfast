# OKF 0.3 仕様メモ

- 正本: https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md （Version 0.3）
- `GoogleCloudPlatform/knowledge-catalog/okf/` と `GoogleCloudPlatform/open-knowledge-format` は更新の止まった写し（v0.2）。使わない
- okfast は v0.2 との互換（§12.1 のフォールバック）を持たない。`okf_version` の宣言によらず 0.3 として読む

## okfast に効く節

| 節 | 内容 | okfast での扱い |
|---|---|---|
| §3.1 | `index.md`・`log.md` は予約名。概念として扱ってはならない | `bundle::RESERVED` |
| §3.2 | 空でない `type` を持つ frontmatter のある `.md` だけが概念。frontmatter や `type` のない `.md` は読み飛ばす（validator は警告するのが望ましい）。`.` で始まる名前はバンドルに含まれない。root の外に出るシンボリックリンクはたどらない | `Bundle::pages` が概念、`Bundle::skipped` がそれ以外。`config check` が挙げる。`grep` も概念だけを読む |
| §4 | frontmatter は YAML 1.2 の core schema のマッピング。重複したキーは拒んでもよい | `yaml-rust2`（`yes`・`on` は文字列のまま） |
| §4.1 | 必須は `type` だけ。未知の type・キーを拒んではならない。拡張キーは `x-<producer>-<name>` | 設定例のキーもこの形にする |
| §4.2 | 本文は CommonMark ＋ GFM の表 ＋ `[^label]` の脚注 | `markdown.rs` |
| §5 | 時刻のキー（`generated.at`・`verified[].at`・`stale_after`・`sources[].last_modified`・`usage_window.from`/`to`）は RFC 3339 の `date-time`（オフセット必須）か `full-date`（その日の UTC の 0 時）だけ | `dates::parse_timestamp` |
| §5.4 | `status`: `draft`・`stable`（既定）・`deprecated`。一覧にない値は `stable` ではない。`superseded_by` は `deprecated` のときだけ意味を持つパスの欄 | #20 で使う |
| §5.5 | `stale_after` は絶対時刻。`now >= stale_after` で stale（「もう一度確かめる」の意味で、誤りではない）。読めない値を新しいものとして扱ってはならない。鮮度は `stale_after` だけから計算するのが望ましい | #24 で `okfast stale` をこれに合わせる |
| §6 | リンクとパスの欄の解決: URI スキームがあれば外部、`/` で始まれば root から、それ以外はファイルのディレクトリから。root の外は外部で、ローカルのファイルとして読んではならない。値は URI 参照（`%XX` を戻す）。大文字と小文字を区別する | `markdown::resolve_path` |
| §6.2 | パスの欄: `resource`・`sources[].resource`・`computation`・`executor.resource`・`attester.resource`・`superseded_by` | `markdown::resolve_path` |
| §6.4 | バンドルのグラフ: 概念へのリンクと、概念に解決されるパスの欄が有向の辺 | #21 で使う |
| §8.1 | root の `index.md` の frontmatter: `okf_version`・`title`・`description`・`license` | `bundle::read_meta`。`config check` が版を表示する |
| §11.2 | null・空文字・空リストはキーがないのと同じ。リストの欄のスカラーは 1 件（カンマで分けない）。未知の値は保ったまま扱う | `Frontmatter::get`・`Frontmatter::strings` |
| §12 | 知らない版を宣言したバンドルも拒まず、できる範囲で読む | `config check` は所見を出すだけ |

## v0.2 からの破壊的な変更（§13.1）

1. `/` で始まらないパスの欄は、そのファイルのディレクトリから解決する（v0.2 の例は root からの意味で書いていた）
2. 信頼の段階は、現在の `verified` だけから決める（okfast は信頼の段階を計算しないので影響なし）

# okfast

**OKF 0.3 を最高速で取り扱うための Rust 製ツールキット**

okfast は [OKF 0.3](https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md) 形式のデータを、読み込み・検証・変換・書き出しまで可能な限り高速に処理することを目的としたライブラリ兼 CLI です。

> ステータス: 開発初期。実装済みは、同義語による言い換えつきの検索（`okfast grep` / `okfast aliases`）、読む範囲（見出しの節）を BM25 の順位で返す検索（`okfast search`）、それを速く答える常駐プロセス、AI のクライアントから直接呼べる MCP サーバー（`okfast mcp`）、検索の設定を作る・確かめる道具（`okfast config`）。API は予告なく変わります。

## 目標

- **速度最優先** — ゼロコピー解析、アロケーション最小化、ストリーミング処理、必要に応じて SIMD / 並列化
- **仕様準拠** — OKF 0.3 仕様に厳密に従い、不正入力は明確なエラー位置付きで報告
- **ライブラリ + CLI** — Rust から `okfast` クレートとして利用でき、単体の `okfast` コマンドとしても使える
- **計測駆動** — すべての最適化はベンチマークで効果を確認してから採用

## 破壊的変更

okfast の版を上げると、互換のない変更が入ることがあります。上げる前にこの節を読んでください。

- **OKF の仕様が変わると、okfast も互換のない形で変わることがあります。** okfast は、そのとき最新の OKF の仕様に従います。古い版の仕様の読み方との互換は持ちません。OKF は 1.0 になるまで、マイナー版でも互換のない変更を入れてよいことになっています（仕様 §12）。そのため、仕様の版が上がると、同じバンドルでも読むページや結果が変わることがあります
- **okfast 自体も、1.0 になるまでは互換のない変更を繰り返す可能性が高いです。** コマンドやオプションの名前、出力の書式（JSON を含む）、設定ファイル（`okfast.toml`）のキー、ライブラリの API が、予告なく変わることがあります。スクリプトや AI のクライアントから使っているなら、版を固定し、上げるときは下の一覧で変更を確かめてください

### 0.11.0: 主題のページの並びの内訳・種類ごとの重み・節の見出しの一覧

| 変わったこと | 0.10 まで | 0.11.0 から | 利用者の対応 |
|---|---|---|---|
| search の出力（節の見出しの一覧） | — | 主題のページの 1 位（家族は 1 つと数え、家族のどのページも対象）のうち、当たった節が 8 以上のページで、当たった節の見出しの一覧を `## 節の見出しの一覧` に出す（1 ページ 30 行まで）。範囲・順位は変わらない | 出力を長くしたくなければ `[search.outline] enabled = false` か `--no-outline` |
| search の JSON | — | `outline`（節の見出しの一覧。なければ `[]`）と `explain`（`--explain` のときの内訳。なければ `null`）を足した | なし |
| 設定・オプション | — | `[search.topic] weights`（ページの種類ごとに、主題のページを並べる値に掛ける重み）、`[search.outline]`、search に `--explain`・`--outline`・`--no-outline`・`--outline-max`（MCP は `explain`・`outline`・`outline_max`）を足した | なし（重みは既定で空。今までと同じ並び） |
| ライブラリの API | — | `RangeOptions` に `explain`・`outline`、`RangeResult` に `explain`・`outline` を足した。`search::topic_key_terms` を足した | `RangeOptions` を項目をすべて並べて作っているなら、`..Default::default()` を足す |
| 常駐プロセス | — | やりとりの形式の版を 14 に上げた | 古い常駐プロセスは使われなくなる（自動で新しいものが立つ） |

### 0.10.0: 時系列の一覧で、変更のつながりを優先して残す

| 変わったこと | 0.9 まで | 0.10.0 から | 利用者の対応 |
|---|---|---|---|
| search の時系列（切り方） | 日付の新しい順に `max` 行で切ってから、前の行を探した | 切る前に変更のつながり（変更の印の行・変更先の行・前の行）を組み立て、つながり用の枠（`[search.timeline] chain_rows`、既定 10 行）から先に埋める。つながりの行は `kinds_only`・`hits_only` に当たらなくても残す。新しい順の行が最大 10 行押し出される | 今までに近い切り方にするなら `chain_rows = 0` |
| search の時系列（見出し） | `## 時系列（返した範囲の日付つきの行。新しい順）` | `## 時系列（返した範囲の日付つきの行と、変更のつながりの行。新しい順）`（`order = "asc"` なら `古い順`） | 見出しで探しているなら直す |
| 設定・オプション | — | `[search.timeline]` に `chain_rows`・`chain_depth`・`chain_from`・`order`、search に `--timeline-chain`・`--timeline-depth`・`--timeline-from`・`--timeline-order`（MCP は `timeline_chain` など）を足した | なし（問いに合わせて AI が使い分ける） |
| ライブラリの API | `timeline::timeline(r, bundle, cfg, max)` | `timeline::timeline(r, bundle, cfg, &View)`（`View::new(&cfg.timeline)` で設定のまま） | 呼び出しを直す |
| 常駐プロセス | — | やりとりの形式の版を 13 に上げた | 古い常駐プロセスは使われなくなる（自動で新しいものが立つ） |

### 0.9.0: 置き換えた前の結論へさかのぼる

| 変わったこと | 0.8 まで | 0.9.0 から | 利用者の対応 |
|---|---|---|---|
| search の出力（ページ） | 置き換え先へ（`superseded_by`）だけたどった | 範囲のページを `superseded_by` で指している前のページを `chain_max` 段までさかのぼり、範囲の下に `← 置き換えた前（superseded_by の逆）: …` を添える（`[search.status] back`）。JSON の範囲に `supersedes`・`supersedes_more`・`back_of` を足した。置き換え先・置き換えた前のページを指す範囲は、見出しだけの範囲を選ばない（ページの冒頭にする） | 出力を読むプログラムを確かめる。添えないなら `back = false` |
| search の時系列 | 返した範囲の中の行だけを出した | 一覧の行を変更先とする変更の印の行（前の行）を、バンドル全体から探して `｜← 前: …` を付け、一覧になければ足す（`[search.timeline] back`）。JSON の一覧の行に `previous`・`back` を足した | 今までどおりにするなら `[search.timeline] back = false` |
| ライブラリの API | — | `timeline::Entry` に `previous`・`back`、`ranges::Range` に `back_of` を足した | 構造体を直接作っているなら足す |

### 0.8.0: status・同じ文のまとめ・drift の鮮度の検査

| 変わったこと | 0.7 まで | 0.8.0 から | 利用者の対応 |
|---|---|---|---|
| search の順位（OKF 0.3 §5.4） | `status` を見なかった | `status: deprecated` と一覧にない値のページは、行の点と主題の度合いに 0.5 を掛ける（`[search.status] demote`）。`deprecated` の範囲には `superseded_by` の置き換え先を添える | 今までの順位にするなら `[search.status] demote = 1.0` |
| search の出力 | — | JSON の範囲に `status`・`superseded_by`・`open_issue` を足した。テキストの範囲の注記に `status: …`・`未解決: … に効く`、範囲の下に `→ 置き換え先…` の行が加わる | 出力を読むプログラムを確かめる |
| 同じ文の範囲 | 別々の範囲として上位の枠を使った | 当たった行の中身が上位の範囲の本文に含まれる範囲は、枠を使わず `also` にまとめる（`[search.sections] merge_same`。JSON の範囲に `also`、テキストは `＝ 同じ文: …`） | 今までどおりにするなら `merge_same = false` |
| drift の JSON | — | `kinds`・`conclusions`・`undated`・`deps`・`missing` を足した（調べなかった種類は `null`） | なし |
| 常駐プロセス | — | やりとりの形式を変えた（drift の種類） | 古い版の常駐プロセスとは別になる（自動で起動し直す） |
| ライブラリの API | — | `ranges::Range` に `open_issue`・`also` を足した。`command::DriftOptions` に `kinds` を足した | 構造体を直接作っているなら足す |
| ライブラリの API（借用） | 値を複製して返した・受け取った | `Frontmatter::string`・`strings`・`okf_type` と `Page::title` は `Cow<str>`（文字列の値は借りる）。`search::Options`・`ranges::RangeOptions`・`drift::Options`・`stale::Options`・`eval::Options` の一覧（`paths`・`exclude`・`topic_keys`・`ks`）は `&[…]`。`Query::boost` は `Vec<&str>`。`status::Status` は借用の寿命を持つ | 持ち続けるなら `into_owned()`・`to_vec()`。構造体を作るところは `&` を付ける |

### 0.7.0: OKF 0.3 に対応し、OKF 0.2 との互換をなくした

対応する仕様を OKF 0.2 から [OKF 0.3](https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md) に上げました。**v0.2 の読み方への互換（仕様 §12.1 のフォールバック）は入れていません。** バンドルの `okf_version` が 0.2 でも、宣言がなくても、0.3 として読みます。

| 変わったこと | 0.6 まで | 0.7.0 から | 利用者の対応 |
|---|---|---|---|
| 概念の判定（§3.2） | 予約名（`index.md`・`log.md`）と `.` で始まる名前を除く、すべての `.md` を読んだ | frontmatter に空でない `type` がある `.md` だけを読む。`grep` も含め、どのコマンドも `type` のない `.md`（`README.md` など）を読まない | 検索させたいページに `type` を付ける。`okfast config check` が、読まない `.md` を挙げる |
| frontmatter が読めない `.md` | 空の frontmatter として読んだ | 概念ではないので読まない | `config check` が理由つきで挙げる。YAML を直す |
| root の外を指すシンボリックリンク（§3.2） | `.md` のファイルへのリンクは読んだ | 読まない | バンドルの中に置く |
| 空の値（§11.2） | `title: ""` などを値として使った | null・空文字・空リストは、キーがないのと同じに扱う（`title` が空ならファイル名を題名にする） | なし |
| `okfast stale`（§5.5） | 最新の結論に追いついていない記述の候補（本文からの推測）を出した | `stale_after` を過ぎたページだけを出す。今までの機能は `okfast drift` に移した | 今までの使い方は `stale` を `drift` に読み替える（CLI・MCP のツール名・`Bash(okfast drift:*)` の許可） |
| 設定 `[stale]` | `min_score`・`max` | `[drift]` に名前を変えた。`[stale]` は知らない節としてエラーになる | `okfast.toml` の `[stale]` を `[drift]` に書き換える |
| search の JSON | — | 範囲に `stale`（`stale_after` が切れているか書式の誤り）を足した。テキストの範囲の注記にも出す | なし |
| search の主題のページ | — | `[families]` で、結論のページと経緯のページなどを 1 つの主題として並べられる。JSON の `topics` に `family` を足した（宣言がなければ `null`） | 分けたページがあるなら `[families]` を宣言する（`okfast config init` が提案する） |
| ライブラリの API | — | `ranges::search_ranges` が `&Families` を取る。`RangeResult::topics` は `Topic`（`rel`・`share`・`family`）の並び | ライブラリから使っているなら `Families::new(&bundle, &config.families)` を渡す |
| `generated.at` の書式（§5） | 先頭の日付（`2026/01/10` も）を読んだ | RFC 3339 の日時（オフセット必須）か日付（`2026-01-10`）だけを読む。オフセットのない日時は読まない | 年のない日付の年を `generated.at` から決めているなら、書式を §5 にそろえる |


[GitHub Releases](https://github.com/nenaaki/okfast/releases) から、使う環境のファイルを取ってきて展開し、`okfast`（Windows は `okfast.exe`）を PATH の通ったディレクトリに置きます。

| 環境 | ファイル |
|---|---|
| Windows (x64) | `okfast-<版>-x86_64-pc-windows-msvc.zip` |
| Linux・WSL (x64) | `okfast-<版>-x86_64-unknown-linux-musl.tar.gz`（静的リンク。glibc の版によらず動く） |

```sh
# Linux・WSL の例
tar xzf okfast-<版>-x86_64-unknown-linux-musl.tar.gz
install -m 755 okfast-<版>-x86_64-unknown-linux-musl/okfast ~/.local/bin/
okfast --version
```

展開したフォルダの `skills/` に、Claude Code 用のスキルが入っています（[AI に使わせる](#ai-に使わせるgrep-より優先させる) を参照）。`SHA256SUMS.txt` でファイルを確かめられます。

更新するときは、新しい実行ファイルで置き換えるだけです。常駐プロセスは次の問い合わせで新しい版に入れ替わります。

ソースから入れる場合は `cargo install --git https://github.com/nenaaki/okfast`（Rust 1.85 以上）。

確かめた環境は Windows 11 と WSL2（Ubuntu 24.04）です。macOS は試していません。

リリースの作り方（開発者向け）: `Cargo.toml` の `version` を上げてコミットし、`v<版>` のタグ（例: `v0.1.0`）を push すると、GitHub Actions がテストを回して Windows 版と Linux 版を作り、Releases に置きます（`.github/workflows/release.yml`）。

## 必要環境（開発）

- Rust stable（`rust-toolchain.toml` で固定。rustup が自動で取得します）
- コンポーネント: `rustfmt`, `clippy`, `rust-src`

```sh
# rustup 未導入の場合（Windows）
winget install Rustlang.Rustup
```

Windows で GNU ツールチェーン（`x86_64-pc-windows-gnu`）を使う場合は、`windows-sys` などのビルドに MinGW-w64 の `dlltool` が必要です。

```sh
winget install BrechtSanders.WinLibs.POSIX.UCRT   # インストール後、ターミナルを再起動
```

## ビルドと実行

```sh
cargo build --release          # 最適化ビルド (LTO fat, codegen-units=1)
cargo run --release -- <args>  # CLI 実行
cargo test                     # テスト
cargo bench                    # ベンチマーク (criterion, target/criterion/report/index.html)
```

ローカルマシン専用にさらに速くしたい場合:

```sh
RUSTFLAGS="-C target-cpu=native" cargo build --release
```

## 使い方

```sh
okfast -b <バンドルの root> grep "Widget Pro"           # 同義語の辞書で言い換えて検索する
okfast -b <root> grep "部品表|BOM" 在庫                # | は自分で並べる言い換え。語を複数並べると、どれかに当たる行を出す
okfast -b <root> grep --no-aliases WP                  # 言い換えない
okfast -b <root> grep --all ウィジェットプロ             # 設定の exclude を無視してすべてのページを検索する
okfast -b <root> grep -c WP / grep -l WP              # ページごとの行数だけ / パスだけを出す（順位順）
okfast -b <root> grep -C 2 -m 20 WP                   # 前後 2 行つき、1 ページ 20 行まで
okfast -b <root> grep --full WP                       # 上限なしですべて出す
okfast -b <root> grep --json WP                       # 1 行の JSON で出す（プログラム・試験用）
okfast -b <root> search "Widget Pro" 価格              # 読む範囲（見出しの節）を関連度の順に返す（下の「読む範囲を返す検索」）
okfast -b <root> stale                                # stale_after を過ぎたページ（下の「期限の切れたページ」）
okfast -b <root> drift                                # 変更の印を付け忘れた、古いままの記述の候補（下の「古いままの記述の候補」）
okfast -b <root> aliases "Widget Pro" [--json]        # 何に言い換えられるかだけを表示する
okfast -b <root> eval gold.json [--compare new.toml]  # 正解のファイルで検索だけの評価を流す（下の「検索の評価」）
okfast -b <root> config init > okfast.toml           # バンドルを走査して設定の下書きを作る
okfast -b <root> config check                        # 設定をバンドルに当てて確かめる（警告なしで終了コード 0）
okfast config reference                              # 設定の書式の説明
okfast -b <root> mcp                                 # MCP サーバーとして動く（下の「MCP サーバー」）
```

出力は、AI が 1 回の呼び出しで次に読むページを決められる形にしています。

- ページを順位付けして上から出します。順位は、主題のページ（辞書が指すページ）→ 当たった語の種類が多い → 題名に当たった → 見出し（`#` の行）に当たった → 当たった行が多い、の順です
- 各ページの前に `# ページ: パス「題名」 N 行・語 a/b` の行が付き、続けて `パス:行番号:内容` を出します。`-C N` で前後の行も出します（前後の行は `パス-行番号-内容`、離れた塊のあいだは `--`）
- 既定では 1 ページ 5 行（`-m`）、30 ページ（`--max-pages`）、1 行 300 文字（`--max-columns`）、全体で約 1 万文字（`--max-chars`）までにします。出さなかった行は行番号で、出さなかったページはパスと行数の一覧で示します。`--full` で上限なし
- 全体の上限は、Claude Code が長い出力をファイルに逃がす（読み直しに手間が増える）のを避けるためです
- 先頭の `#` 行に、言い換えの内容とその出所（`glossary/別名表.md:12` のようなページと行）、主題のページ、件数が出ます
- 終了コードは、当たりありが 0、当たりなしが 1、エラーが 2 です

### JSON の出力

`grep --json` は、結果を 1 行の JSON で出します。検索だけの試験（順位・行番号の比べ合わせ）や、ほかのプログラムから使うためのものです。

```json
{"terms":[{"term":"Widget","added":["WP"],"conditional":[{"when":"path=references/**","names":["ウィジェト"]}],"boost":["notes/widget.md"],"lines":12}],
 "total_lines":12,"total_pages":3,"searched":40,"excluded":2,"exclude":["glossary/**"],
 "pages":[{"rank":1,"path":"notes/widget.md","title":"Widget Pro","lines":8,"terms":1,"title_hit":true,"heading_hits":1,"boosted":true,
           "hits":[{"line":5,"text":"WP の価格は…"}]}]}
```

- `pages` は当たったページを順位順にすべて並べます。`hits`（当たった行）は、上位 `--max-pages` ページに 1 ページ `-m` 行まで付けます（`lines` は省く前の行数）。行は `--max-columns` で切ります。`--full` で全部
- `terms[].lines` は語ごとの当たった行の数、`terms` はそのページで当たった語の種類の数、`boosted` は主題のページ
- `-C`・`-c`・`-l`・`--pages` とは一緒に使えません。`--max-chars` は使いません

### 読む範囲を返す検索（`okfast search`）

`grep` は当たった行を返し、どこからどこまでを Read するかは AI が決めます。けれども、答えの行そのものには検索語が入っていないことが多く（同じ節の別の行に語がある）、当たった行の周りだけを読むと取りこぼします。`search` は、結果を **読む範囲（ページ:開始行-終了行）** で返します。

```sh
okfast -b <root> search "Widget Pro" 価格          # 関連度の上位 8 範囲（1 ページ 2 範囲まで）
okfast -b <root> search -n 5 --per-page 1 価格     # 上位 5 範囲、1 ページ 1 範囲まで
okfast -b <root> search --since 2026-01-01 価格    # その日以降の日付の範囲だけ
okfast -b <root> search --sort date 価格           # 日付の新しい順
okfast -b <root> search --recent 0 価格            # 新しい記録を足さない
okfast -b <root> search --path "meetings/**" 価格  # この glob のページだけ（複数可。exclude のページも含める）
okfast -b <root> search --body 3 価格              # 必ず読む範囲と上位 3 範囲の本文も返す（合計 400 行まで）
okfast -b <root> search --timeline 10 価格         # 時系列の一覧を 10 行まで（既定は設定の [search.timeline] max）
okfast -b <root> search --timeline-depth 1 価格    # 変更のつながりごとに最新の結論だけ（「今どうなっている？」）
okfast -b <root> search --timeline-order asc 価格  # 時系列の一覧を古い順に（経緯を時間の順に）
okfast -b <root> search --outline-max 10 価格      # 節の見出しの一覧を 1 ページ 10 行まで（--no-outline で出さない）
okfast -b <root> search --explain 価格             # 主題のページの並びの内訳も出す（設定を直すとき）
okfast -b <root> search --json 価格                # 1 行の JSON
```

```text
# search: Widget Pro ／ 価格
# 主題のページ（点を上げる）: notes/widget.md
# 当たり: 12 行・6 範囲 / 3 ページ（検索 40 ページ）
## 必ず読む範囲（見出しや決まったページで選んだもの。関連度によらない）
notes/widget.md:18-21［§概要 > 未決｜credibility: A］
  （語の当たりはない）
## 関連度の上位
notes/widget.md:10-16［2026-03-02｜§概要 > 価格｜credibility: A］
  10: ## 価格
  11: 価格は次のとおり。
## 新しい記録（関連度の上位に入らなかったもの）
notes/meeting.md:6-7［2026-04-01｜§議題］
  7: WP の価格について、値下げの声が出た。
# ほかの範囲（順位順）: notes/a.md:3-9, …
```

- **結果の単位は節**です。節は見出し（`#`〜`######`）の行から次の見出しの手前まで。答えの行に語がなくても、同じ節に当たりがあれば範囲に入ります。40 行（`[search.sections] max_lines`）を超える節は、当たった行の前後 4 行（`window`）だけを切り出し、`節 a-b の一部` と示します
- **順位は BM25** です。行を 1 つの文書とみなし、ありふれた語は軽く、珍しい語は重く、短い行ほど重く、行の中で何度も出る語ほど重く数えます（回数の効きは頭打ちにする。`[search.sections]` の `tf`・`k1`・`b`）。脚注の定義の行（`[^id]: 出典`）とリンクの行き先（`](...)` の中）は当たりに数えません
- **主題のページは点を上げます**。題名（`[search] topic_keys` で説明・タグなども足せる）か辞書の boost に当たった語の idf の割合 `share` を取り（`[search] topic_idf = "pages"` なら、語の重さを題名・説明・タグに語が入るページの数で測る）、そのページの行の点に `1 + share` を掛けます。全部の語に当たるページほど強く上がり、ありふれた 1 語だけが当たるページが上位を占めることはありません
- **置き換えられたページは下げます**。`status: deprecated` と、仕様の一覧にない `status` のページ（OKF 0.3 §5.4）は、点に 0.5（`[search.status] demote`）を掛けます。`deprecated` のページの範囲には、`superseded_by` をたどった置き換え先（`→ 置き換え先（superseded_by）: パス:行-行`）を添えます。逆に、範囲のページが置き換えた前のページ（そのページを `superseded_by` で指している `deprecated` のページ）は `← 置き換えた前（superseded_by の逆）: パス:行-行［日付｜§見出し］` として添えます（`[search.status] back`。バンドル独自の前を指すキーは `supersedes_keys`、前のページを必ず読む範囲に足すなら `back_ranges = true`）。「〜って決まってたよね？」「いつ変わった？」のように、最新の結論だけが当たる問いで前の結論を落とさないためです
- **同じ文の範囲はまとめます**。決定の一覧の行と決定のページのように、当たった行の中身がすでに選んだ範囲の本文に含まれる範囲は、上位の枠を使わず `＝ 同じ文: パス:行-行` として添えます（`[search.sections] merge_same`）。1 行 1 ページの一覧は `[search.derived]` で宣言すると、行をリンク先のページの範囲に置き換えます
- **主題のページの並び**は、`share` に種類の重み（`[search.topic] weights`）を掛けた値の高い順（同じなら当たった行の多い順）です。会議の記録がまとめのページ（論点・要件など）と同じ `share` になって上に来るなら、`{ pages = { type = "Meeting" }, weight = 0.5 }` のように下げます。重みは並び（と必ず読む範囲）にだけ効き、行の点は変えません。並びの内訳（語ごとの重さ、どのキーで当たったか、status の倍率、種類の重み、家族）は `--explain` で `## 主題のページの内訳` に出ます
- **分けたページは 1 つの主題として並べます**（`[families]` で宣言したとき）。結論のページと経緯のページ（`<名前>_経緯.md` など）を家族にすると、当たりの多い経緯のページが結論のページを主題のページの上位から押し出さず、必ず読む範囲も結論のページから取ります
- 範囲の点は、当たった行の点を高い順に並べて 1・1/2・1/4… を掛けて足したもの（`[search.sections] score = "decay"`）。何行にもわたって当たる節が、1 行だけかする節より上に来ます。並びは点の高い順（同点なら日付の新しい順）です
- **新しい記録**: 上位のあとに、日付の新しい範囲を 4 件（`[search.recent] count`）足します。候補は上位のすぐ下の 60 範囲（`pool`）で、関連度のごく低い予定や「関連」の節は選びません。行の日付をどこから取るか（表の行頭・frontmatter・脚注の出典・見出し）は `date_sources` で宣言します。宣言がなければ足しません。表のセルの日付は、セルが日付で始まるときだけ使います（文の中の予定の日付は使わない）。年のない日付（`MM-DD`）は、ページの `generated.at` の年で読みます
- **必ず読む範囲**: 主題のページ（上の並び）の上位 2 件（`[search.must_read] topics`）で、見出しが設定の語（`headings`）に当たる節を、関連度によらず先頭に出します。決まったページ（`pages`）の上位の範囲も足せます。主題のページに効く未解決のページ（食い違いなど。`open_issues` で type・状態のキー・効く先のキーを宣言する）は、語に当たらなくても足せます。1 行 1 件の表なら `window = 0` で当たった行だけを出せます
- 範囲の見出しの `［…］` には、日付・`§見出し`（親の見出しが 1 つあれば `§親 > 見出し`）・`[search] show_keys` に書いた frontmatter の値が入ります
- `--path <glob>` で、検索するページを絞れます（複数可）。`exclude` に当たるページでも、`--path` で明示すれば含めます
- 抜粋は点の高い当たった行 2 行です。範囲は Read の `offset` = 開始行、`limit` = 終了行 - 開始行 + 1 で読みます
- **範囲の本文**: `--body N` で、必ず読む範囲と関連度の上位 N 範囲の本文を、範囲の見出しの行のあとに `行番号: 本文` で返します（抜粋の代わり。節の一部なら、その部分だけ）。返した範囲は Read しなくて済みます。合計は `--body-lines`（既定 400 行）まで。上限を超えた範囲から下は今までどおり抜粋だけにし、`（本文は --body-lines の上限を超えるため出さない。Read で読む）` と示します
- **時系列の一覧**: 返した範囲（必ず読む範囲・上位・新しい記録）の中の、日付の取れる行のうち検索語に当たった行（`hits_only`）を日付の新しい順に並べ、`## 時系列` の下に `日付｜パス:行｜種類｜本文の抜粋` で出します。行の種類（決定・結論など）と「後の記録で変更された」の印は、`[search.timeline]` にパターンで宣言します（okfast は行の意味を知らない）。変更の印のある行は、**印の行のリンクをたどって最新の行を探し**、`｜→ 2026-11-20 に変更（パス:行）→ …｜最新: パス:行（日付）「抜粋」` を付けます（たどった先は範囲の外でもよい。たどれなければ `｜最新は不明（理由）`）。リンクがなければ、同じページと返した範囲の中から変更先の日付の行を探します。**逆向きに、一覧の行を変更先とする印の行（前の行）は、バンドル全体から探して `｜← 前: パス:行（日付「抜粋」）` を付け**、一覧になければ足します（`[search.timeline] back`。足した行には `｜（前の行として足した行）`）。**一覧を `max` 行に切るときは、変更のつながり（印の行・変更先の行・前の行）を先に残します**（`chain_rows` 行ぶん。つながり 1 つから出す行数は `chain_depth`、取る端は `chain_from`、並びは `order`。検索ごとに `--timeline-chain`・`--timeline-depth`・`--timeline-from`・`--timeline-order` で変えられ、AI が問いに合わせて使い分ける。表は [skills/okfast-search/SKILL.md](skills/okfast-search/SKILL.md)）。日付の取り方は `date_sources` と同じで、範囲の外の行は前の行のほかは入れません。種類も変更の印も宣言しなければ出しません
- **節の見出しの一覧**: 日付ごとの小さな節が何十も並ぶページ（経緯のページなど）では、問いの語がどの節にも少しずつ当たり、答えの節が範囲に入らないことがあります。主題のページの 1 位（`[search.outline] topics`。家族は 1 つと数え、家族のどのページも対象）のうち、当たった節が 8 以上（`min_sections`）のページについて、当たった節を見出しの順に `## 節の見出しの一覧` の下に `開始行-終了行［日付｜§親の見出し > 見出し］ 語 g・行 h（返した範囲）` で出します（1 ページ 30 行まで。`max`・`--outline-max`。超えたら当たった語の多い節から残す）。AI は見出し・日付を見て読む節を選びます。範囲・順位は変えません
- 終了コードは、範囲ありが 0、なしが 1、エラーが 2 です

```text
## 節の見出しの一覧（当たった節の多い主題のページ。答えの節が範囲になければ、見出し・日付を見て Read で読む）
### notes/widget_経緯.md（当たった節 24。当たった語の多い 12 節）
  40-48［2026-03-02｜§経緯 > 3/2 定例］ 語 2・行 3（返した範囲）
  52-60［2026-03-16｜§経緯 > 3/16 定例］ 語 1・行 1
## 主題のページの内訳（並べる値 ＝ 度合い × 種類の重み。度合い ＝ 当たった語の重さ ÷ 全部の語の重さ 5.12 × status。…）
1. notes/widget.md｜並べる値 1 ＝ 度合い 1 × 重み 1｜当たった行 12｜行の点 ×2
   度合い 1 × status 1：「Widget Pro」2.31 ← title・辞書の boost｜「価格」2.81 ← description
2. meetings/0302.md｜並べる値 0.5 ＝ 度合い 1 × 重み 0.5｜当たった行 20｜行の点 ×2
   度合い 1 × status 1：「Widget Pro」2.31 ← title｜「価格」2.81 ← title
```

設定の書き方は [docs/config.md](docs/config.md) の `[search.sections]`・`[search.recent]`・`[search.must_read]`・`[search.topic]`・`[search.timeline]`・`[search.outline]` にあります。

`search --json` は、範囲ごとの当たった行と点を返します。バンドル側のスクリプトが、ここに独自の情報を足して表示することを想定しています。

```json
{"terms":[{"term":"価格","added":[],"conditional":[],"boost":[],"lines":4}],
 "total_lines":4,"total_ranges":3,"total_pages":2,"searched":2,"excluded":0,"exclude":[],"paths":[],
 "topics":[{"rel":"notes/widget.md","topic":1.0,"family":null}],
 "ranges":[{"rel":"notes/widget.md","from":10,"to":16,"title":"Widget Pro","heading":"価格","headings":["概要","価格"],
            "section":[10,16],"partial":false,"date":"2026-03-02","meta":{"credibility":"A"},"score":4.038,"terms":1,
            "boosted":false,"topic":1.0,"must":false,"recent":false,"stale":false,
            "hits":[{"line":10,"text":"## 価格","score":4.038,"date":null}],
            "body":[{"line":10,"text":"## 価格"},{"line":11,"text":"価格は次のとおり。"}],"body_over_limit":false}],
 "rest":[{"rel":"notes/a.md","from":3,"to":9,"score":0.5,"date":null}],
 "timeline":[{"date":"2026-03-02","rel":"notes/widget.md","line":14,"kind":"decision","superseded":false,
              "superseded_by":null,"chain":[],"chain_end":null,"latest":null,"text":"| 2026-03-02 | 【決定】価格を改定 |"},
             {"date":"2026-01-10","rel":"notes/widget.md","line":12,"kind":null,"superseded":true,
              "superseded_by":{"date":"2026-03-02","rel":"notes/widget.md","line":14},
              "chain":[{"date":"2026-03-02","rel":"notes/widget.md","line":14}],"chain_end":"latest",
              "latest":{"date":"2026-03-02","rel":"notes/widget.md","line":14,"kind":"decision","text":"| 2026-03-02 | 【決定】価格を改定 |"},
              "text":"| 2026-01-10 | 【決定・3/2に変更】価格は据え置き（→ [3/2](widget.md)） |"}],
 "outline":[{"rel":"notes/widget_経緯.md","total":24,
             "sections":[{"heading":"3/2 定例","headings":["経緯","3/2 定例"],"from":40,"to":48,"date":"2026-03-02","groups":2,"hits":3,"returned":true}]}],
 "explain":null}
```

- `ranges` は出す範囲を、必ず読む範囲（`must`）→ 上位 → 新しい記録（`recent`）の順に並べます。`stale` は、ページの `stale_after` が切れているか書式の誤りか（上の「期限の切れたページ」）。`rest` は出さなかった範囲（順位順）
- `section` は節全体の行、`partial` は節の一部を切り出したか、`meta` は `show_keys` の値です。`hits` は範囲の中の当たった行すべて（1 行 300 文字まで）
- `body` は `--body` で返した範囲の本文（行番号つき。1 行 2000 文字まで）、返さなかった範囲では `null`。`body_over_limit` は、本文を求めたが `--body-lines` の上限を超えたので返さなかったか
- `timeline` は時系列の一覧（`order` の順。既定は日付の新しい順）。`kind` は種類の名前（なければ `null`）、`superseded` は変更の印があるか、`superseded_by` は印の中身 `{date, rel, line}`（変更先の日付と、直接の変更先の行。分からなければ `null`）。`chain` はたどった変更先 `[{date, rel, line}]`（印の行の次から順に。行が決まらなければ `line` が `null`、リンク切れなら `rel` はリンク先のパス）、`chain_end` は止まった理由（`latest`・`no_link`・`not_found`・`broken_link`・`cycle`・`max`。印がなければ `null`）、`latest` は最新の行 `{date, rel, line, kind, text}`（`chain_end` が `latest` のときだけ）。`previous` はこの行を変更先とする印の行 `[{date, rel, line, text}]`、`back` は前の行としてバンドル全体から足した行か
- 範囲の `supersedes` は置き換えた前のページ `[{rel, from, to, heading, date, status, depth, via}]`（`depth` は何段前か、`via` は `superseded_by` か `supersedes_keys` のキーの名前）、`supersedes_more` は `chain_max` 段で止めてさらに前があるか、`back_of` は `back_ranges` で足した範囲なら置き換えた先のページ
- `headings` は節の見出しの階層（いちばん上から）、`heading` はその最後の見出しです。`topic` はページの主題の度合い `share`（0〜1）、`boosted` は辞書の boost のリンク先か。`topics` は主題のページを並べたもの（`share` × 種類の重みの高い順。`topic` は重みを掛ける前の `share`。`family` は `[families]` の家族の代表のページ。付随するページは代表のすぐ下）、`paths` は `--path` の glob です
- `outline` は節の見出しの一覧（`total` は当たった節の数、`sections` はページの中の順。`groups` は当たった語の数、`hits` は当たった行の数、`returned` は返した範囲と重なるか）
- `explain` は `--explain` のときの主題のページの並びの内訳 `{topic_idf, weight_sum, topics: [{rank, rel, family, terms: [{term, weight, matched, keys, boost}], raw, status, share, weight, order, hits, mult}]}`。`raw` は当たった語の重さ ÷ 全部の語の重さ（`weight_sum`）、`share` は `raw × status`（家族の代表のページは家族の最大値。`topics[].topic` と同じ）、`order` は並べるのに使った値（`share × weight`。家族の代表のページは家族の最大値）、`hits` は当たった行の数（家族の合計）、`mult` は行の点に掛けた倍率（`(1 + share) × status`）。`keys` は値に語が当たった `topic_keys` のキー、`boost` は辞書の boost で指されたか

### 期限の切れたページ（`okfast stale`）

OKF 0.3 §5.5 の `stale_after` を過ぎたページを返します。stale は「中身をもう一度確かめる必要がある」の意味で、誤りという意味ではありません。鮮度は `stale_after` だけから決めます（本文から推測した、古いままの記述の候補は下の `okfast drift`）。

```sh
okfast -b <root> stale                          # 今の時点で stale_after を過ぎたページと、書式の誤り
okfast -b <root> stale --within 30d             # 30 日のうちに切れるページも出す（12h・2w も可）
okfast -b <root> stale --at 2027-04-01          # この時点で調べる（2027-04-01T09:00:00+09:00 の形も可）
okfast -b <root> stale --path "metrics/**" --json
```

```text
# stale: stale_after のあるページ 7・切れた 1・まもなく 2（30d 以内）・書式の誤り 1（時点 2026-12-20T09:00:00Z）
# 見たページ 40、除外 2: raw/** — --all で含める
## 切れた（stale_after を過ぎた。誤りという意味ではなく、もう一度確かめる。期限の古い順）
metrics/margin.md:5｜粗利率｜stale_after: 2026-09-23T00:00:00Z（88 日前）
## まもなく切れる（期限の早い順）
tables/orders.md:6｜受注｜stale_after: 2026-12-31T23:00:00+09:00（あと 11 日）
## 書式の誤り（読めない値は新しいものとして扱わない。2026-06-30T00:00:00Z のようなオフセットつきの日時か、2026-06-30 で書き直す）
notes/plan.md:4｜計画｜stale_after: 2026/09/23
# 判定はしない。中身を確かめ、まだ正しければ stale_after を先に延ばす（違っていれば直す）
```

- `now >= stale_after` のページを「切れた」とします。値は §5 の書式（RFC 3339 のオフセットつきの日時か、日付だけ＝その日の UTC の 0 時）だけを読み、オフセットは UTC に直して比べます
- 読めない値（`2026/09/23`、オフセットのない日時、数など）は、新しいものとして扱わず「書式の誤り」に出します（§5.5）。null・空の値はキーがないのと同じです
- `search` も、`stale_after` が切れたページ（と書式の誤りのページ）の範囲に［stale_after 切れ（値）］の注記と、JSON の `"stale": true` を付けます。順位は変えません
- 終了コードは結果によらず 0（エラーは 2）。`[search] exclude` のページは見ません（`--all` で含める。`--path` を付ければ、その glob のページだけを exclude によらず見る）

`stale --json` の形:

```json
{"at":"2026-12-20T09:00:00Z","within":"30d","searched":40,"excluded":2,"exclude":["raw/**"],"paths":[],"with_key":7,"fresh":3,
 "stale":[{"rel":"metrics/margin.md","line":5,"title":"粗利率","stale_after":"2026-09-23T00:00:00Z","days":88}],
 "soon":[{"rel":"tables/orders.md","line":6,"title":"受注","stale_after":"2026-12-31T23:00:00+09:00","days":11}],
 "malformed":[{"rel":"notes/plan.md","line":4,"title":"計画","stale_after":"2026/09/23","days":null}]}
```

- `days` は、切れたものは切れてからの日数、まもなく切れるものは切れるまでの日数（切り捨て）。`with_key` は `stale_after` のあるページの数、`fresh` はそのうちまだ切れていないもの（`soon` を除く）

### 古いままの記述の候補（`okfast drift`）

同じ結論が会議の記録・決定事項の一覧・要件のページ・人物のページなどに写されたあと、結論が変わると、写したそれぞれに変更の印（例: `【結論・3/16に変更】`）を手で付けて回ることになります。1 か所でも付け忘れると、古い結論のまま残ります。`drift` は、印の付け忘れの**候補**を返します。

```sh
okfast -b <root> drift                          # 候補を 30 件まで（[drift] max）と、連鎖の不備
okfast -b <root> drift --path "requirements/**"  # この glob のページの行だけを候補にする（印の行はバンドル全体から）
okfast -b <root> drift --min-score 0.4          # 似ている度合いの下限（既定は [drift] min_score = 0.3）
okfast -b <root> drift -n 0 --json              # 全件を 1 行の JSON で
```

```text
# drift: 印の行 20（連鎖の不備 1）・候補 17（似ている度合い 0.30 以上）
# 見たページ 288、除外 18: references/transcripts/** — --all で含める
## 候補（印のない行のうち、印の行と同じ出典で中身が似ているもの。種類の付いた行が先、似ている順）
meetings/0302.md:7｜conclusion｜【結論】Widget Pro の価格は据え置き｜0.77 ≒ decisions.md:9（2026-03-16 に変更）｜最新: meetings/0316.md:7（2026-03-16）「【結論】Widget Pro の価格は 5% 上げる」
## 連鎖の不備（変更の印の行から最新の行まで、たどれないもの）
decisions.md:10｜| 3/5 | 【結論・3/20に変更】Widget Pro の色は青（→ [3/20](/meetings/0320.md)） | - |｜リンク先のページがない（meetings/0320.md）
# 判定はしない。候補の行と最新の行を読み、古いままなら印を付ける（またはその行を直す）
```

- 変更の印（`[search.timeline] superseded`）の行ごとに、次の 3 つがそろった行を候補にします
  1. **同じ出典を引いている**: 印の行と同じページの行、印の行のページへのリンクがある行、印の行と同じ出典（リンク先のページ・脚注の定義の本文、または脚注の id と定義の中の日付）を引いている行、印の行が出典として引いているページの行、印の行と同じ日付の行（同じ日の出来事。会議の記録の行は脚注を持たないことが多いため）。変更先（連鎖でたどったページ）は出典に数えません
  2. **中身が似ている**: 印の行との文字の 2-gram の重なり（Dice 係数）が `[drift] min_score`（既定 0.3）以上。リンクは表示の文字ごと除いて比べます（変更先へのリンクの題名や、関連ページの一覧の行が似ているとみなされないように）
  3. **印がない**
- さらに、日付が変更先の日付より前の行に絞ります（変更の後に書かれた行は、新しい結論を書いていることが多いため）。日付の取れない行は絞りません
- 1 つの行が複数の印の行に似ていれば、いちばん似ている印の行を理由にします。並びは種類の付いた行が先、その中で似ている順です
- 最新の行は `search` の時系列の一覧と同じたどり方で探します（印の行のリンクだけをたどる。リンクがなければ同じページの中を探す）
- **連鎖の不備**: 変更先へのリンクがない、リンク先に変更先の日付の行がない、リンク切れ、途中で切れた、輪になっている印の行を、別に並べます
- **判定はしません。** 本当に古いままかは、候補の行と最新の行を読んで AI か人が決めます。終了コードは候補の有無によらず 0（エラーは 2）です
- 実データ（約 300 ページ、印の行 20）の評価: 同じ結論に印の付いた行が 2 つ以上ある組から 1 つずつ印を外した 17 件のうち、16 件を見つけました（外した行の点は最低 0.44）。外す前の状態の候補は、0.3 以上で 17 件（読んで確かめると約 13 件が本当に古いまま）、0.4 以上で 8 件でした
- 時間: 同じバンドルで、メモリ上の計算は約 30ms、CLI 全体は常駐プロセスありで約 100ms・なしで約 190ms です

drift は、ほかに 2 つの鮮度の検査を持ちます。どちらも設定に宣言したときだけ調べ、`--kind` で選べます（`marks`・`conclusions`・`deps`。省略時はすべて。MCP の `drift` の `kind` も同じ）。

```sh
okfast -b <root> drift --kind conclusions       # 結論の節より新しい節（[drift.conclusions]）
okfast -b <root> drift --kind deps --json       # 前提が後から変わったページ（[drift.deps]）
```

```text
## 結論の節より新しい節（1 ページ。結論の節のあるページ 71・時点の読めないもの 0）
requirements/price.md:7｜2026-11-01 時点｜14 行目「11/20 の確認会」が 2026-11-20
## 前提が後から変わったページ（1 ページ・1 件。見た依存 820・先のないもの 0）
requirements/price.md｜前提 meetings/2026-11-20.md（出典）が 9 日後に更新（2026-11-11 → 2026-11-20）
```

- **結論の節**（`[drift.conclusions]`）: 「現在の結論」のような節の時点（説明の文の「（2026-11-01 時点）」や表の「時点」の列）を読み、それより後の見出し（「予定」などは除く）と、`[families]` で付随する経緯のページの見出しに、新しい日付がないかを見ます。時点の読めない結論の節も出します
- **依存**（`[drift.deps]`）: frontmatter のキー（`x-acme-depends-on` など）・向きが逆のキー（`affects` など）・`sources[].resource` から、ページが前提にするページを集め、前提のページの `generated.at` が `grace_days`（既定 1 日）を超えて新しいものを出します。`deprecated` のページは見直さないので出しません。先のない依存も出します
- 判定はしません。実データ（約 860 ページ）では、取り込みのたびに流していた検査用のスクリプトと同じ候補を出し（結論の節 15 件・依存 50 件。日数まで一致）、時間は常駐プロセスなしで約 0.3 秒（スクリプトは約 1.2 秒）でした

`drift --json` の形:

```json
{"marks":3,"total_candidates":2,"searched":6,"excluded":0,"exclude":[],"paths":[],"min_score":0.3,
 "candidates":[{"rel":"meetings/0302.md","line":7,"date":"2026-03-02","kind":"conclusion","text":"【結論】Widget Pro の価格は据え置き","score":0.773,
                "superseded":{"rel":"decisions.md","line":9,"date":"2026-03-02","changed":"2026-03-16","text":"| 3/2 | 【結論・3/16に変更】…"},
                "latest":{"date":"2026-03-16","rel":"meetings/0316.md","line":7,"kind":"conclusion","text":"【結論】Widget Pro の価格は 5% 上げる"}}],
 "problems":[{"rel":"decisions.md","line":10,"text":"| 3/5 | 【結論・3/20に変更】…","problem":"broken_link",
              "chain":[{"date":"2026-03-20","rel":"meetings/0320.md","line":null}]}]}
```

- `candidates` は `--max` 件まで（合計は `total_candidates`）。`superseded` は理由の印の行（`date` は行の日付、`changed` は変更先の日付）、`latest` は最新の行（たどれなければ `null`）
- `problems` は連鎖の不備。`problem` は `no_link`・`not_found`・`broken_link`・`cycle`・`max`、`chain` はたどった変更先（行が決まらなければ `line` が `null`、リンク切れなら `rel` はリンク先のパス）。`chain` に行のある段があれば、途中で切れたもの

### 検索の評価（`okfast eval`）

正解のファイル（問いの検索語と、正解が書かれたページ・行の正規表現）の問いを `search` と同じ条件で流し、上位 k 件の範囲に正解の行が入った数・読む行の数・主題のページの 1 位と上位 2 件が正解のページだった回数を数えます。モデルを動かさないので費用はかからず、数秒で終わります。ページの分け方や `okfast.toml` を変えるたびに流して、検索が良くなったかを確かめます。

```sh
okfast -b <root> eval gold.json                      # 上位 5・10・20 件で数える
okfast -b <root> eval gold.json --k 10 --detail      # 拾えなかった事実の id も出す
okfast -b <root> eval gold.json --compare new.toml   # 今の設定と new.toml を同じ正解で並べる
```

```text
## queries（27 問・正解 79 件）
| 設定 | 上位 10 で拾えた／読む行 | 主題のページの 1 位／上位 2 件（27 回の検索） |
|---|---|---|
| 今の設定 | 68/79（86%）／225 行 | 8／10 |
| new.toml | 70/79（89%）／228 行 | 15／20 |
```

正解のファイルの書式・数え方・JSON の形は [docs/eval.md](docs/eval.md) にあります。

- 時間: 約 860 ページのバンドルで、27 問 × 3 組 × 上位 3 通り（約 330 回の検索）が約 0.9 秒です（常駐プロセスのあり・なしでほぼ同じ。検索を並列に流す）

### 常駐プロセス

`grep`・`search`・`aliases`・`stale`・`drift`・`eval` は、まず常駐プロセスに問い合わせます。常駐プロセスは、バンドルのページ・正規化済みの本文・同義語の辞書をすべてメモリに持ち、ファイルの変更を OS の通知で監視しています。いなければその回は自分で実行し、常駐プロセスを裏で起動します（次の回から速くなります）。

- 変更は、問い合わせに答える前にすべて反映します。ページの追加・変更・削除、ディレクトリの追加・名前の変更、`okfast.toml` の変更を、書いた直後の問い合わせから反映します
- 本文の合計が上限（既定 256 MiB、`OKFAST_DAEMON_MAX_MB`）を超えるバンドルは扱わず、自分で実行します
- しばらく使われなければ終わります（既定 30 分、`OKFAST_DAEMON_IDLE_SECS`）
- 答えが上限（既定 30 秒、`OKFAST_DAEMON_TIMEOUT_SECS`）までに来なければ、その回は自分で実行し、固まった常駐プロセスを終わらせます（次の回に起動し直します）
- 接続口は、Windows では所有者だけが接続できる名前付きパイプ、Linux では `$XDG_RUNTIME_DIR/okfast/daemon-v<形式の版>.sock`（0700 のディレクトリの中）です。ポートは開けません。名前にやりとりの形式の版を含めるので、形式の違う版の okfast が同時に使われても、それぞれ別の常駐プロセスを使います
- 実行ファイルを作り直すと、次の問い合わせで常駐プロセスを入れ替えます。Windows では実行中のファイルを上書きできないため、`%LOCALAPPDATA%\okfast\daemon\` に置いた複製を動かします
- `--no-daemon`（または `OKFAST_DAEMON=0`）で使わない。`okfast daemon status | stop | start` で状態を見る・終わらせる・先に起動する。`--stats` で常駐プロセスで実行したかと時間が出ます
- WSL から `/mnt/c` の下のファイルを扱う使い方は対象外です（変更の通知が届かず、読み込みも遅い）

### キャッシュ

読み込んだページは 1 つのキャッシュファイルにまとめ、次回からは変わったファイル（サイズか更新日時が違うもの）だけを読み直します。Windows ではファイルを開くたびのコストが大きいため、これで読み込みが約 6 分の 1 になります（約 300 ページ・10MB のバンドルで 158ms → 27ms）。

- 置き場所: `OKFAST_CACHE_DIR`、なければ `%LOCALAPPDATA%\okfast`（Linux などは `$XDG_CACHE_HOME/okfast` か `~/.cache/okfast`）。バンドルの中には何も書きません
- `--no-cache` で使わない、`--cache-dir <dir>` で場所を変える、`--stats` で読み込みの内訳を標準エラーに出す
- キャッシュが壊れていたり形式が古かったりしたら、黙って作り直します。書けなくても検索は続けます

### 同義語の設定（`okfast.toml`）

OKF 0.3 には同義語の決まりがない（type も frontmatter のキーも自由）ため、同義語をどこからどう取り出すかを、バンドルの root に置く `okfast.toml`（または `--config`）で宣言します。設定がなければ言い換えはしません。

- 取り出し元は2種類あります。表（`[[aliases.table]]`: 1 行 = 1 概念、呼び名の列の語どうしを同義語にする）と、frontmatter（`[[aliases.frontmatter]]`: title と別名のキーの値を同義語にする）です
- 特定のページを検索するときだけ使う列（文字起こしの誤認識など）、取り出し元を frontmatter の値で絞る設定、既定で検索しないページも書けます
- 言い換えは**連鎖させません**。問いの語が一致した概念の呼び名だけを足します

書式の説明は [docs/config.md](docs/config.md)（`okfast config reference` でも表示）、設定例は [examples/glossary-table.okfast.toml](examples/glossary-table.okfast.toml) にあります。

### MCP サーバー

`okfast -b <root> mcp` で、標準入出力の MCP サーバーとして動きます。AI のクライアント（Claude Code など）は、`grep`・`search`・`aliases`・`stale`・`drift` をツールとして直接呼べます。

- シェルを通さないので、呼び出しのたびのシェルの起動・フック・許可の確認がかかりません（Windows では 1 回あたり数秒になることがあります）
- Bash を持たないエージェント（Read・Grep・Glob だけのものなど）にも、ツールとして渡せます
- ツールの引数は CLI のオプションと同じ名前です（`terms`、`pages`、`files`、`count`、`json`、`context`、`max_per_page`、`max_pages`、`max_columns`、`max_chars`、`full`、`all`、`no_aliases`）。search は `terms`、`top`、`per_page`、`recent`、`since`、`sort`（`relevance` か `date`）、`path`（glob の配列）、`body`、`body_lines`、`timeline`、`timeline_chain`、`timeline_depth`、`timeline_from`、`timeline_order`、`outline`、`outline_max`、`explain`、`json`、`all`、`no_aliases`。stale は `at`、`within`、`path`、`json`、`all`。drift は `path`、`min_score`、`max`、`json`、`all`。出力も CLI と同じです
- 検索は CLI と同じく常駐プロセスを使います（`--no-daemon` を付ければ使いません）。ファイルの変更はすぐに反映します

Claude Code では、バンドルを持つリポジトリの `.mcp.json` に書きます（`okfast` に PATH が通っていなければ、実行ファイルのパスを書きます）。

```json
{
  "mcpServers": {
    "okfast": { "command": "okfast", "args": ["-b", "knowledge", "mcp"] }
  }
}
```

ツールは `mcp__okfast__grep`・`mcp__okfast__search`・`mcp__okfast__aliases`・`mcp__okfast__stale`・`mcp__okfast__drift` という名前になります。`.claude/settings.json` に次のように書くと、確認なしで使わせられ、`.mcp.json` のサーバーを使うかの確認も出ません。

```json
{
  "permissions": { "allow": ["mcp__okfast"] },
  "enabledMcpjsonServers": ["okfast"]
}
```

- MCP サーバーは会話のあいだ動き続けます。Windows では動いている実行ファイルを置き換えられないので、会話中に okfast を更新する仕組みがあるなら、実行ファイルの複製を MCP サーバーとして動かします（常駐プロセスは自分で複製から動くので、気にしなくてよい）

### AI に使わせる（Grep より優先させる）

Claude Code は、何も言わなければ Grep ツール（中身は ripgrep）でファイルを探します。okfast を優先させるには、バンドルを持つリポジトリで次の 3 つを行います。MCP サーバーを使う場合は、2 の「`okfast -b knowledge grep`」「`okfast -b knowledge search`」を「okfast の MCP ツール（`mcp__okfast__grep`・`mcp__okfast__search`）」に読み替え、3 は上の `mcp__okfast` の許可にします。

**1. スキルを置く**

[skills/okfast-search/SKILL.md](skills/okfast-search/SKILL.md) を、バンドルを持つリポジトリの `.claude/skills/okfast-search/SKILL.md` にコピーします。ナレッジを調べる場面でスキルが選ばれ、使い方（出力の読み方、当たらないときの探し直し方、okfast を使わない場面）が AI に渡ります。`okfast` コマンドに PATH が通っている必要があります。

**2. CLAUDE.md に書く（いちばん効きます）**

スキルは AI が「使うべき」と判断したときにしか読まれません。毎回の会話で読まれる CLAUDE.md に、はっきり書いておきます。`knowledge/` の部分はバンドルの root に合わせます。

```markdown
## ナレッジの検索

- `knowledge/` の中を語で探すときは、Grep ツール・rg・grep を使わず `okfast -b knowledge grep <語>...` を使う（okfast-search スキル）
- 問いに答えるために読む範囲を決めたいときは `okfast -b knowledge search --body 3 <語>...` を使う。本文の付いた範囲は Read しなくてよい。本文のない範囲は `パス:開始行-終了行` をそのまま Read する
- okfast は同義語の辞書で言い換え、表記の揺れを吸収する。自分で同義語を `|` で並べなくてよい
- Grep を使ってよいのは、正規表現が必要なとき、`.md` 以外のファイルを探すとき、okfast がエラーになったときだけ
- 結論の変更をナレッジに反映したあとは `okfast -b knowledge drift` で、変更の印の付け忘れの候補を確かめる
- 見直しの期日（`stale_after`）を過ぎたページは `okfast -b knowledge stale` で確かめる
```

**3. 許可を与える**

実行のたびに確認を求められると、AI は確認の要らない Grep に流れがちです。`.claude/settings.json` で okfast の検索を許可しておきます。

```json
{
  "permissions": {
    "allow": ["Bash(okfast grep:*)", "Bash(okfast search:*)", "Bash(okfast aliases:*)", "Bash(okfast stale:*)", "Bash(okfast drift:*)", "Bash(okfast -b:*)"]
  }
}
```

会話の中で頼むなら、「ナレッジは okfast で探して」「Grep ではなく okfast grep を使って」のように道具の名前を挙げると確実です。それでも Grep を使うようなら、Claude Code のフック（PreToolUse）で、バンドルのパスに対する Grep を止めて okfast を使うよう返す方法もあります。

### AI に設定を書かせる

`okfast config init` で下書きを作り、`okfast config check` が警告なしになるまで直す、という流れを想定しています。check は、当たらないページ・見出しと合わない列名・リンク切れ・複数の概念にある語などを、直し方の手がかり（似た見出し、実際の見出し、該当しそうなページ）とともに返します。

Claude Code 用のスキルを [skills/okfast-config/SKILL.md](skills/okfast-config/SKILL.md) に同梱しています。バンドルを持つリポジトリの `.claude/skills/okfast-config/` にコピーして使います。

## ディレクトリ構成

```
src/bundle.rs       バンドルの読み込み（予約名 index.md・log.md と . で始まる名前を除く。frontmatter は参照時に解析）
src/cache.rs        読み込んだページのキャッシュ
src/frontmatter.rs  frontmatter の切り出しと参照（未知のキーも保持）
src/markdown.rs     表・リンク・脚注の軽量な解析
src/selector.rs     ページの選び方（path の glob ＋ 任意の frontmatter キー）
src/config.rs       okfast.toml
src/aliases.rs      同義語の辞書（取り出しの内訳も残す）
src/check.rs        設定の確かめ（okfast config check）
src/init.rs         設定の下書き（okfast config init）
src/textindex.rs    検索用に正規化した本文（ページごとに 1 回だけ作る）
src/search.rs       行単位の検索（memmem / Teddy で当たりそうな行を探し、その行だけ全部の語を確かめる）
src/sections.rs     本文を見出しで節に分ける（ページごとに 1 回だけ作る）
src/dates.rs        行の日付の取り出し（設定の date_sources に従う）
src/ranges.rs       読む範囲を返す検索（節にまとめ、BM25 で順位を付け、新しい記録・必ず読む範囲を足す。主題のページの並びの内訳・節の見出しの一覧）
src/timeline.rs     search が返した範囲の、日付つきの行の時系列の一覧（種類・変更の印は設定のパターン。印の行のリンクをたどって最新の行を探す）
src/status.rs       status と superseded_by（OKF 0.3 §5.4。置き換え先をたどる・逆引き）
src/dedupe.rs       同じ文の範囲の見分け（search の merge_same）
src/stale.rs        stale_after（OKF 0.3 §5.5）を過ぎたページ（okfast stale）
src/drift.rs        最新の結論に追いついていない記述の候補（okfast drift。同じ出典・中身が似ている・印がない行）
src/freshness.rs    drift の結論の節の時点と、ページ間の依存の検査
src/families.rs     ページのまとまり（[families]。代表のページと付随するページ）
src/eval.rs         検索だけの評価（okfast eval。正解のファイルの問いを search と同じ条件で流して数える）
src/command.rs      grep・search・aliases・stale・drift・eval の実行と出力（CLI と常駐プロセスで共有）
src/mcp.rs          MCP サーバー（標準入出力の JSON-RPC。ツールは grep・search・aliases・stale・drift）
src/daemon/         常駐プロセス（mod.rs: 起動と問い合わせ、state.rs: メモリ上の状態と監視、ipc.rs: 接続口、protocol.rs: 形式）
src/main.rs         CLI
examples/           設定例・段階ごとの時間計測（timing.rs）
benches/            criterion ベンチマーク
docs/config.md      okfast.toml の書式（バイナリに埋め込み、okfast config reference で表示）
docs/eval.md        okfast eval の正解のファイルの書式と数え方
docs/spec/          OKF 0.3 仕様メモ・参照資料
skills/             Claude Code 用のスキル（okfast-search: 検索、okfast-config: 設定）
tests/              結合テスト（fixtures/bundle が試験用バンドル、fixtures/drift が drift と stale の試験用バンドル）
```

## ライセンス

MIT — [LICENSE](LICENSE) を参照。

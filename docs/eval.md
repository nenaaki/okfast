# 検索だけの評価（`okfast eval`）

正解のファイルの問いを `okfast search` と同じ条件で流し、上位 k 件の範囲に正解の行が入った数と、読む行の数を数えます。モデルは動かさないので、費用はかかりません。ページの分け方や `okfast.toml` を変えるたびに流して、検索が良くなったか悪くなったかを確かめるのに使います。

```sh
okfast -b <root> eval gold.json                        # 上位 5・10・20 件で数える
okfast -b <root> eval gold.json --k 10 --detail        # 拾えなかった事実の id と、主題のページを外した問いも出す
okfast -b <root> eval gold.json --compare new.toml     # 今の設定と new.toml を、同じ正解で並べる
okfast -b <root> eval gold.json --per-page 0 --json    # search と同じ指定（--per-page・--recent・--all・--path・--no-aliases）
```

常駐プロセスがあればそこで実行します（検索を並列に流すので、常駐プロセスがなくてもほぼ同じ時間で終わります）。

## 正解のファイルの書式

JSON です。`items` のほかのキー（`description` など）は読みません。

```json
{
  "description": "試験用の正解",
  "items": [
    {
      "id": "Q1",
      "queries": [["Widget Pro", "価格|値段"]],
      "alias_queries": [["WP", "価格"]],
      "topic": "products/widget-pro.md",
      "facts": [
        {"m": 1, "page": "products/widget-pro.md|products/widget-pro_history.md", "re": "5% 上げる"},
        {"m": 2, "page": "decisions/DEC-*.md", "re": "据え置き"}
      ]
    }
  ]
}
```

| キー | 必須 | 意味 |
|---|---|---|
| `items[].id` | | 項目の名前（なければ `#1` のような通し番号） |
| `items[].queries` | | 問い。検索語の配列の配列で、1 つの配列が 1 回の search の語の並び（`"A|B"` は言い換え。search と同じ）。項目に複数の問いがあれば、どれかの検索で拾えれば拾えたとする |
| `items[].<名前>_queries` | | 別の組の問い（例: 別の呼び名で引く `alias_queries`、観点の語を足した `aspect_queries`）。組ごとに別に数える |
| `items[].topic` | | 主題のページ（バンドルの root からの相対パス）。なければ、`facts` の `page` にいちばん多く出るページ（glob は数えない。同数なら先に出たもの） |
| `items[].facts` | ○ | 正解の事実 |
| `facts[].page` | ○ | 正解が書かれたページ。`|` で区切って複数書ける。glob（`decisions/DEC-*.md` など）も使える |
| `facts[].re` | ○ | 正解の行を見分ける正規表現（[regex クレートの書式](https://docs.rs/regex/latest/regex/#syntax)。先読み・後読みは使えない） |
| `facts[].id`・`facts[].m` | | 事実の名前（`id` があればそれ、なければ `M<m>`、どちらもなければ `#1` のような通し番号）。`--detail` で `<項目の id> <事実の名前>` として出す |

- 正解の行は、`page` のページの**本文**（frontmatter を除く）のうち、`re` に当たる行です。ページが `type` のない `.md` などで概念として読まれないとき（OKF 0.3 §3.2）や、当たる行がないときは、警告を出します（その事実は拾えなかったものとして数えます）
- 正規表現が読めない、`page`・`re` がない、問いが語の配列の配列でない、のときはエラーになります

## 数え方

- **拾えた**: 項目の問いを `search --top <k>` と同じ条件で流し、返した範囲（必ず読む範囲・上位 k 件・新しい記録のすべて）のどれかに、事実の正解の行が 1 つでも入っていれば拾えたとします
- **読む行**: 項目の問いで返した範囲の行の数（同じ項目の問いのあいだで重なる行は 1 回）。表には項目あたりの平均（四捨五入）を出します
- **主題のページ**: 項目の主題のページが、search の主題のページ（JSON の `topics` の並び）の 1 位・上位 2 件に入った回数。問いごとに 1 回と数えます。主題のページの並びは上位の件数によらないので、いちばん小さい k の検索で数えます
- 組は `queries` を先頭に、残りは名前の順に出します

## 出力

```text
# eval: gold.json（項目 27・正解 79）
# 警告: Q3 M2: 正解の行が見つからない
## queries（27 問・正解 79 件）
| 設定 | 上位 5 で拾えた／読む行 | 上位 10 で拾えた／読む行 | 上位 20 で拾えた／読む行 | 主題のページの 1 位／上位 2 件（27 回の検索） |
|---|---|---|---|---|
| 今の設定 | 62/79（78%）／168 行 | 68/79（86%）／225 行 | 71/79（90%）／339 行 | 8／10 |
| new.toml | 63/79（80%）／170 行 | 70/79（89%）／228 行 | 71/79（90%）／341 行 | 15／20 |
```

- `--detail` を付けると、組ごとに `- 上位 10 で取りこぼし: Q1 M2、…` と `- 主題のページが上位 2 件に入らなかった: Q5（1 位: <ファイル名>）、…` を足します（`--compare` があれば設定ごと）
- 終了コードは結果によらず 0（エラーは 2）

`--json` の形:

```json
{"gold":"C:/…/gold.json","items":27,"facts":79,"warnings":["Q3 M2: 正解の行が見つからない"],"ks":[5,10,20],
 "sets":[{"name":"queries","items":27,"facts":79,
          "ks":[{"k":5,"found":62,"read":168,"misses":["P01 M1","…"]}],
          "topic":{"searches":27,"top1":8,"top2":10,"misses":["P01（1 位: …）"]}}],
 "compare":{"config":"C:/…/new.toml","sets":[…]}}
```

- `read` は項目あたりの読む行（四捨五入）。`misses` は `--detail` によらず全部入れます。`compare` は `--compare` がなければ `null`

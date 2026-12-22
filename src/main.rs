use clap::{Parser, Subcommand};
use okfast::aliases::Dictionary;
use okfast::bundle::{Bundle, CacheMode};
use okfast::check::{self, Level};
use okfast::config::Config;
use okfast::{command, daemon};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;

/// OKF 0.3 バンドルを高速に扱うツール。
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// バンドルの root。
    #[arg(short, long, global = true, default_value = ".")]
    bundle: PathBuf,
    /// 設定ファイル（省略時は <bundle>/okfast.toml）。
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// 読み込んだページのキャッシュを使わない。
    #[arg(long, global = true)]
    no_cache: bool,
    /// キャッシュの置き場所（省略時は OKFAST_CACHE_DIR か %LOCALAPPDATA%\okfast）。
    #[arg(long, global = true, conflicts_with = "no_cache")]
    cache_dir: Option<PathBuf>,
    /// 読み込みの内訳（キャッシュの当たり・時間）を標準エラーに出す。
    #[arg(long, global = true)]
    stats: bool,
    /// 常駐プロセスを使わない（環境変数 OKFAST_DAEMON=0 でも同じ）。
    #[arg(long, global = true)]
    no_daemon: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// 語を検索する。語の中の `|` は言い換え。同義語の辞書で自動的に言い換える。
    Grep {
        /// 検索語（複数指定はどれかに当たる行）。
        #[arg(required = true)]
        terms: Vec<String>,
        /// 辞書で言い換えない。
        #[arg(long)]
        no_aliases: bool,
        /// 設定の exclude を無視してすべてのページを検索する。
        #[arg(long)]
        all: bool,
        /// ページごとの行数だけを出す。
        #[arg(short, long, conflicts_with = "files")]
        count: bool,
        /// 当たったページのパスだけを出す（順位順）。
        #[arg(short = 'l', long, conflicts_with = "pages")]
        files: bool,
        /// 当たったページをすべて、1 ページ 1 行（題名・行数・いちばん上の当たり行の抜粋）で出す。
        #[arg(long, conflicts_with = "count")]
        pages: bool,
        /// 結果を 1 行の JSON で出す（順位順の全ページと、上位ページの当たった行。プログラム・試験用）。
        #[arg(long, conflicts_with_all = ["count", "files", "pages", "context"])]
        json: bool,
        /// 1 ページに出す当たった行の数（0 は無制限）。
        #[arg(short = 'm', long, default_value_t = command::GrepOptions::MAX_PER_PAGE)]
        max_per_page: usize,
        /// 行を出すページの数（0 は無制限）。残りはパスと行数の一覧になる。
        #[arg(long, default_value_t = command::GrepOptions::MAX_PAGES)]
        max_pages: usize,
        /// 当たった行の前後に出す行の数。
        #[arg(short = 'C', long, default_value_t = 0)]
        context: usize,
        /// 1 行に出す文字数（0 は無制限）。
        #[arg(long, default_value_t = command::GrepOptions::MAX_COLUMNS)]
        max_columns: usize,
        /// 行の部分全体の文字数の目安（0 は無制限）。超えたら残りのページはパスと行数の一覧になる。
        #[arg(long, default_value_t = command::GrepOptions::MAX_CHARS)]
        max_chars: usize,
        /// 上限なしですべて出す（-m 0 --max-pages 0 --max-columns 0 --max-chars 0 と同じ）。
        #[arg(long)]
        full: bool,
    },
    /// 読む範囲（見出しで区切った節）を、関連度（BM25）の順に返す。答えの行に語がなくても、
    /// 同じ節に当たりがあれば範囲に入る。出力の 1 件は `パス:開始行-終了行［日付｜§見出し］` と抜粋。
    Search {
        /// 検索語（複数指定はどれかに当たる行）。
        #[arg(required = true)]
        terms: Vec<String>,
        /// 辞書で言い換えない。
        #[arg(long)]
        no_aliases: bool,
        /// 設定の exclude を無視してすべてのページを検索する。
        #[arg(long)]
        all: bool,
        /// 結果を 1 行の JSON で出す（範囲ごとの当たった行と点。プログラム用）。
        #[arg(long)]
        json: bool,
        /// 関連度の上位から出す範囲の数（0 は無制限）。
        #[arg(short = 'n', long, default_value_t = command::SearchOptions::TOP)]
        top: usize,
        /// 1 ページから出す範囲の数（0 は無制限）。
        #[arg(long, default_value_t = command::SearchOptions::PER_PAGE)]
        per_page: usize,
        /// 上位のあとに足す、日付の新しい範囲の数（省略時は設定の [search.recent] count）。
        #[arg(long)]
        recent: Option<usize>,
        /// この日付（YYYY-MM-DD）より前の範囲と、日付の分からない範囲を出さない。
        #[arg(long)]
        since: Option<String>,
        /// 並べ方: relevance（関連度）か date（日付の新しい順）。
        #[arg(long, value_parser = ["relevance", "date"], default_value = "relevance")]
        sort: String,
        /// この glob に当たるページだけを検索する（複数可。exclude に当たるページも含める）。
        #[arg(long = "path", value_name = "GLOB")]
        paths: Vec<String>,
        /// 必ず読む範囲と、関連度の上位 N 範囲の本文（行番号つき）を返す（0 は返さない）。
        #[arg(long, value_name = "N", default_value_t = 0)]
        body: usize,
        /// 返す本文の合計行数の上限。超えた範囲から下は抜粋だけ（Read で読む）。
        #[arg(long, value_name = "M", default_value_t = command::SearchOptions::BODY_LINES)]
        body_lines: usize,
        /// 返した範囲の日付つきの行の時系列の一覧に出す行の数（省略時は設定の [search.timeline] max。0 は出さない）。
        #[arg(long, value_name = "N")]
        timeline: Option<usize>,
        /// 時系列の一覧で、変更のつながり（変更の印の行・その変更先の行・前の行）に先に使う行数の合計。数か all
        /// （省略時は設定の [search.timeline] chain_rows。0 は日付の順だけで切る）。
        #[arg(long, value_name = "N|all")]
        timeline_chain: Option<okfast::config::Limit>,
        /// 変更のつながり 1 つから出す行数。数か all（省略時は設定の chain_depth。1 なら最新の結論だけ）。
        #[arg(long, value_name = "N|all")]
        timeline_depth: Option<okfast::config::Limit>,
        /// 変更のつながりの行を取る端: latest（最新の結論から）か earliest（最初の結論から）。
        #[arg(long, value_name = "latest|earliest")]
        timeline_from: Option<okfast::config::ChainFrom>,
        /// 時系列の一覧の並び: desc（新しい順）か asc（古い順）。
        #[arg(long, value_name = "desc|asc")]
        timeline_order: Option<okfast::config::Order>,
        /// 当たった節の多い主題のページで、当たった節の見出しの一覧を出す（設定の [search.outline] enabled より優先）。
        #[arg(long, overrides_with = "no_outline")]
        outline: bool,
        /// 節の見出しの一覧を出さない。
        #[arg(long, overrides_with = "outline")]
        no_outline: bool,
        /// 節の見出しの一覧の 1 ページの行数の上限（省略時は設定の [search.outline] max。0 は出さない）。
        #[arg(long, value_name = "N")]
        outline_max: Option<usize>,
        /// 主題のページの並びの内訳（語ごとの重さ・どのキーで当たったか・status の倍率・種類の重み・家族）を出す。
        #[arg(long)]
        explain: bool,
    },
    /// 正解のファイルで、検索だけの評価を流す。各問いを search と同じ条件で流し、上位 k 件の範囲に正解の行が
    /// 入った数・読む行の数・主題のページの 1 位と上位 2 件が正解のページだった回数を数える（書式は docs/eval.md）。
    Eval {
        /// 正解のファイル（JSON）。
        gold: PathBuf,
        /// 数える上位の件数（search の --top。カンマ区切り。既定 5,10,20）。
        #[arg(long = "k", value_name = "N,...", value_delimiter = ',')]
        ks: Vec<usize>,
        /// 1 ページから出す範囲の数の上限（search の --per-page）。
        #[arg(long, value_name = "N")]
        per_page: Option<usize>,
        /// 新しい記録の範囲の数（search の --recent）。
        #[arg(long, value_name = "N")]
        recent: Option<usize>,
        /// 設定の exclude を無視してすべてのページを探す（search の --all）。
        #[arg(long)]
        all: bool,
        /// この glob に当たるページだけを探す（search の --path）。
        #[arg(long = "path", value_name = "GLOB")]
        paths: Vec<String>,
        /// 辞書で言い換えない（search の --no-aliases）。
        #[arg(long)]
        no_aliases: bool,
        /// 拾えなかった事実の id と、主題のページが上位 2 件に入らなかった問いを出す。
        #[arg(long)]
        detail: bool,
        /// 結果を 1 行の JSON で出す（プログラム用）。
        #[arg(long)]
        json: bool,
        /// この設定ファイルでも同じ正解で流し、今の設定と並べる。
        #[arg(long, value_name = "CONFIG")]
        compare: Option<PathBuf>,
    },
    /// stale_after（OKF 0.3 §5.5）を過ぎたページを探す。stale は「もう一度確かめる」の意味で、誤りではない。
    /// 読めない stale_after は書式の誤りとして出す（新しいものとしては扱わない）。
    Stale {
        /// 設定の exclude を無視してすべてのページを見る。
        #[arg(long)]
        all: bool,
        /// 結果を 1 行の JSON で出す（プログラム用）。
        #[arg(long)]
        json: bool,
        /// この glob に当たるページだけを見る（複数可。exclude に当たるページも含める）。
        #[arg(long = "path", value_name = "GLOB")]
        paths: Vec<String>,
        /// 調べる時点（例: 2027-01-01・2027-01-01T09:00:00+09:00。省略時は今）。
        #[arg(long, value_name = "TIME")]
        at: Option<String>,
        /// この期間のうちに切れるページも出す（例: 30d・12h・2w）。
        #[arg(long, value_name = "PERIOD")]
        within: Option<String>,
    },
    /// 最新の結論に追いついていない記述の候補を探す。変更の印（[search.timeline] superseded）の行ごとに、
    /// 同じ出典を引いていて中身が似ている、印のない行を返す。判定はしない（古いままかは読んで決める）。
    /// 変更の印から最新の行までたどれない印の行（連鎖の不備）も返す。
    Drift {
        /// 設定の exclude を無視してすべてのページを見る。
        #[arg(long)]
        all: bool,
        /// 結果を 1 行の JSON で出す（プログラム用）。
        #[arg(long)]
        json: bool,
        /// この glob に当たるページの行だけを候補にする（複数可。exclude に当たるページも含める）。
        /// 印の行はバンドル全体から集める。
        #[arg(long = "path", value_name = "GLOB")]
        paths: Vec<String>,
        /// 候補にする、印の行と似ている度合い（0〜1）の下限（省略時は設定の [drift] min_score）。
        #[arg(long, value_name = "X")]
        min_score: Option<String>,
        /// 出す候補の数の上限（省略時は設定の [drift] max。0 は無制限）。
        #[arg(short = 'n', long, value_name = "N")]
        max: Option<usize>,
        /// 調べる種類（marks: 変更の印の付け忘れ、conclusions: 結論の節より新しい節、deps: 前提が後から
        /// 変わったページ。カンマ区切り・複数可。省略時はすべて。conclusions と deps は設定に宣言があるときだけ）。
        #[arg(long = "kind", value_name = "KIND", value_delimiter = ',')]
        kinds: Vec<String>,
    },
    /// 語がどう言い換えられるかを表示する。
    Aliases {
        /// 語。
        #[arg(required = true)]
        terms: Vec<String>,
        /// JSON で出す（語ごとに 1 行）。
        #[arg(long)]
        json: bool,
    },
    /// 設定（okfast.toml）を確かめる・下書きを作る・書式を見る。
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// MCP サーバーとして動く（標準入出力。AI のクライアントが grep・search・aliases をツールとして直接呼ぶ）。
    /// 検索は grep と同じく常駐プロセスを使う。
    Mcp,
    /// 常駐プロセス（すべてをメモリに持ち、ファイルの変更を監視して答える）を操作する。
    /// grep・search・aliases は自動で常駐プロセスを使う。
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
}

#[derive(Subcommand, Debug)]
enum DaemonAction {
    /// 状態を表示する。
    Status,
    /// 終わらせる。
    Stop,
    /// 裏で起動する（-b のバンドルを先に読み込む）。
    Start,
    /// 常駐プロセスとして動く（内部用）。
    #[command(hide = true)]
    Serve {
        /// 起動した側のビルドの識別子。
        #[arg(long)]
        build_id: String,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigAction {
    /// 設定をバンドルに当てて確かめる。終了コードは警告なしが 0、警告ありが 1、設定のエラーが 2。
    Check,
    /// バンドルを走査して、設定の下書きを標準出力に出す（ファイルは書かない）。
    Init,
    /// 設定の書式の説明を出す。
    Reference,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("okfast: {e}");
            ExitCode::from(2)
        }
    }
}

fn load_bundle(cli: &Cli) -> okfast::Result<Bundle> {
    let started = std::time::Instant::now();
    let mode = match (&cli.cache_dir, cli.no_cache) {
        (_, true) => CacheMode::Off,
        (Some(d), _) => CacheMode::Dir(d.clone()),
        (None, false) => CacheMode::Default,
    };
    let (bundle, load) = Bundle::load_with(&cli.bundle, &mode)?;
    if let Some(e) = &load.cache_error {
        eprintln!("okfast: キャッシュを書けなかった（検索は続ける）: {e}");
    }
    if cli.stats {
        eprintln!(
            "okfast: 読み込み {:?}（ページ {}: キャッシュ {}・読み込み {}・削除 {}、キャッシュ{}: {}）",
            started.elapsed(),
            bundle.pages.len(),
            load.cached,
            load.read,
            load.removed,
            if load.cache_written { "を更新" } else { "" },
            load.cache_file
                .as_deref()
                .map_or("なし".to_string(), |p| p.display().to_string())
        );
    }
    Ok(bundle)
}

fn run_config(cli: &Cli, action: &ConfigAction) -> okfast::Result<ExitCode> {
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    match action {
        ConfigAction::Reference => {
            let _ = out.write_all(okfast::config::REFERENCE.as_bytes());
            Ok(ExitCode::SUCCESS)
        }
        ConfigAction::Init => {
            let bundle = load_bundle(cli)?;
            let _ = out.write_all(okfast::init::draft(&bundle).as_bytes());
            Ok(ExitCode::SUCCESS)
        }
        ConfigAction::Check => {
            let (config, config_path) = Config::discover(&cli.bundle, cli.config.as_deref())?;
            let bundle = load_bundle(cli)?;
            let report = check::check(&bundle, &config, config_path.as_deref())?;
            for s in &report.sections {
                let _ = writeln!(out, "== {}", s.title);
                for f in &s.findings {
                    let mark = match f.level {
                        Level::Warn => "!",
                        Level::Content => "?",
                        Level::Info => "-",
                    };
                    let _ = writeln!(out, "  {mark} {}", f.message);
                }
            }
            let n = report.warnings();
            let c = report.content_notes();
            let _ = writeln!(out);
            if c > 0 {
                let _ = writeln!(
                    out,
                    "辞書の中身について {c} 件（? の行）。意図どおりかを利用者に確かめる（終了コードには影響しない）"
                );
            }
            if n == 0 {
                let _ = writeln!(out, "設定の警告なし");
                Ok(ExitCode::SUCCESS)
            } else {
                let _ = writeln!(
                    out,
                    "設定の警告 {n} 件（! の行）。書式は okfast config reference"
                );
                Ok(ExitCode::from(1))
            }
        }
    }
}

fn run(cli: Cli) -> okfast::Result<ExitCode> {
    let cmd = match &cli.command {
        Command::Config { action } => return run_config(&cli, action),
        Command::Daemon { action } => return run_daemon(&cli, action),
        Command::Mcp => return run_mcp(&cli),
        Command::Aliases { terms, json } => command::Command::Aliases {
            terms: terms.clone(),
            json: *json,
        },
        Command::Eval {
            gold,
            ks,
            per_page,
            recent,
            all,
            paths,
            no_aliases,
            detail,
            json,
            compare,
        } => {
            // 常駐プロセスは別のディレクトリで動くので、絶対パスにして渡す
            let abs = |p: &PathBuf| {
                std::path::absolute(p)
                    .unwrap_or_else(|_| p.clone())
                    .to_string_lossy()
                    .into_owned()
            };
            command::Command::Eval {
                opts: command::EvalOptions {
                    gold: abs(gold),
                    ks: ks.clone(),
                    per_page: *per_page,
                    recent: *recent,
                    all: *all,
                    paths: paths.clone(),
                    no_aliases: *no_aliases,
                    detail: *detail,
                    json: *json,
                    compare: compare.as_ref().map(abs),
                },
            }
        }
        Command::Stale {
            all,
            json,
            paths,
            at,
            within,
        } => command::Command::Stale {
            opts: command::StaleOptions {
                all: *all,
                json: *json,
                paths: paths.clone(),
                at: at.clone(),
                within: within.clone(),
            },
        },
        Command::Drift {
            all,
            json,
            paths,
            min_score,
            max,
            kinds,
        } => command::Command::Drift {
            opts: command::DriftOptions {
                all: *all,
                json: *json,
                paths: paths.clone(),
                min_score: min_score.clone(),
                max: *max,
                kinds: kinds.clone(),
            },
        },
        Command::Search {
            terms,
            no_aliases,
            all,
            json,
            top,
            per_page,
            recent,
            since,
            sort,
            paths,
            body,
            body_lines,
            timeline,
            timeline_chain,
            timeline_depth,
            timeline_from,
            timeline_order,
            outline,
            no_outline,
            outline_max,
            explain,
        } => command::Command::Search {
            terms: terms.clone(),
            opts: command::SearchOptions {
                no_aliases: *no_aliases,
                all: *all,
                json: *json,
                top: *top,
                per_page: *per_page,
                recent: *recent,
                since: since.clone(),
                sort_date: sort == "date",
                paths: paths.clone(),
                body: *body,
                body_lines: *body_lines,
                timeline: *timeline,
                timeline_chain: *timeline_chain,
                timeline_depth: *timeline_depth,
                timeline_from: *timeline_from,
                timeline_order: *timeline_order,
                explain: *explain,
                outline: if *outline {
                    Some(true)
                } else if *no_outline {
                    Some(false)
                } else {
                    None
                },
                outline_max: *outline_max,
            },
        },
        Command::Grep {
            terms,
            no_aliases,
            all,
            count,
            files,
            pages,
            json,
            max_per_page,
            max_pages,
            context,
            max_columns,
            max_chars,
            full,
        } => command::Command::Grep {
            terms: terms.clone(),
            opts: command::GrepOptions {
                no_aliases: *no_aliases,
                all: *all,
                count: *count,
                files: *files,
                pages: *pages,
                json: *json,
                max_per_page: if *full { 0 } else { *max_per_page },
                max_pages: if *full { 0 } else { *max_pages },
                context: *context,
                max_columns: if *full { 0 } else { *max_columns },
                max_chars: if *full { 0 } else { *max_chars },
            },
        },
    };

    let (code, stdout, stderr) = execute(&cli, &cmd)?;
    let _ = std::io::stdout().lock().write_all(&stdout);
    let _ = std::io::stderr().lock().write_all(&stderr);
    Ok(ExitCode::from(code))
}

/// grep・search・aliases を実行して、終了コード・標準出力・標準エラーを返す。常駐プロセスを使えればそれで、
/// 使えなければこのプロセスで読み込んで実行する。
fn execute(cli: &Cli, cmd: &command::Command) -> okfast::Result<(u8, Vec<u8>, Vec<u8>)> {
    if !cli.no_daemon && daemon::enabled() {
        let started = std::time::Instant::now();
        match daemon::run(&cli.bundle, cli.config.as_deref(), cli.stats, cmd) {
            daemon::Outcome::Done {
                code,
                stdout,
                mut stderr,
            } => {
                if cli.stats {
                    let _ = writeln!(stderr, "okfast: 問い合わせ全体 {:?}", started.elapsed());
                }
                return Ok((code, stdout, stderr));
            }
            daemon::Outcome::Unavailable(why) => {
                if cli.stats {
                    eprintln!("okfast: 常駐プロセスを使わずに実行: {why}");
                }
            }
        }
    }

    let (config, config_path) = Config::discover(&cli.bundle, cli.config.as_deref())?;
    let bundle = load_bundle(cli)?;
    let dict = Dictionary::build(&bundle, &config.aliases)?;
    let cx = command::Context {
        bundle: &bundle,
        dict: &dict,
        config: &config,
        has_config: config_path.is_some(),
    };
    let mut out = Vec::new();
    let code = command::run(cmd, &cx, &mut out)?;
    Ok((code, out, Vec::new()))
}

/// MCP サーバーとして、標準入力が閉じるまで答える。
fn run_mcp(cli: &Cli) -> okfast::Result<ExitCode> {
    let root = std::fs::canonicalize(&cli.bundle).map_err(|e| okfast::Error::Io {
        path: cli.bundle.clone(),
        source: e,
    })?;
    let shown = root.display().to_string();
    // Windows の \\?\ の前置きは読みにくいので外す
    let shown = shown.strip_prefix(r"\\?\").unwrap_or(&shown).to_string();
    let mut run = |cmd: &command::Command| -> okfast::Result<(u8, String)> {
        let (code, stdout, stderr) = execute(cli, cmd)?;
        let mut text = String::from_utf8_lossy(&stdout).into_owned();
        if code >= 2 || !stderr.is_empty() {
            text.push_str(&String::from_utf8_lossy(&stderr));
        }
        Ok((code, text))
    };
    let stdin = std::io::stdin();
    okfast::mcp::serve(stdin.lock(), std::io::stdout().lock(), &shown, &mut run).map_err(|e| {
        okfast::Error::Io {
            path: PathBuf::from("<stdio>"),
            source: e,
        }
    })?;
    Ok(ExitCode::SUCCESS)
}

fn run_daemon(cli: &Cli, action: &DaemonAction) -> okfast::Result<ExitCode> {
    let io = |e: std::io::Error| okfast::Error::Io {
        path: PathBuf::from(daemon::ipc::endpoint()),
        source: e,
    };
    match action {
        DaemonAction::Serve { build_id } => {
            let root = std::fs::canonicalize(&cli.bundle).ok();
            let config = cli
                .config
                .as_deref()
                .map(std::path::absolute)
                .transpose()
                .ok()
                .flatten();
            daemon::serve(build_id.clone(), root.map(|r| (r, config))).map_err(io)?;
            Ok(ExitCode::SUCCESS)
        }
        DaemonAction::Status => match daemon::status() {
            Ok(s) => {
                print!("{s}");
                Ok(ExitCode::SUCCESS)
            }
            Err(_) => {
                println!("常駐プロセスは動いていない（{}）", daemon::ipc::endpoint());
                Ok(ExitCode::from(1))
            }
        },
        DaemonAction::Stop => match daemon::stop() {
            Ok(()) => {
                println!("常駐プロセスを終わらせた");
                Ok(ExitCode::SUCCESS)
            }
            Err(_) => {
                println!("常駐プロセスは動いていない");
                Ok(ExitCode::SUCCESS)
            }
        },
        DaemonAction::Start => {
            daemon::spawn(&cli.bundle, cli.config.as_deref()).map_err(io)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

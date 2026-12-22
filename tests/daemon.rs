//! 常駐プロセス: 自分で実行したときと同じ結果を返すこと、ファイルの変更をすぐに反映すること。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct Env {
    root: PathBuf,
    work: PathBuf,
    endpoint: String,
}

impl Env {
    fn new(name: &str) -> Self {
        let work = std::env::temp_dir().join(format!("okfast-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        let root = work.join("bundle");
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bundle"),
            &root,
        );
        let endpoint = if cfg!(windows) {
            format!(r"\\.\pipe\okfast-test-{name}-{}", std::process::id())
        } else {
            work.join("run")
                .join("d.sock")
                .to_string_lossy()
                .into_owned()
        };
        Env {
            root,
            work,
            endpoint,
        }
    }

    fn okfast(&self, args: &[&str]) -> Output {
        self.okfast_with(args, &[])
    }

    fn okfast_with(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_okfast"))
            .arg("-b")
            .arg(&self.root)
            .args(args)
            .env("OKFAST_DAEMON_ENDPOINT", &self.endpoint)
            .env("OKFAST_CACHE_DIR", self.work.join("cache"))
            .env("OKFAST_DAEMON_IDLE_SECS", "60")
            .env_remove("OKFAST_DAEMON")
            .env_remove("OKFAST_DAEMON_TIMEOUT_SECS")
            .envs(envs.iter().copied())
            .output()
            .unwrap()
    }

    fn wait_ready(&self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            if self.okfast(&["daemon", "status"]).status.success() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("常駐プロセスが起動しない");
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.okfast(&["daemon", "stop"]);
        std::thread::sleep(Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn daemon_matches_local_and_sees_changes() {
    let env = Env::new("daemon");
    let local = env.okfast(&["--no-daemon", "grep", "Widget Pro", "SPK"]);
    assert!(local.status.success());

    // 1 回目: 常駐プロセスがいないので自分で実行し、裏で起動する
    let first = env.okfast(&["--stats", "grep", "Widget Pro", "SPK"]);
    assert_eq!(stdout(&first), stdout(&local));
    env.wait_ready();

    // 常駐プロセスが答え、結果は自分で実行したときと同じ
    let via = env.okfast(&["--stats", "grep", "Widget Pro", "SPK"]);
    let err = String::from_utf8_lossy(&via.stderr);
    assert!(err.contains("常駐プロセスで実行"), "{err}");
    assert_eq!(stdout(&via), stdout(&local));
    assert_eq!(via.status.code(), local.status.code());

    // eval: 正解のファイルはバンドルの外に置き、パスは常駐プロセスに絶対パスで渡す
    let gold = env.root.parent().unwrap().join("gold.json");
    std::fs::write(
        &gold,
        r#"{"items":[{"id":"A","queries":[["Widget Pro"]],"alias_queries":[["WP"]],
            "facts":[{"m":1,"page":"notes/widget.md|notes/other.md","re":"概要|全角"}]}]}"#,
    )
    .unwrap();
    let gold = gold.to_string_lossy().into_owned();
    for args in [
        vec!["eval", gold.as_str()],
        vec![
            "eval",
            "--k",
            "1,2",
            "--detail",
            "--per-page",
            "0",
            gold.as_str(),
        ],
        vec!["eval", "--json", "--all", gold.as_str()],
    ] {
        let mut no = vec!["--no-daemon"];
        no.extend_from_slice(&args);
        let a = env.okfast_with(
            &{
                let mut v = vec!["--stats"];
                v.extend_from_slice(&args);
                v
            },
            &[],
        );
        let b = env.okfast(&no);
        assert!(
            String::from_utf8_lossy(&a.stderr).contains("常駐プロセスで実行"),
            "{args:?}"
        );
        assert_eq!(stdout(&a), stdout(&b), "{args:?}");
        assert_eq!(a.status.code(), Some(0), "{args:?}");
    }
    assert!(stdout(&env.okfast(&["eval", &gold])).contains("## alias_queries（1 問・正解 1 件）"));

    for args in [
        &["aliases", "WP"][..],
        &["aliases", "--json", "ウィジェットプロ"],
        &["grep", "-c", "ウィジェットプロ"],
        &["grep", "--all", "-l", "Widget"],
        &["grep", "存在しない語"],
        &["grep", "-C", "1", "-m", "1", "--max-pages", "1", "WP"],
        &["grep", "--full", "--max-columns", "5", "Widget"],
        &["grep", "--pages", "--all", "Widget"],
        &["search", "Widget Pro", "SPK"],
        &["search", "--json", "--all", "-n", "1", "Widget"],
        &["search", "存在しない語"],
        &["search", "--body", "2", "--body-lines", "6", "Widget Pro"],
        &["search", "--explain", "--outline-max", "3", "Widget"],
        &["search", "--json", "--explain", "--no-outline", "Widget"],
        &[
            "search",
            "--timeline-chain",
            "0",
            "--timeline-depth",
            "all",
            "--timeline-from",
            "latest",
            "--timeline-order",
            "desc",
            "Widget Pro",
        ],
        &[
            "search", "--json", "--path", "**/*.md", "--path", "notes/**", "Widget",
        ],
    ] {
        let mut no = vec!["--no-daemon"];
        no.extend_from_slice(args);
        let a = env.okfast(args);
        let b = env.okfast(&no);
        assert_eq!(stdout(&a), stdout(&b), "{args:?}");
        assert_eq!(a.status.code(), b.status.code(), "{args:?}");
    }

    // 追加・変更・削除を、書いた直後の問い合わせで反映する
    let page = env.root.join("notes").join("new.md");
    std::fs::write(&page, "---\ntype: Note\n---\nzqx first\n").unwrap();
    let o = env.okfast(&["grep", "-l", "zqx"]);
    assert!(stdout(&o).contains("notes/new.md"), "{}", stdout(&o));
    std::fs::write(&page, "---\ntype: Note\n---\nzqy second\n").unwrap();
    assert_eq!(env.okfast(&["grep", "zqx"]).status.code(), Some(1));
    assert!(env.okfast(&["grep", "zqy"]).status.success());
    std::fs::remove_file(&page).unwrap();
    assert_eq!(env.okfast(&["grep", "zqy"]).status.code(), Some(1));

    // type のない .md は概念ではないので読まない。type を足せば読み、消せばまた読まない（OKF 0.3 §3.2）
    std::fs::write(&page, "---\ntitle: x\n---\nzqv\n").unwrap();
    assert_eq!(env.okfast(&["grep", "zqv"]).status.code(), Some(1));
    std::fs::write(&page, "---\ntype: Note\n---\nzqv\n").unwrap();
    assert!(env.okfast(&["grep", "zqv"]).status.success());
    std::fs::write(&page, "zqv\n").unwrap();
    assert_eq!(env.okfast(&["grep", "zqv"]).status.code(), Some(1));
    std::fs::remove_file(&page).unwrap();

    // ディレクトリの追加と名前の変更
    let dir = env.root.join("newdir");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("a.md"), "---\ntype: Note\n---\nzqw\n").unwrap();
    std::fs::rename(&dir, env.root.join("moved")).unwrap();
    let o = env.okfast(&["grep", "-l", "zqw"]);
    assert!(stdout(&o).contains("moved/a.md"), "{}", stdout(&o));
    assert!(!stdout(&o).contains("newdir/"), "{}", stdout(&o));

    // 答えが上限までに来なければ、自分で実行して同じ結果を返し、常駐プロセスを終わらせる
    let local = env.okfast(&["--no-daemon", "grep", "Widget"]);
    let timed = env.okfast_with(
        &["--stats", "grep", "Widget"],
        &[("OKFAST_DAEMON_TIMEOUT_SECS", "0")],
    );
    assert_eq!(stdout(&timed), stdout(&local));
    let err = String::from_utf8_lossy(&timed.stderr);
    assert!(err.contains("以内に答えない"), "{err}");
    let start = Instant::now();
    while env.okfast(&["daemon", "status"]).status.success() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "常駐プロセスが終わらない"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // 次の呼び出しで起動し直し、また常駐プロセスが答える
    let _ = env.okfast(&["grep", "Widget"]);
    env.wait_ready();

    // 設定の変更（辞書が変わる）
    let before = stdout(&env.okfast(&["aliases", "WP"]));
    std::fs::write(env.root.join("okfast.toml"), "").unwrap();
    let after = env.okfast(&["aliases", "WP"]);
    assert_ne!(stdout(&after), before);
    assert_eq!(
        stdout(&after),
        stdout(&env.okfast(&["--no-daemon", "aliases", "WP"]))
    );

    // 設定の誤りは、自分で実行したときと同じく終了コード 2
    std::fs::write(env.root.join("okfast.toml"), "[nope]\n").unwrap();
    assert_eq!(env.okfast(&["grep", "Widget"]).status.code(), Some(2));
}

#[test]
fn drift_via_daemon_matches_local() {
    let env = Env::new("drift");
    // 試験用のバンドルに drift の材料を足す（印の行・写し・設定）
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/drift");
    let _ = std::fs::remove_dir_all(&env.root);
    copy_dir(&src, &env.root);
    let local = env.okfast(&["--no-daemon", "drift"]);
    let _ = env.okfast(&["drift"]);
    env.wait_ready();
    let via = env.okfast(&["--stats", "drift"]);
    let err = String::from_utf8_lossy(&via.stderr);
    assert!(err.contains("常駐プロセスで実行"), "{err}");
    assert_eq!(stdout(&via), stdout(&local));
    assert!(stdout(&via).contains("候補 2"), "{}", stdout(&via));
    for args in [
        &["drift", "--json"][..],
        &["drift", "--path", "notes/**", "-n", "1"],
        &["drift", "--min-score", "0.75", "--all"],
        &["stale", "--at", "2026-12-01"],
        &[
            "stale",
            "--at",
            "2026-09-01T00:00:00+09:00",
            "--within",
            "30d",
            "--json",
        ],
        &["stale", "--path", "notes/**", "--all", "--at", "2026-12-01"],
    ] {
        let mut no = vec!["--no-daemon"];
        no.extend_from_slice(args);
        let a = env.okfast(args);
        let b = env.okfast(&no);
        assert_eq!(stdout(&a), stdout(&b), "{args:?}");
        assert_eq!(a.status.code(), b.status.code(), "{args:?}");
    }
    // 写しに印を付けると、候補から消える
    let p = env.root.join("meetings").join("0302.md");
    let t = std::fs::read_to_string(&p).unwrap();
    std::fs::write(
        &p,
        t.replace(
            "【結論】Widget Pro の価格は据え置き",
            "【結論・3/16に変更】Widget Pro の価格は据え置き",
        ),
    )
    .unwrap();
    let o = env.okfast(&["drift", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["marks"], 4);
    assert_eq!(v["total_candidates"], 1);
}

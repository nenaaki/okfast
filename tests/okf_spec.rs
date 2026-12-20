//! OKF 0.3 への準拠: 概念の判定（§3.2）、バンドルの版（§8.1）、frontmatter の空の値（§11.2）。

use okfast::bundle::{Bundle, read_meta};
use okfast::check;
use okfast::config::Config;
use std::path::PathBuf;

fn bundle_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("okfast-spec-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (rel, text) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn rels(pages: &[std::sync::Arc<okfast::bundle::Page>]) -> Vec<&str> {
    pages.iter().map(|p| p.rel.as_str()).collect()
}

#[test]
fn concepts_need_a_type() {
    let root = bundle_dir(
        "concepts",
        &[
            ("index.md", "---\nokf_version: \"0.3\"\n---\n# 一覧\n"),
            ("log.md", "# 記録\n"),
            ("a.md", "---\ntype: Note\n---\n本文\n"),
            ("README.md", "# 説明\n"),
            ("AGENTS.md", "---\ntitle: エージェント向け\n---\n本文\n"),
            ("empty-type.md", "---\ntype: ''\n---\n本文\n"),
            ("null-type.md", "---\ntype:\n---\n本文\n"),
            ("broken.md", "---\ntype: [unclosed\n---\n本文\n"),
            ("list.md", "---\n- a\n---\n本文\n"),
            ("sub/b.md", "---\ntype: Metric\n---\n本文\n"),
            (".hidden/c.md", "---\ntype: Note\n---\n本文\n"),
            ("asset.txt", "---\ntype: Note\n---\n"),
        ],
    );
    let b = Bundle::load(&root).unwrap();
    assert_eq!(rels(&b.pages), vec!["a.md", "sub/b.md"]);
    assert_eq!(
        rels(&b.skipped),
        vec![
            "AGENTS.md",
            "README.md",
            "broken.md",
            "empty-type.md",
            "list.md",
            "null-type.md"
        ]
    );

    // config check は、読まない .md を内容の所見として挙げる（設定の警告にはしない）
    let report = check::check(&b, &Config::default(), None).unwrap();
    let head: Vec<&str> = report.sections[0]
        .findings
        .iter()
        .map(|f| f.message.as_str())
        .collect();
    assert!(
        head.iter().any(|m| m.starts_with("okf_version: 0.3")),
        "{head:?}"
    );
    assert!(
        head.iter()
            .any(|m| m.contains("type のない .md") && m.contains("3 件")),
        "{head:?}"
    );
    assert!(
        head.iter()
            .any(|m| m.contains("frontmatter のない .md") && m.contains("README.md")),
        "{head:?}"
    );
    assert!(
        head.iter()
            .any(|m| m.contains("読めないので") && m.contains("2 件")),
        "{head:?}"
    );

    // 読み直し（rescan）と、1 ファイルの更新（update）でも同じ分け方になる
    let (again, _) = b.rescan().unwrap();
    assert_eq!(rels(&again.pages), rels(&b.pages));
    assert_eq!(rels(&again.skipped), rels(&b.skipped));
    std::fs::write(root.join("README.md"), "---\ntype: Guide\n---\n").unwrap();
    std::fs::write(root.join("a.md"), "# type を消した\n").unwrap();
    let up = b.update(&["README.md".into(), "a.md".into()]).unwrap();
    assert_eq!(rels(&up.pages), vec!["README.md", "sub/b.md"]);
    assert!(rels(&up.skipped).contains(&"a.md"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn bundle_metadata() {
    let root = bundle_dir(
        "meta",
        &[
            (
                "index.md",
                "---\nokf_version: \"0.3\"\ntitle: 例\ndescription: 例のバンドル\nlicense: CC-BY-4.0\nx-acme-owner: team:a\n---\n# 一覧\n",
            ),
            ("a.md", "---\ntype: Note\n---\n"),
        ],
    );
    let m = read_meta(&root).unwrap();
    assert_eq!(m.okf_version.as_deref(), Some("0.3"));
    assert_eq!(m.title.as_deref(), Some("例"));
    assert_eq!(m.description.as_deref(), Some("例のバンドル"));
    assert_eq!(m.license.as_deref(), Some("CC-BY-4.0"));
    assert_eq!(m.error, None);

    // index.md がない・frontmatter がないときは空
    std::fs::write(root.join("index.md"), "# 一覧\n").unwrap();
    assert_eq!(read_meta(&root).unwrap(), Default::default());
    std::fs::remove_file(root.join("index.md")).unwrap();
    assert_eq!(read_meta(&root).unwrap(), Default::default());

    // 宣言が 0.3 以外でも拒まない（§12）
    std::fs::write(root.join("index.md"), "---\nokf_version: \"0.2\"\n---\n").unwrap();
    let b = Bundle::load(&root).unwrap();
    let report = check::check(&b, &Config::default(), None).unwrap();
    assert!(
        report.sections[0].findings.iter().any(|f| f
            .message
            .starts_with("okf_version: 0.2（okfast は OKF 0.3 として読む")),
        "{:?}",
        report.sections[0].findings
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// root の外を指すシンボリックリンクは読まない（§3.2）。中を指すものは読む。
#[cfg(unix)]
#[test]
fn symlinks_outside_root_are_not_read() {
    let outside = bundle_dir("outside", &[("x.md", "---\ntype: Note\n---\n外\n")]);
    let root = bundle_dir("links", &[("a.md", "---\ntype: Note\n---\n中\n")]);
    std::os::unix::fs::symlink(outside.join("x.md"), root.join("out.md")).unwrap();
    std::os::unix::fs::symlink(root.join("a.md"), root.join("in.md")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("outdir")).unwrap();
    let b = Bundle::load(&root).unwrap();
    assert_eq!(rels(&b.pages), vec!["a.md", "in.md"]);
    let up = b.update(&["out.md".into()]).unwrap();
    assert_eq!(rels(&up.pages), vec!["a.md", "in.md"]);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

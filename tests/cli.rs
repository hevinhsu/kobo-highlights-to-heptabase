use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "kobo-heptabase-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kobo-heptabase"));
        command.current_dir(&self.0);
        command.env("KOBO_APP_DIR", self.0.join("app"));
        for key in ["KOBO_EXPORT_URL", "KOBO_OUTPUT_DIR", "KOBO_MAX_AGE_SECONDS"] {
            command.env_remove(key);
        }
        command
    }
    fn bundles(&self) -> Vec<PathBuf> {
        fs::read_dir(self.0.join("app/data/books/demo"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect()
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn import_is_repeatable_without_overwriting_or_claiming_freshness() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.0.join("input.md"), include_str!("fixtures/book.md")).unwrap();
    for _ in 0..2 {
        let output = sandbox.run(&["import", "--book-id", "demo", "--input", "input.md"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let bundles = sandbox.bundles();
    assert_eq!(bundles.len(), 2);
    for bundle in bundles {
        let content = fs::read_to_string(bundle.join("book.md")).unwrap();
        assert_eq!(content.matches("筆記：保留完整內容。").count(), 1);
        assert!(bundle.join("COMPLETE").exists());
        assert!(fs::read_to_string(bundle.join("provenance.txt"))
            .unwrap()
            .contains("unverified-snapshot"));
    }
}

#[test]
fn unknown_format_fails_without_creating_output() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.0.join("input.md"), "<html>Please sign in</html>").unwrap();
    assert!(!sandbox
        .run(&["import", "--book-id", "demo", "--input", "input.md"])
        .status
        .success());
    assert!(!sandbox.0.join("app/data/books").exists());
}

#[test]
fn refuses_stale_download_before_network_access() {
    let sandbox = Sandbox::new();
    let result = sandbox.run(&[
        "download",
        "--book-id",
        "demo",
        "--source-synced-at",
        "1",
        "--export-generated-at",
        "2",
    ]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("freshness"));
    assert!(!sandbox.0.join("app/data/books").exists());
}

#[test]
fn refuses_path_traversal_and_duplicate_options() {
    let sandbox = Sandbox::new();
    assert!(!sandbox
        .run(&["import", "--book-id", "../escape", "--input", "unused"])
        .status
        .success());
    assert!(!sandbox
        .run(&[
            "import",
            "--book-id",
            "demo",
            "--book-id",
            "second",
            "--input",
            "unused"
        ])
        .status
        .success());
}

#[test]
fn env_quote_edge_case_does_not_panic() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.0.join(".env"), "KOBO_EXPORT_URL='\n").unwrap();
    let result = sandbox.run(&["import", "--book-id", "demo", "--input", "missing"]);
    assert!(!result.status.success());
    assert!(!String::from_utf8_lossy(&result.stderr).contains("panicked"));
}

#[test]
fn imports_api_json_and_preserves_raw_response() {
    let sandbox = Sandbox::new();
    fs::write(
        sandbox.0.join("input.json"),
        include_str!("fixtures/annotations.json"),
    )
    .unwrap();
    let result = sandbox.run(&[
        "import-json",
        "--book-id",
        "demo",
        "--title",
        "測試書籍",
        "--input",
        "input.json",
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bundle = sandbox.bundles().pop().unwrap();
    assert!(bundle.join("raw.json").exists());
    assert!(bundle.join("COMPLETE").exists());
    let md = fs::read_to_string(bundle.join("book.md")).unwrap();
    assert!(md.starts_with("# 測試書籍"));
    assert_eq!(md.matches("第一段").count(), 1);
    assert_eq!(md.matches("## 同名章節").count(), 2);
}

#[test]
fn partial_api_page_does_not_create_snapshot() {
    let sandbox = Sandbox::new();
    fs::write(
        sandbox.0.join("input.json"),
        r#"{"annotations": [], "nextPageOffsetToken": "next"}"#,
    )
    .unwrap();
    let result = sandbox.run(&[
        "import-json",
        "--book-id",
        "demo",
        "--title",
        "書",
        "--input",
        "input.json",
    ]);
    assert!(!result.status.success());
    assert!(!sandbox.0.join("app/data/books").exists());
}

#[cfg(unix)]
#[test]
fn mocked_download_saves_provenance_and_never_caches_on_failure() {
    use std::{
        os::unix::fs::PermissionsExt,
        time::{SystemTime, UNIX_EPOCH},
    };
    let sandbox = Sandbox::new();
    let bin = sandbox.0.join("bin");
    fs::create_dir(&bin).unwrap();
    let mock = bin.join("curl");
    fs::write(
        &mock,
        "#!/bin/sh\n/bin/cat >/dev/null\n/bin/cat \"$MOCK_EXPORT\"\n",
    )
    .unwrap();
    fs::set_permissions(&mock, fs::Permissions::from_mode(0o700)).unwrap();
    let fixture = sandbox.0.join("fixture.md");
    fs::write(&fixture, include_str!("fixtures/book.md")).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .to_string();
    let args = [
        "download",
        "--book-id",
        "demo",
        "--source-synced-at",
        &now,
        "--export-generated-at",
        &now,
    ];
    let invoke = || {
        sandbox
            .command()
            .args(args)
            .env("PATH", &bin)
            .env("MOCK_EXPORT", &fixture)
            .env(
                "KOBO_EXPORT_URL",
                "https://example.invalid/export?secret=signed",
            )
            .output()
            .unwrap()
    };
    let output = invoke();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("secret="));
    let bundle = sandbox.bundles().pop().unwrap();
    let provenance = fs::read_to_string(bundle.join("provenance.txt")).unwrap();
    assert!(provenance.contains("user-attested-not-server-verified"));
    assert!(!provenance.contains("secret="));
    assert_eq!(
        fs::metadata(bundle.join("raw.md"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    fs::write(&mock, "#!/bin/sh\n/bin/cat >/dev/null\nexit 22\n").unwrap();
    assert!(!invoke().status.success());
    assert_eq!(sandbox.bundles().len(), 1);
}

#[test]
fn info_is_read_only_and_init_requires_confirmation_then_preserves_old_exports() {
    let sandbox = Sandbox::new();
    let info = sandbox.run(&["info"]);
    assert!(info.status.success());
    assert!(String::from_utf8_lossy(&info.stdout).contains("app/data/books"));
    assert!(!sandbox.0.join("app").exists());
    let refused = sandbox.run(&["init"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("危險操作"));
    assert!(!sandbox.0.join("app").exists());
    assert!(sandbox.run(&["init", "--yes"]).status.success());
    let old = sandbox.0.join("app/data/books/old.md");
    fs::write(&old, "existing export").unwrap();
    assert!(sandbox
        .run(&["init", "--data-dir", "new-data", "--yes"])
        .status
        .success());
    assert_eq!(fs::read_to_string(old).unwrap(), "existing export");
    let info = sandbox.run(&["info"]);
    assert!(String::from_utf8_lossy(&info.stdout).contains("new-data/books"));
    fs::write(sandbox.0.join("input.md"), include_str!("fixtures/book.md")).unwrap();
    assert!(sandbox
        .run(&["import", "--book-id", "demo", "--input", "input.md"])
        .status
        .success());
    assert_eq!(
        fs::read_dir(sandbox.0.join("new-data/books/demo"))
            .unwrap()
            .count(),
        1
    );
    // No data-dir argument explicitly resets the configured root to the default.
    assert!(sandbox.run(&["init", "--yes"]).status.success());
    assert!(String::from_utf8_lossy(&sandbox.run(&["info"]).stdout).contains("app/data/books"));
    assert!(sandbox.0.join("new-data/books/demo").exists());
}

#[test]
fn init_recovers_invalid_config_only_after_confirmation() {
    let sandbox = Sandbox::new();
    fs::create_dir(sandbox.0.join("app")).unwrap();
    let config = sandbox.0.join("app/config.json");
    fs::write(&config, "broken configuration").unwrap();
    assert!(!sandbox.run(&["info"]).status.success());
    assert!(!sandbox.run(&["init"]).status.success());
    assert_eq!(fs::read_to_string(&config).unwrap(), "broken configuration");
    assert!(sandbox.run(&["init", "--yes"]).status.success());
    assert!(sandbox.run(&["info"]).status.success());
}

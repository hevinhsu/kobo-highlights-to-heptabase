use kobo_heptabase::{parse_annotations_json, parse_markdown, validate_freshness};
use std::{
    collections::HashMap,
    env, fs,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

mod bridge;
mod tui;

const HELP: &str = "kobo-heptabase 0.1.0

用法：
  kobo-heptabase                      啟動本機 Kobo SQLite TUI
  kobo-heptabase tui [--output-dir DIR] [--snapshot DIR]
  kobo-heptabase sync --book-id ID [--apply] [--recover-card-id UUID]
  kobo-heptabase info                 顯示設定與資料位置
  kobo-heptabase init [--data-dir DIR] [--yes]  危險：重新設定資料位置
  kobo-heptabase login                開啟專用 Chrome 視窗登入 Kobo
  kobo-heptabase import --book-id ID --input FILE
  kobo-heptabase import-json --book-id ID --title TITLE --input FILE
  kobo-heptabase download --book-id ID --source-synced-at UNIX_SECONDS --export-generated-at UNIX_SECONDS

選項：
  --output-dir DIR       預設使用 App 資料目錄；書籍分別存放於 books/<book-id>
  --max-age-seconds N    預設使用 KOBO_MAX_AGE_SECONDS 或 900

download 從 .env 或環境變數 KOBO_EXPORT_URL 取得 HTTPS 匯出連結。
每次產生獨立目錄，包含 raw.md（或 raw.json）、book.md 與 provenance.txt。
時間為使用者確認的 UTC Unix seconds，並非 Kobo 伺服器驗證結果。
import 為離線快照，不會宣稱資料為最新。
TUI 請先同步手機，再開啟 Mac Kobo App 手動同步；R 僅重讀本機資料。
login 為舊版 Web 實驗入口；本機 TUI 不需登入。sync 預設預覽，--apply 才寫入 Heptabase（需開啟 App 並啟用 CLI）。詳見 docs/design.md。";

fn main() {
    if let Err(error) = run() {
        eprintln!("錯誤：{error}");
        std::process::exit(1);
    }
}

fn load_env() -> Result<HashMap<String, String>, String> {
    let mut values = HashMap::new();
    let env_path = env::var_os("KOBO_ENV_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if Path::new(".env").exists() {
                PathBuf::from(".env")
            } else {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".env")
            }
        });
    match fs::read_to_string(env_path) {
        Ok(contents) => {
            for (i, line) in contents.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let (key, value) = line
                    .split_once('=')
                    .ok_or_else(|| format!(".env 第 {} 行缺少 =", i + 1))?;
                let value = value.trim();
                let value = if value.len() >= 2
                    && (value.starts_with('"') && value.ends_with('"')
                        || value.starts_with('\'') && value.ends_with('\''))
                {
                    &value[1..value.len() - 1]
                } else {
                    value
                };
                values.insert(key.trim().to_string(), value.to_string());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(format!("無法讀取 .env：{e}")),
    }
    for key in [
        "KOBO_EXPORT_URL",
        "KOBO_OUTPUT_DIR",
        "KOBO_MAX_AGE_SECONDS",
        "KOBO_STATE_DIR",
        "KOBO_BRIDGE_PATH",
        "KOBO_NODE",
        "KOBO_DATABASE_PATH",
        "KOBO_APP_DIR",
        "HEPTABASE_CLI",
    ] {
        if let Ok(value) = env::var(key) {
            values.insert(key.to_string(), value);
        }
    }
    Ok(values)
}

fn required<'a>(args: &'a HashMap<String, String>, name: &str) -> Result<&'a str, String> {
    args.get(name)
        .map(String::as_str)
        .ok_or_else(|| format!("缺少 {name}"))
}

fn numeric(value: &str, name: &str) -> Result<u64, String> {
    value.parse().map_err(|_| format!("{name} 必須為非負整數"))
}

fn run() -> Result<(), String> {
    let mut cli = env::args().skip(1);
    let command = cli.next().unwrap_or_default();
    if command.is_empty() && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        return tui::run(&load_env()?, vec![]);
    }
    if ["", "help", "--help", "-h"].contains(&command.as_str()) {
        println!("{HELP}");
        return Ok(());
    }
    if command == "--version" {
        println!("kobo-heptabase {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if command == "tui" {
        let args: Vec<String> = cli.collect();
        if args == ["--help"] {
            println!("{HELP}");
            return Ok(());
        }
        return tui::run(&load_env()?, args);
    }
    if command == "info" || command == "init" {
        let settings = load_env()?;
        let paths = match kobo_heptabase::storage::Paths::load(&settings) {
            Ok(paths) => paths,
            Err(e) if command == "init" => {
                eprintln!("現有設定無法讀取：{e}；init 確認後會取代該設定。");
                kobo_heptabase::storage::Paths::defaults(&settings)?
            }
            Err(e) => return Err(e),
        };
        if command == "info" {
            if cli.next().is_some() {
                return Err("info 不接受額外參數".into());
            }
            println!(
                "設定檔：{}\n資料目錄：{}\n書籍目錄：{}\n同步狀態：{}\nKobo SQLite：{}\n初始化：{}",
                paths.config.display(),
                paths.data.display(),
                paths.data.join("books").display(),
                paths.app.join("sync").display(),
                kobo_heptabase::kobo_sqlite::database_path(&settings)?.display(),
                if paths.initialized {
                    "已完成"
                } else {
                    "尚未執行 init，使用預設位置"
                }
            );
            return Ok(());
        }
        let mut requested = None;
        let mut yes = false;
        while let Some(arg) = cli.next() {
            match arg.as_str() {
                "--data-dir" if requested.is_none() => {
                    requested = Some(PathBuf::from(
                        cli.next()
                            .filter(|v| !v.starts_with("--"))
                            .ok_or("--data-dir 缺少值")?,
                    ))
                }
                "--yes" if !yes => yes = true,
                _ => return Err(format!("未知或重複 init 選項：{arg}")),
            }
        }
        let destination = kobo_heptabase::storage::absolute(
            requested.as_deref().unwrap_or(&paths.app.join("data")),
        )?;
        eprintln!("危險操作：init 將覆寫儲存位置設定，後續匯出會改用新位置。\n目前：{}\n新位置：{}\n既有 Markdown 不會刪除或搬移；此操作不會重設 Kobo 或 Heptabase。", paths.data.display(), destination.display());
        if !yes {
            if !std::io::stdin().is_terminal() {
                return Err("init 需要互動確認；確定重新設定時可使用 --yes".into());
            }
            eprint!("請輸入 INIT 確認，其他輸入取消：");
            std::io::stderr().flush().map_err(|e| e.to_string())?;
            let mut answer = String::new();
            std::io::stdin()
                .read_line(&mut answer)
                .map_err(|e| e.to_string())?;
            if answer.trim() != "INIT" {
                println!("已取消，設定未變更。");
                return Ok(());
            }
        }
        let data = paths.initialize(requested.as_deref())?;
        println!(
            "已設定資料目錄：{}\n書籍匯出位置：{}/books/<book-id>/highlights.md",
            data.display(),
            data.display()
        );
        return Ok(());
    }
    if command == "sync" {
        let mut id = None;
        let mut apply = false;
        let mut recover = None;
        while let Some(arg) = cli.next() {
            match arg.as_str() {
                "--book-id" if id.is_none() => {
                    id = Some(
                        cli.next()
                            .filter(|s| !s.starts_with("--"))
                            .ok_or("--book-id 缺少值")?,
                    )
                }
                "--recover-card-id" if recover.is_none() => {
                    recover = Some(
                        cli.next()
                            .filter(|s| !s.starts_with("--"))
                            .ok_or("--recover-card-id 缺少值")?,
                    )
                }
                "--apply" if !apply => apply = true,
                _ => return Err(format!("未知或重複 sync 選項：{arg}")),
            }
        }
        let id = id.ok_or("sync 缺少 --book-id")?;
        if !kobo_heptabase::workflow::valid_id(&id) {
            return Err("無效的 Kobo book ID".into());
        }
        let settings = load_env()?;
        let app = kobo_heptabase::storage::Paths::load(&settings)?.app;
        println!("同步提醒：請先同步手機，再開啟 Mac Kobo App 手動同步。來源為未驗證的本機快照。");
        let book = kobo_heptabase::kobo_sqlite::Desktop::open(
            &kobo_heptabase::kobo_sqlite::database_path(&settings)?,
        )?
        .book(&id)?;
        let client = kobo_heptabase::heptabase::Client {
            program: settings
                .get("HEPTABASE_CLI")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("heptabase")),
        };
        let result = client.sync(&app, &id, &book, apply, recover.as_deref())?;
        println!("{}", result.message);
        if let Some(card) = result.card_id {
            println!("Heptabase card：{card}");
        }
        if !apply {
            println!("確認後使用 sync --book-id {id} --apply 寫入。");
        }
        return Ok(());
    }
    if command == "login" {
        if cli.next().is_some() {
            return Err("login 不接受額外參數".into());
        }
        println!("請在新開啟的 Chrome 視窗完成 Kobo 登入，完成後會自動返回。登入 session 僅保存於本機。 ");
        bridge::Job::start(&bridge::Config::new(&load_env()?), "login", None)?.wait()?;
        println!("Kobo 登入完成；執行 kobo-heptabase 開始選書。 ");
        return Ok(());
    }
    if !["download", "import", "import-json"].contains(&command.as_str()) {
        return Err(format!("未知指令：{command}；使用 --help"));
    }
    let mut args = HashMap::new();
    while let Some(key) = cli.next() {
        if key == "--help" {
            println!("{HELP}");
            return Ok(());
        }
        let allowed = [
            "--book-id",
            "--input",
            "--title",
            "--output-dir",
            "--source-synced-at",
            "--export-generated-at",
            "--max-age-seconds",
        ];
        if !allowed.contains(&key.as_str()) {
            return Err(format!("未知選項：{key}"));
        }
        let value = cli
            .next()
            .filter(|v| !v.starts_with("--"))
            .ok_or_else(|| format!("{key} 缺少值"))?;
        if args.insert(key.clone(), value).is_some() {
            return Err(format!("重複選項：{key}"));
        }
    }
    let settings = load_env()?;
    if command != "import-json" && args.contains_key("--title") {
        return Err("--title 僅用於 import-json".into());
    }
    let book_id = required(&args, "--book-id")?;
    if book_id.is_empty()
        || book_id.len() > 128
        || !book_id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err("book-id 限 1–128 個 ASCII 字母、數字、-、_，請使用 Kobo 穩定書籍 ID".into());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    let (raw, provenance) = if command == "download" {
        if args.contains_key("--input") {
            return Err("download 不接受 --input".into());
        }
        let synced = numeric(required(&args, "--source-synced-at")?, "source-synced-at")?;
        let generated = numeric(
            required(&args, "--export-generated-at")?,
            "export-generated-at",
        )?;
        let age = args
            .get("--max-age-seconds")
            .or_else(|| settings.get("KOBO_MAX_AGE_SECONDS"))
            .map(String::as_str)
            .unwrap_or("900");
        let age = numeric(age, "max-age-seconds")?;
        validate_freshness(now.as_secs(), synced, generated, age)?;
        let url = settings
            .get("KOBO_EXPORT_URL")
            .filter(|s| !s.is_empty())
            .ok_or("請在 .env 填入 KOBO_EXPORT_URL（Kobo 新產生的 Markdown 匯出下載連結）")?;
        let raw = download(url)?;
        let completed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs();
        validate_freshness(completed, synced, generated, age)?;
        (raw, format!("source=download\nfreshness=user-attested-not-server-verified\nsource_synced_at={synced}\nexport_generated_at={generated}\nmax_age_seconds={age}\ndownload_completed_at={completed}\n"))
    } else {
        if [
            "--source-synced-at",
            "--export-generated-at",
            "--max-age-seconds",
        ]
        .iter()
        .any(|k| args.contains_key(*k))
        {
            return Err("import 為未驗證的本機快照，不接受 freshness 選項".into());
        }
        let path = required(&args, "--input")?;
        let metadata = fs::metadata(path).map_err(|e| format!("無法讀取輸入：{e}"))?;
        if metadata.len() > 8 * 1024 * 1024 {
            return Err("輸入超過 8 MiB 上限".into());
        }
        (
            fs::read_to_string(path).map_err(|e| format!("輸入必須是 UTF-8：{e}"))?,
            "source=local-import\nfreshness=unverified-snapshot\n".to_string(),
        )
    };
    let book = if command == "import-json" {
        parse_annotations_json(&raw, required(&args, "--title")?)?
    } else {
        parse_markdown(&raw)?
    };
    let root = match args.get("--output-dir") {
        Some(path) => PathBuf::from(path),
        None => kobo_heptabase::storage::Paths::load(&settings)?.data,
    };
    let parent = root.join("books").join(book_id);
    fs::create_dir_all(&parent).map_err(|e| format!("無法建立輸出路徑：{e}"))?;
    let bundle = parent.join(now.as_nanos().to_string());
    private_dir(&bundle).map_err(|e| format!("無法建立快照：{e}"))?;
    private_write(
        &bundle.join(if command == "import-json" {
            "raw.json"
        } else {
            "raw.md"
        }),
        raw.as_bytes(),
    )?;
    private_write(&bundle.join("book.md"), book.markdown().as_bytes())?;
    private_write(
        &bundle.join("provenance.txt"),
        format!(
            "book_id={book_id}\nimported_at={}\nduplicates_removed={}\n{provenance}",
            now.as_secs(),
            book.duplicates
        )
        .as_bytes(),
    )?;
    // Completion marker is written last; incomplete bundles must never be uploaded.
    private_write(&bundle.join("COMPLETE"), b"ok\n")?;
    let canonical = fs::canonicalize(&bundle).unwrap_or(bundle);
    println!(
        "已產生 {}\n移除 {} 筆章節內重複 annotation。\nFreshness：{}",
        canonical.join("book.md").display(),
        book.duplicates,
        if command != "download" {
            "未驗證的本機快照"
        } else {
            "使用者確認；未經 Kobo 伺服器驗證"
        }
    );
    Ok(())
}

fn download(url: &str) -> Result<String, String> {
    if !url.starts_with("https://") || url.chars().any(char::is_control) || url.len() > 16384 {
        return Err("匯出 URL 必須是有效 HTTPS 連結且不可含控制字元".into());
    }
    // Keep signed URLs out of argv, shell expansion, logs and the exported bundle.
    let escaped = url.replace('\\', "\\\\").replace('"', "\\\"");
    let config = format!("url = \"{escaped}\"\n");
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--config",
            "-",
            "--silent",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "60",
            "--connect-timeout",
            "15",
            "--max-filesize",
            "8388608",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("無法執行 curl：{e}"))?;
    child
        .stdin
        .take()
        .ok_or("無法寫入 curl 設定")?
        .write_all(config.as_bytes())
        .map_err(|_| "無法傳入下載設定")?;
    let result = child.wait_with_output().map_err(|_| "下載程序失敗")?;
    if !result.status.success() {
        return Err("下載失敗：請確認網路、連結是否過期，以及是否需要登入。請重新產生 Kobo 匯出；不會使用舊快取".into());
    }
    if result.stdout.len() > 8 * 1024 * 1024 {
        return Err("下載超過 8 MiB 上限".into());
    }
    String::from_utf8(result.stdout).map_err(|_| "下載內容不是 UTF-8 Markdown".into())
}

fn private_dir(path: &PathBuf) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn private_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|e| format!("無法建立快照檔：{e}"))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("無法儲存快照檔：{e}"))
}

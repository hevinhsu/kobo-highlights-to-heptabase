# kobo-heptabase

Rust CLI：在 TUI 選取 Mac Kobo App 的本機書籍，將 highlights 按章節分組、去重後匯出 Markdown。可由 TUI 手動確認後，透過官方 CLI 寫入 Heptabase card。

使用前，請先在手機 Kobo App 完成同步，再開啟 Mac Kobo App 手動同步。TUI 只讀取本機 SQLite，不會觸發同步，也無法確認手機尚未上傳的劃線。

## 功能需求

| 項目 | 行為 |
| --- | --- |
| Kobo 來源 | 唯讀存取 Mac Kobo App 的 SQLite，手機與 Mac App 都由使用者手動同步；TUI 提供提醒 |
| 書目篩選 | 只顯示有可見筆記或 highlights 的書；排除只有書籤、已刪除與空白記錄 |
| 章節名稱 | 以 Kobo 目錄對應真正的章／節名稱，處理章節標題與正文分檔，避免直接顯示 XHTML 路徑 |
| 去重 | 同章節內依劃線文字與筆記去重；不同筆記、不同章節相同文字保留 |
| Markdown 存放 | 使用 macOS App 資料目錄，每本書依穩定 book ID 分資料夾；重複匯出保留舊檔 |
| 設定與查詢 | `init` 重新設定位置，顯示危險操作與確認；`info` 顯示設定、資料庫、匯出與同步狀態位置 |
| 完成流程 | 匯出／寫入後顯示完成畫面；Enter 結束、B 繼續選書，不會再次執行同一操作 |
| Heptabase | 手動預覽與確認後，透過官方 CLI 建立／更新本機 card；相同內容略過，手動修改時停止覆寫 |
| 同步可靠性 | 保存 card 對應、版本與中斷復原狀態，避免重複建卡；雲端同步交由 Heptabase App |

## Release 建置與安裝

建置需要 Rust 1.78+、macOS Command Line Tools 與 SQLite 開發函式庫；macOS 一般已有系統 SQLite。安裝後日常匯出只需要這支執行檔與本機 Kobo 資料庫，不需要 Rust、Node.js、瀏覽器登入、API key 或 AI agent。寫入 Heptabase 另需其 App 與 CLI。

在專案目錄建置最佳化版本，安裝到使用者自己的執行檔目錄：

```sh
cargo build --release --locked
mkdir -p "$HOME/.local/bin"
install -m 755 target/release/kobo-heptabase "$HOME/.local/bin/kobo-heptabase"
kobo-heptabase --version
kobo-heptabase info
```

本專案開發環境的 Cargo cache 位於 `.cargo`，可改用以下指令離線建置：

```sh
CARGO_HOME="$PWD/.cargo" cargo build --release --offline --locked
```

若 `~/.local/bin` 尚未加入 PATH，可在 `~/.zshrc` 加入下列一行，再開啟新的 Terminal；若已經有對應設定，不必重複加入。

```sh
export PATH="$HOME/.local/bin:$PATH"
```

確認安裝後可在任意目錄執行：

```sh
kobo-heptabase
kobo-heptabase info
```

`init` 是需要重新設定儲存位置時才執行的操作，日常使用不需重跑。從任何目錄執行都使用已設定的 App 資料目錄，與目前工作目錄無關；`--output-dir` 可覆蓋當次資料根目錄。

## TUI 使用

- `↑↓` 選擇、`Enter` 選書後選擇匯出 Markdown，或「寫入 Heptabase card（先預覽）」。
- 匯出成功顯示完成畫面與完整檔案位置；`Enter` 結束，`B` 繼續選書，不會再次匯出。
- Heptabase 預覽完成後，按 `Y` 才寫入，`N`／`Esc` 取消；完成後同樣可結束或繼續選書。
- `/` 搜尋書名或作者；`Esc` 清除搜尋或返回；`q` 離開。
- `R` 重讀本機資料，不會操作 Kobo App。
- 預設集中存放於 App 資料目錄，每本書各自一個資料夾；可用 `tui --output-dir DIR` 暫時覆蓋資料根目錄。
- 同名檔案會加流水號，不覆寫既有檔；Unix 檔案權限為 600。
- 書目只列出有可見筆記或 highlights 的書（符合任一條件即可），排除只有閱讀書籤、已刪除或空白記錄的項目。

## 儲存位置與重新設定

預設位置符合 macOS App 資料目錄的慣例：

```text
~/Library/Application Support/kobo-heptabase/
├── config.json
└── data/books/<book-id>/
    ├── highlights.md
    └── highlights--2.md
```

資料夾使用穩定的 Kobo book ID，避免同名書衝突或書名更新造成目錄分散。重複匯出保留舊檔，使用流水號。新目錄權限 700、檔案 600；不會修改自訂根目錄既有權限。

- `info`：顯示設定檔、資料根目錄、書籍目錄、Kobo SQLite 路徑與初始化狀態，不建立任何檔案。
- `init`：建立設定；已設定時將位置重設為預設值。
- `init --data-dir DIR`：重新設定資料根目錄；相對路徑轉為執行當下的絕對路徑。

**危險操作：`init` 會覆寫儲存位置設定，後續匯出改用新位置。** 執行前顯示目前與新位置，需輸入 `INIT` 確認。批次執行須明確加上 `--yes`。既有匯出不會刪除或搬移，也不重設 Kobo／Heptabase；原位置可另行保留。

未執行 `init` 時，仍可使用預設位置。設定透過同目錄暫存檔原子替換；設定損壞時可用有確認步驟的 `init` 重新建立。`KOBO_APP_DIR` 可覆蓋應用程式設定目錄，主要供隔離測試與可攜環境使用。

本機 `.env` 不納入版本控制，公開 repository 不附帶登入資料或 sample env。需要覆蓋預設值時，可自行在專案根目錄建立 `.env`，填入 `KOBO_DATABASE_PATH`；macOS 預設資料庫位置為：

```text
~/Library/Application Support/Kobo/Kobo Desktop Edition/Kobo.sqlite
```

`.env` 路徑值請填絕對路徑，程式不展開 `~`。未設定時依 `$HOME/Library/Application Support/Kobo/Kobo Desktop Edition/Kobo.sqlite` 尋找。環境變數優先於 `.env`；預設先讀工作目錄的 `.env`，否則讀編譯時的專案 `.env`，可用 `KOBO_ENV_FILE` 指定。release 不會將 `.env` 內容打包進執行檔；專案移走或 `.env` 不存在時仍能使用預設資料庫與 App 路徑，自訂環境變數請另行保留。

章節標題使用 Kobo 目錄資料（含章／節），並處理標題與正文分檔；缺少可靠目錄名稱時才保留來源標題。

SQLite 以唯讀 transaction 取得一致快照，包含已提交的 WAL 資料；不修改 Kobo 資料庫、不解密書籍。每次匯出重新讀取快照，Markdown 末尾註記來源、讀取時間與 `unverified-local-snapshot`。讀取時間不代表雲端已同步。請在 Mac 同步完成後才使用工具。

## Heptabase 寫入

需要 Heptabase 桌面 App 已登入、已開啟，並在 Settings → AI Features 啟用 CLI。工具目前支援 CLI 0.8.x 與 App 1.119.0 隨附的 CLI（新版 `--version` 回傳 App 版本），無須 API key 或 AI agent；skill 並非執行依賴。

可在 TUI 手動確認，也可使用一般 CLI：

```sh
kobo-heptabase sync --book-id YOUR_KOBO_BOOK_ID
kobo-heptabase sync --book-id YOUR_KOBO_BOOK_ID --apply
```

不加 `--apply` 僅預覽。每本書對應一張 card；相同內容略過，來源更新時完整替換工具管理的 card 內容。若你手動編輯該 card，工具會偵測版本差異並停止，以免覆寫筆記，請將自己的補充放在其他 card。

寫入前重新讀取並以 `contentMd5` 防止版本衝突，寫入後再讀取核對。內容以 ProseMirror 純文字節點建立，保留章節、引用及筆記，不會把劃線中的 Markdown／Heptabase mention 語法當成指令。CLI 剛建立的初始化 card 可能短暫顯示「Kobo highlights」，成功後會更新為書名。

對應與復原狀態儲存於應用程式設定目錄的 `sync/<book-id>/state.json`，`info` 可查位置。它與 `init --data-dir` 選擇的 Markdown 位置分開，因此重新設定匯出位置不會遺失 card 對應。可用 `HEPTABASE_CLI` 指定執行檔，預設為 PATH 中的 `heptabase`。

建卡結果不明時不會自動重試，以免重複建卡。若程式提示需要復原，先在 Heptabase 找到含 `Kobo highlight sync: <book-id>` 的初始化 card，再執行：

```sh
kobo-heptabase sync --book-id YOUR_KOBO_BOOK_ID \
  --recover-card-id HEPTABASE_CARD_UUID --apply
```

復原會核對 card 是否屬於該書及內容有無修改。同步中斷留下 `sync.lock` 時，先確認沒有其他同步程序，再人工處理鎖檔；不要刪除 `state.json`，以免遺失對應或造成重複建卡。

確認的是**本機 card 寫入**；雲端同步由 Heptabase App 處理，工具不宣稱雲端已同步完成。

## 其他指令與驗證

```sh
cargo test --locked
cargo clippy --all-targets -- -D warnings
cargo run --locked -- --help
cargo run --locked -- import --book-id demo --input tests/fixtures/book.md
cargo run --locked -- import-json --book-id demo-json --title '測試書籍' --input tests/fixtures/annotations.json
cargo run --locked -- tui --snapshot tests/fixtures/tui
```

開發環境的 Cargo cache 放在專案 `.cargo`；可加上 `CARGO_HOME="$PWD/.cargo"`，使用 `--offline --locked` 重用已下載套件。

`--snapshot` 為離線 JSON 測試模式。`import`／`import-json` 在相同資料根目錄下產出獨立 `books/<book-id>/<timestamp>/` bundle，TUI 則直接在該書資料夾輸出 Markdown。格式見 [format.md](docs/format.md)。

先前的 Web `login`／HTTPS 匯出下載保留為實驗介面，不是 TUI 的主要來源；Google 曾阻擋自動化瀏覽器登入，不應以此作為可靠入口。舊下載設定 `KOBO_EXPORT_URL`、`KOBO_MAX_AGE_SECONDS` 只供舊流程使用；`KOBO_OUTPUT_DIR` 已不再決定儲存位置。API 研究見 [查核紀錄](docs/kobo-api-investigation.md)。

本機 SQLite adapter 已加入合成資料測試，包括 WAL 快照、章節排序、去重、筆記、已刪除項目與錯誤路徑；真實使用驗證見 [設計文件](docs/design.md)。

## 公開 repository 的資料範圍

版本控制僅包含程式碼、相依鎖檔、文件及合成測試資料。`target/`、`.env`、登入 session、真實書籍內容、HAR、SQLite、匯出結果、本機同步狀態與開發工具快取均不提交。不要把本機資料目錄設在 repository 的其他未忽略路徑後再提交。

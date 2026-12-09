# Kobo highlights → Heptabase CLI 設計

更新日期：2026-11-03

## 目前狀態

| 功能 | 狀態 |
| --- | --- |
| Mac Kobo SQLite 書目與 highlights 唯讀存取 | 已實作 |
| TUI 選書、搜尋、重新讀取來源 | 已實作；預設使用本機 SQLite |
| 依章節排序、章節內去重、匯出 Markdown | 已實作；預設為 App 資料目錄，依書籍分資料夾 |
| 手機與 Mac App 同步 | 使用者手動操作，TUI 顯示文字提醒 |
| JSON／明確交換格式 Markdown 匯入 | 保留既有功能 |
| Web 登入與雲端 bridge | 實驗介面；Google 登入受阻，已退出 TUI 主流程 |
| Heptabase card 寫入／更新 | 已接上 TUI 預覽與手動確認；官方 CLI 實際建卡、更新與略過驗證通過 |

## 使用流程

1. 在手機 Kobo App 完成同步。
2. 自行開啟 Mac Kobo App，等待手動同步完成。
3. 啟動 CLI 進入 TUI，載入本機書目。
4. 以方向鍵或搜尋選書，選擇匯出 Markdown。
5. 以 `info` 查詢資料位置；檔案位於 `data/books/<book-id>/highlights.md`，或用 `tui --output-dir DIR` 暫時覆蓋資料根目錄。

TUI 持續提醒手機與 Mac App 的同步順序。不實作 App 啟動、同步按鈕操作或自動化權限要求。`R` 只重新讀取資料來源，不代表同步；不會回退至 Web 或舊快取。

## SQLite adapter

預設資料庫為 `$HOME/Library/Application Support/Kobo/Kobo Desktop Edition/Kobo.sqlite`；`.env` 或環境變數 `KOBO_DATABASE_PATH` 可覆蓋。實際 `.env` 已填入本機路徑，不建立 sample env。

採用 `rusqlite` 與系統 SQLite，透過 `SQLITE_OPEN_READ_ONLY`、`PRAGMA query_only=ON` 及唯讀 transaction 讀取資料。SQLite 自行處理已提交的 WAL，避免只複製 `.sqlite` 主檔造成資料遺漏或不一致。busy timeout 為 2 秒，忙碌或 schema 不符時提示重試，不修改 App 資料或觸發同步。

書目取自 `content.ContentType='6'`，並以 `EXISTS` 篩選至少有一筆可見 `highlight` 或 `note` 的書籍，文字或筆記任一非空即符合。排除 Hidden、dogear 閱讀書籤、空白記錄與無 annotations 書籍，不因多筆劃線產生重複書目。`R` 重讀時會重新套用條件，最後一筆 annotation 刪除後該書即不再顯示。這是本機書目清單，不能宣稱與雲端所有可購買或已封存書籍完全一致。

以 `Bookmark.VolumeID` 綁定選書 ID，使用參數化 SQL。匯出時在同一 transaction 重新取得書名及 annotations，避免讀取跨版本資料。依 `Bookmark.ContentID` 對應章節 `content.ContentID`，並驗證章節 `BookID` 為選取書籍；缺少章節時明確拒絕匯出，提醒下載書籍與同步。

排除 `Hidden=true/1` 等非可見記錄與 `dogear` 閱讀書籤，處理 `highlight`／`note`；未知 type 拒絕輸出，不靜默遺漏。使用 `Text` 作為劃線文字、`Annotation` 作為筆記。章節名稱取自 `content.ContentType=899` 的目錄，透過 location（去除 fragment 與 Kobo 目錄 suffix）對應 `ContentType=9` 的內容檔。兩者的 VolumeIndex 是不同序列，不能直接以序號 join；先依檔案位置對應，再依 spine 順序讓只有正文、沒有目錄入口的延續檔沿用所屬章節。Depth 組成章／節標題路徑；同一檔案有多個目錄 anchor 時使用共同上層，不猜測每筆劃線所屬的小節。沒有可靠名稱時保留既有標題。章節依 spine `VolumeIndex`、章內依 `ChapterProgress` 排序；相同進度再依位置欄位與穩定 BookmarkID 排序。重用 JSON parser 的章節分組、字元 escaping 與去重邏輯。

以章節 ContentID 分組，不因章節同名而合併。章節內以 `(正規化文字, 正規化筆記)` 去重；只折疊 Unicode whitespace。保留不同筆記、不同章節的相同文字。同章節不同位置但文字與筆記完全相同的項目會合併，符合目前去重需求。

沒有可匯出 annotations 時回報錯誤，不建立空白 Markdown。資料庫不存在時不建立空資料庫。

## Freshness contract

工具不能強制手機上傳尚未同步的內容。手機與 Mac App 的同步由使用者自行完成；無法僅憑本機讀取時間、資料庫修改時間或 Bookmark.SyncTime 證明雲端資料最新。

TUI 標示「Mac Kobo SQLite 本機快照（未驗證雲端最新狀態）」。匯出 Markdown 末尾包含 HTML comment：來源 `kobo-desktop-sqlite`、`freshness=unverified-local-snapshot`、UTC Unix seconds 讀取時間；JSON 測試快照來源為 `local-json-snapshot`。這些 metadata 不會顯示為正文，也不聲稱已完成跨端驗證。

每次匯出建立新的 transaction；`R` 亦重新建立 transaction。若使用者在 TUI 開啟後完成 App 同步，可以重新讀取最新已提交資料。不要在 App 還同步時依匯出成功推論同步已完成。

## TUI 與輸出

無參數且 stdin/stdout 為 TTY 時啟動 TUI；非互動環境顯示 help。支援方向鍵、Enter、`/` 書名／作者搜尋、Esc、`R` 重讀及 `q` 離開。終端機至少 40 × 18；離開或錯誤時還原 raw mode、游標與 alternate screen。

預設應用程式目錄為 `~/Library/Application Support/kobo-heptabase`，設定儲存於 `config.json`，資料根目錄預設為其中的 `data`。所有匯出依穩定書籍 ID 分目錄：TUI 使用 `books/<book-id>/highlights.md`，重複匯出為 `highlights--2.md` 等；舊匯入／下載 bundle 使用 `books/<book-id>/<timestamp>/`。書名改變不影響目錄識別。檔案使用 `create_new`，不覆寫既有檔或 symlink，新目錄為 700、檔案 600。既有自訂目錄權限不變。

`info` 唯讀顯示設定檔、資料根目錄、書籍目錄、Kobo SQLite 與初始化狀態，不建立目錄。未初始化仍使用預設值。`init [--data-dir DIR]` 建立或重新設定位置；省略目錄明確回到預設，已存設定損壞亦可透過此流程重建。

`init` 先提示「危險操作」與新舊位置，要求輸入 `INIT`；非互動執行需明確 `--yes`，否則拒絕且不寫檔。設定以同目錄暫存檔寫入、sync 後原子替換，不刪除或搬移任何既有匯出，不重設 Kobo／Heptabase。相對目錄轉為絕對路徑。`KOBO_APP_DIR` 允許隔離設定目錄；`--output-dir` 是當次執行覆蓋，不修改持久設定；舊 `KOBO_OUTPUT_DIR` 不再控制位置。

TUI 的 SQLite 模式不需 Node.js、Chrome、Kobo Cookie 或 API key。`--snapshot DIR` 保留為合成 JSON 離線測試入口。

## Heptabase 同步

使用者已決定採用官方 Heptabase CLI 作為同步介面，暫不整合 MCP／OAuth 或 REST API。本機 SQLite → Markdown 匯出與 CLI card 寫入均由使用者在 TUI 手動觸發。

目前 TUI 支援「寫入 Heptabase card（先預覽）」：載入選取書籍的固定快照 → 執行 CLI 預覽 → 使用者按 Y 確認 → 寫入 → 重新讀取核對。N／Esc 取消。工作透過背景執行緒執行，TUI 顯示經過秒數；工作完成前不接受離開快捷鍵，避免讓使用者誤以為已取消實際寫入。每個 CLI 指令有 30 秒 timeout，錯誤會保留待復原狀態。

Markdown 匯出與 Heptabase 工作各有完成畫面，顯示結果、檔案路徑或 card ID；成功時 Enter 結束、B 回書目，失敗時 Enter 回書目。匯出完成後不再停在原選單，避免再次按 Enter 造成重複匯出。

官方 heptabase-cli skill 已更新為 0.8.x，與本機 CLI 0.8.0 相容；已讀官方內容 schema 與 Created by AI 規則。執行中的 Rust 工具只依賴 CLI，無須 agent 或 skill。不直接讀寫 Heptabase 資料庫、App storage 或 internal endpoints。

每本書以穩定 Kobo ID 綁定一張由工具管理的 card。對應儲存於 App 設定目錄 `sync/<book-id>/state.json`，與可重新設定的 Markdown data_dir 分開，避免切換匯出位置後重複建卡。同步狀態含 phase、card ID、上次來源 Markdown、最後 contentMd5 與 card title；不包含 Cookie 或 API key。檔案權限 600、目錄 700，狀態以原子替換保存，每本書有排他鎖。

新建卡先以官方 `note create --content-file` 建立可辨識的初始化內容，保存 card ID，接著使用 `note read`、`note save --content-md5 --content-file` 寫入完整章節資料。這是使用者 highlights 的搬運，建卡使用 `--no-created-by-ai`。`note read` 的實際 content 為序列化 JSON 字串，adapter 先解析；亦接受 JSON object，以利相容。

ProseMirror 僅由工具的明確格式生成：書名、章節 heading、引用 blockquote、筆記與分隔線。來源特殊語法保留為文字，不解析成 card mention、math 或 HTML。更新時保留結構與內容相同的既有 block（含 ID），新 block 由 CLI 分配 ID。內容上限 800 KiB；讀取回應上限 2 MiB。

更新前檢查最後 contentMd5 與 title。若使用者修改 card，停止而非覆寫；相同來源內容跳過。以最新 read 的 MD5 做條件更新，完成後重新讀取並核對內容。採完整 snapshot 替換，涵蓋來源新增、修改與刪除；手寫補充應放在其他 card。

phase 區分 creating／saving／ready。建卡回應不明時不自動重試；可透過 `sync --book-id ID --recover-card-id UUID --apply` 明確綁定，且須核對初始化內容或完整目標內容，已修改的初始化 card 不會被覆寫。寫入後回應不明但再次讀取已與目標相同時，可以修復本機 state 而不重複寫入。遇到損壞狀態、衝突或程序鎖則停止，不刪除 mapping。

可獨立執行 `sync --book-id ID` 預覽，加入 `--apply` 才寫入。支援 `HEPTABASE_CLI` 指定執行檔；預設使用 PATH 的 heptabase，限制已驗證的 CLI 0.8.x 與 App 1.119.0 隨附的 CLI。新版 `--version` 回傳 App 版本；已確認 `note create/read/save` 的參數與回應契約仍相容，保留 MD5 衝突防護與寫入後讀回核對。只確認本機 card，雲端同步交由 Heptabase App，沒有驗證雲端完成訊號。

## 舊流程與研究

`import`／`import-json` 保留獨立 bundle：原始內容、`book.md`、`provenance.txt` 與最後寫入的 `COMPLETE`。自訂 Markdown 格式見 [format.md](format.md)。`download` 的同步與產生匯出時間由使用者聲明，並非 server 驗證。

Web Reader 曾實測 annotations GET 200，使用 Cookie，並將 139 筆 highlights 快照轉成 19 個章節；這不是獨立 CLI 認證成功的證據。Google 阻擋自動化登入後，主要來源改為本機 SQLite。詳細證據保留於 [kobo-api-investigation.md](kobo-api-investigation.md)。

## 驗證與待辦

2026-11-03 套用筆記／highlights 篩選後，本機書目依是否有筆記／highlights 縮減；只查詢資料，沒有修改來源資料。

合成 SQLite 測試涵蓋書目篩選（有劃線或只有筆記納入，無資料、只有書籤、隱藏與空白記錄排除）、章節同名但不同 ID、排序、筆記、章節內去重、Hidden／dogear、缺失章節、未知類型、schema 不符、參數化選書、缺失資料庫不建立檔，以及 WAL 已提交資料與 transaction 快照隔離。

2026-11-03 本機實測：TUI 載入本機書目，搜尋並選取一本書後，成功從 SQLite 匯出多筆 highlights 與章節。該次測試使用當時的 cwd 輸出規格；目前已依使用者修正改為 App 資料目錄，並新增儲存位置與重新設定的整合測試。終端機正常還原並退出。

另外以隔離的 `KOBO_APP_DIR` 完成實際 PTY 測試：`init --yes` → `info` → TUI 選取合成書目 → 連續匯出兩次 → 正常離開；確認只在 `data/books/sample-book/` 建立 `highlights.md`、`highlights--2.md`，呼叫端 cwd 沒有新增 Markdown。此測試沒有重設這台 Mac 的正式 App 設定。

共 45 個預設 Rust 測試通過（18 library、2 TUI、10 CLI、7 Heptabase mock、7 SQLite、1 storage），另有 1 個預設 ignored 的真實 CLI 測試已單獨執行，建卡、更新、重跑略過均成功，測試 card 已移至垃圾桶。Heptabase mock 涵蓋手動修改保護、建卡與寫入結果不明復原、損壞 mapping、鎖定、block ID 保留與來源語法純文字化。Clippy `--all-targets -- -D warnings` 通過。合成與本機快照驗證不能代替手機新增一筆 highlight 的端到端同步驗證。

TUI PTY 驗證腳本為 `tests/support/tui_smoke.py`，使用隔離的 mock CLI，涵蓋完成畫面、Enter 結束不重複匯出、B 回書目、預覽取消、Y 寫入及相同內容略過。真實 CLI 測試只使用明確命名的測試 card，沒有改動使用者既有 card。

待辦：手機新增劃線的跨端人工驗收，以及使用者實際書籍的 Kobo → Markdown → Heptabase 操作驗收。

章節名稱修正回歸測試涵蓋：目錄與 spine 序號不同、標題與正文分檔、帶 fragment 的小節、多個 anchor 共用一檔時取共同上層；不修改原始 SQLite。

2026-11-03 已對一本書的既有工具管理 card 執行預覽與更新，重新讀取確認 14 個章／節群組改用目錄名稱，且所有非 heading blocks（包含劃線、筆記及既有 block ID）與更新前完全相同；沒有建立重複 card。既有 Markdown 快照不覆寫，之後重新匯出會使用修正後的標題。

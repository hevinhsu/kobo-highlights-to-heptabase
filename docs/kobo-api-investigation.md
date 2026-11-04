# Kobo 雲端 annotations API 查核

查核日期：2026-11-03。這份文件保留早期雲端 API 研究；目前主要來源已改為 Mac SQLite，詳見 design.md。

## 結論與證據等級

**已在登入後的 Kobo Web Reader 確認 annotations GET 成功，並取得真實 JSON。** Rust 已能匯入 JSON 並輸出章節 Markdown；尚未完成脫離瀏覽器的登入 session 重播與自動更新。

| 項目 | 結果 | 證據等級 |
| --- | --- | --- |
| `readingservices.kobo.com` 可連線 | 成功 | 本機直接 HTTPS 實測 |
| annotations 路徑未帶憑證的回應 | HTTP 401、`WWW-Authenticate: Bearer` | 本機直接 HTTPS 實測 |
| 該路徑是否允許讀取實際帳號書籍 | 登入後已成功，HTTP 200／304 | 在 Web Reader Network 面板直接觀察 |
| Website cookie 認證 | 成功請求帶 Cookie、未帶 Authorization | 尚未把相同 Cookie 在獨立程式重播，不能宣稱最小必要 cookie 組合已驗證 |
| Bearer token 如何取得與更新 | 有公開原始碼研究線索，尚未實測 | Calibre-Web 認證註記 |
| annotation 章節與文字欄位 | 已驗證真實 response；包含 chapterIndex | 139 筆 highlights、19 個 chapterFilename |
| 筆記欄位 | parser 有合成資料測試，真實樣本未含 note | 不宣稱已驗證手機筆記案例 |
| pagination、刪除語意與 ETag | 已看到 304 與 nextPageOffsetToken=null；多頁與刪除未驗證 | 不推測 offset 參數名稱或刪除契約 |

## 登入後的實測結果

在使用者完成 Chrome 登入後，開啟一本文字書籍的 Web Reader（v1.11.2-1）。Network 面板實際觀察到：

```http
GET https://readingservices.kobo.com/api/v3/content/<book-id>/annotations
Cookie: [未保存於文件]

HTTP 200 OK
```

成功 request 沒有 `Authorization` header。因此，未登入的 Bearer challenge 不代表所有讀取情境都必須使用裝置 Bearer token；網站已有使用 Cookie session 的讀取流程。最小必要 Cookie、到期與更新方式，以及本機 CLI 重播仍待驗證。

初次 reload 得到 304，DevTools 顯示瀏覽器保存的 JSON response；接著暫時停用 DevTools cache 後，觀察到 annotations 的 HTTP 200。保存至本機的 sanitized HAR 是較早的 304 capture，裡面的 JSON 來自瀏覽器快取，不把它標示成 200 原始 response 或 freshness 證明。

該 snapshot 有 139 筆 `highlight`、19 個不同 `chapterFilename`，`nextPageOffsetToken` 為 null，沒有 note 樣本。Rust `import-json` 已實際將 139 筆資料轉成 19 個章節的 Markdown，去重 0 筆。來源保留於已忽略的 `state/inspection/`，產物位於已忽略的 `exports/<book-id>/`；沒有把原始書籍內容、cookie 或 DRM 資料加入程式 fixture。

實際資料還出現 `chapterProgress=1.015152`，因此 parser 只要求它是非負有限數值，不強制限制在 0–1，也不 clamp 原值。排序採 server `chapterIndex`，章節內依 progress 與原始輸入順序；缺少 progress 的項目排在已有 progress 的項目後面。這是目前已驗證資料的排序策略，尚未宣稱能完全比較所有 CFI 位置。

Web Reader 開啟期間也會自行 POST `Bookmark/...` 更新閱讀狀態；這次沒有新增或修改 highlights。正式只讀 CLI 應只 GET annotations，避免引入 Web Reader 的自動閱讀狀態寫入。

## 直接 HTTPS 實測

時間：2026-11-03 13:40 左右（Asia/Taipei）。使用全零 UUID，不帶 cookie、Authorization 或其他帳號憑證；未指定 `--location`，避免將認證 redirect 當成成功。

```http
GET https://readingservices.kobo.com/api/v3/content/00000000-0000-0000-0000-000000000000/annotations

HTTP/2 401
WWW-Authenticate: Bearer
Content-Length: 0
Location: https://readingservices.kobo.com/Account/Login?ReturnUrl=...
```

以上僅保存必要資訊，不保存 `Set-Cookie`。這次請求沒有讀取任何真實書籍資料。初次 sandbox 內 DNS 解析失敗，經允許的外部網路執行後得到上述 401，因此不能把 sandbox DNS 錯誤解讀成服務不存在。

## 認證線索

[Calibre-Web kobo_auth.py](https://github.com/janeczku/calibre-web/blob/master/cps/kobo_auth.py) 的研究註記區分一般 Store API 與 AnnotationService：前者常使用 `x-kobo-userkey`，後者使用 Bearer；註記描述透過 `/v1/auth/device` 交換認證。這是裝置協定研究，不能直接套用為目前網站登入契約，也不代表僅使用網站 cookie 就能取得 token。

目前不會以猜測參數呼叫登入／device registration，也不會從 Mac App 資料庫抽取憑證。優先在使用者登入的 Web Reader 觀察實際資料讀取請求，確認帳號、書籍與 server response。

## 已知資料模型線索

[Calibre-Web Automated readingservices.py](https://github.com/crocodilestick/Calibre-Web-Automated/blob/main/cps/readingservices.py) 描述以下欄位：

| 欄位 | 預期用途 |
| --- | --- |
| `id` | annotation 穩定識別碼 |
| `highlightedText` | 劃線文字 |
| `noteText` | 筆記 |
| `type` | annotation 類型 |
| `clientLastModifiedUtc` | client 修改時間；不代表雲端最後同步時間 |
| `location.span.chapterFilename` | 區分章節，避免只依重複的章節名稱合併 |
| `location.span.chapterTitle` | Markdown 章節標題 |
| `location.span.chapterProgress` | 章節內順序線索 |
| `location.span.startPath`、`startChar`、`endPath`、`endChar` | annotation 位置 |

此專案也會轉送 Authorization 至 Kobo，且在 proxy 時移除自身網站的 Cookie。這只說明其 proxy 行為，不能用來證明 Kobo 網站 cookie 無效。

[kobo-highlights-sync server.py](https://github.com/jstriblet/kobo-highlights-sync/blob/main/server.py) 的模擬服務使用 `annotations` 與 `nextPageOffsetToken` 回應，亦實作 ETag／304。正式 adapter 必須依 Kobo 實際 response 驗證，不可假設沒有分頁，或把該自架服務的無認證行為套到 Kobo 雲端。

## 登入後的查核順序

使用者已完成 Chrome 登入，並完成上述 Web Reader 查核。後續不應在對話或設計文件提供密碼、Bearer token、完整 HAR、Cookie 或 Copy as cURL。

1. 手機先完成同步；選擇包含已知新劃線的書籍。
2. 登入後開啟指定書籍的 Web Reader annotations 清單，觀察 Network 的實際 endpoint、method、認證 header 類型與狀態碼；不修改劃線。
3. 確認 response 中有對應的已知劃線、annotation ID 與章節資訊，並區分 Content ID、Entitlement ID、Product ID。
4. 確認分頁參數與終止條件、ETag／304、是否包含刪除項目，以及登入過期時的回應。
5. 在受控本機程序重播同一個 GET，確認能在 Rust HTTP client 或 curl 呼叫成功；只將必要憑證保存於已忽略的本機設定，避免日誌輸出。
6. 建立去識別化的真實 response fixture 後，才加入 JSON adapter、分頁取得與章節排序。

若 Web Reader 無法讀取，可查網站 Generate File 的實際請求與完成狀態，建立 export adapter 作備案。Kobo 官方已確認 Web Reader 能看到 iOS／Android App 的 highlights，故有必要優先查核此路徑：[Kobo Winter 2025 update](https://www.kobo.com/blog/whats-new-with-kobo-winter-2025-update)。

## 實作驗收條件

- 指定書籍的雲端 annotations JSON 可在本機程式取得，含最新的已知手機劃線。
- 不將 200 登入 HTML、401、403、304 或未取完的分頁視為完整 snapshot。
- 不將 `clientLastModifiedUtc`、HTTP Date 或下載時間當成所有 client 的同步完成證據。
- 保留原始 annotation ID 與 chapterFilename；同章節內去重仍保留不同筆記。
- credentials 不出現在 CLI argv、stdout、錯誤訊息或 tracked 檔案中。
- 能以過期憑證、分頁、缺少章節、修改及刪除案例驗證錯誤處理。

目前已完成未登入／登入後瀏覽器查核、真實 JSON snapshot 匯入與 Markdown 輸出；尚未完成獨立 CLI 網路讀取、session 到期更新、多頁、刪除及手機新增劃線的驗收。

//! Official CLI adapter. No HTTP endpoints or app storage access.
use crate::{storage::private_dir, workflow::valid_id, Book};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub struct Client {
    pub program: PathBuf,
}
#[derive(Debug)]
pub struct Outcome {
    pub message: String,
    pub card_id: Option<String>,
    pub needs_write: bool,
}
struct Lock(PathBuf);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn write_private(path: &Path, bytes: &[u8], exclusive: bool) -> Result<(), String> {
    let mut options = fs::OpenOptions::new();
    options.write(true);
    if exclusive {
        options.create_new(true);
    } else {
        options.create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|e| format!("無法寫入同步狀態：{e}"))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())
}
fn save_state(dir: &Path, state: &Value) -> Result<(), String> {
    let temp = dir.join("state.next.json");
    write_private(
        &temp,
        &serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?,
        false,
    )?;
    fs::rename(&temp, dir.join("state.json")).map_err(|e| e.to_string())
}
fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
fn supported_version(version: &str) -> bool {
    let version = version.trim();
    version == "1.119.0"
        || version
            .strip_prefix("0.8.")
            .is_some_and(|patch| !patch.is_empty() && patch.bytes().all(|c| c.is_ascii_digit()))
}
fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Heptabase 回應缺少 {key}"))
}
fn decode(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            } else {
                out.push(c);
            }
        } else {
            out.push(c);
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
fn inline(s: &str) -> Vec<Value> {
    let mut content = vec![];
    for (i, line) in s.lines().enumerate() {
        if i > 0 {
            content.push(json!({"type":"hard_break"}));
        }
        if !line.is_empty() {
            content.push(json!({"type":"text","text":decode(line)}));
        }
    }
    content
}
fn heading(s: &str, level: u8) -> Value {
    json!({"type":"heading","attrs":{"level":level},"content":inline(s)})
}
/// Build literal text nodes from our generated exchange format. Source text
/// containing $, {{card ...}}, HTML or Markdown cannot become active embeds.
pub fn document(book: &Book) -> Result<Value, String> {
    let mut blocks = vec![heading(&book.title, 1)];
    for chapter in &book.chapters {
        blocks.push(heading(&chapter.title, 2));
        for (index, annotation) in chapter.annotations.iter().enumerate() {
            if index > 0 {
                blocks.push(json!({"type":"horizontal_rule"}));
            }
            for segment in annotation.split("\n\n") {
                if segment == "筆記：" {
                    blocks.push(json!({"type":"paragraph","content":inline(segment)}));
                } else {
                    let quote = segment
                        .lines()
                        .map(|line| {
                            line.strip_prefix("> ")
                                .ok_or("同步僅支援工具產生的劃線格式")
                        })
                        .collect::<Result<Vec<_>, _>>()?
                        .join("\n");
                    blocks.push(json!({"type":"blockquote","content":[{"type":"paragraph","content":inline(&quote)}]}));
                }
            }
        }
    }
    Ok(json!({"type":"doc","content":blocks}))
}
// Ignore generated IDs and default attributes when checking content round trips.
// Preserve marks and actual text; human formatting changes are also detected by MD5.
pub fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, value) in map {
                if key == "attrs" {
                    if let Some(level) = value.get("level") {
                        out.insert(key.clone(), json!({"level":level}));
                    }
                } else if key == "content" || key == "marks" {
                    if value.as_array().is_some_and(|a| !a.is_empty()) {
                        out.insert(key.clone(), canonical(value));
                    }
                } else {
                    out.insert(key.clone(), canonical(value));
                }
            }
            Value::Object(out)
        }
        _ => value.clone(),
    }
}
fn preserve_blocks(desired: &Value, current: &Value) -> Value {
    let mut result = desired.clone();
    let mut old = current["content"].as_array().cloned().unwrap_or_default();
    if let Some(nodes) = result["content"].as_array_mut() {
        for node in nodes {
            if let Some(i) = old.iter().position(|old| canonical(old) == canonical(node)) {
                *node = old.remove(i);
            }
        }
    }
    result
}
impl Client {
    fn command(&self, args: &[&str], dir: &Path) -> Result<Value, String> {
        let output = dir.join("cli-output.json");
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&output).map_err(|e| e.to_string())?;
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(file))
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "無法執行 heptabase；請先從 App 安裝 CLI".to_string())?;
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() < Duration::from_secs(30) => {
                    std::thread::sleep(Duration::from_millis(30))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(&output);
                    return Err(
                        "Heptabase CLI 逾時或中斷；寫入結果可能不明，請重新預覽以確認狀態".into(),
                    );
                }
            }
        };
        let result = (|| {
            if fs::metadata(&output).map_err(|e| e.to_string())?.len() > 2 * 1024 * 1024 {
                return Err("Heptabase 回應超過大小上限".into());
            }
            let raw = fs::read(&output).map_err(|e| e.to_string())?;
            if args == ["--version"] {
                let version = String::from_utf8_lossy(&raw);
                if !status.success() || !supported_version(&version) {
                    return Err(
                        "目前僅驗證 Heptabase CLI 0.8.x 與 App 1.119.0；請確認 CLI 版本".into(),
                    );
                }
                return Ok(Value::Null);
            }
            let value: Value = serde_json::from_slice(&raw)
                .map_err(|_| "Heptabase CLI 未回傳有效 JSON".to_string())?;
            if !status.success()
                || value.get("error").is_some()
                || value["status"] == "failed"
                || value.get("failureReasonCode").is_some()
            {
                return Err("Heptabase CLI 操作失敗；請確認 App 已開啟並啟用 CLI，或是否有內容版本衝突。寫入結果請以再次預覽確認".into());
            }
            Ok(value)
        })();
        let _ = fs::remove_file(output);
        result
    }
    fn read(&self, id: &str, dir: &Path) -> Result<Value, String> {
        if !uuid(id) {
            return Err("無效的 Heptabase card ID".into());
        }
        let mut value = self.command(&["note", "read", id], dir)?;
        if let Some(serialized) = value["content"].as_str() {
            value["content"] = serde_json::from_str(serialized)
                .map_err(|_| "Heptabase note content 不是有效 JSON".to_string())?;
        }
        if value["id"] != id || value["content"]["type"] != "doc" {
            return Err("Heptabase note 回應格式不符".into());
        }
        string(&value, "contentMd5")?;
        Ok(value)
    }
    pub fn sync(
        &self,
        app: &Path,
        id: &str,
        book: &Book,
        apply: bool,
        recover: Option<&str>,
    ) -> Result<Outcome, String> {
        if !valid_id(id) {
            return Err("無效的 Kobo book ID".into());
        }
        if recover.is_some() && !apply {
            return Err("復原綁定需要 --apply".into());
        }
        let target = document(book)?;
        let source = book.markdown(); // Excludes fetch time/provenance to allow no-op syncs.
        if serde_json::to_vec(&target)
            .map_err(|e| e.to_string())?
            .len()
            > 800 * 1024
        {
            return Err("內容超過同步大小上限（800 KiB），請先分章匯出".into());
        }
        let dir = app.join("sync").join(id);
        private_dir(&dir)?;
        let lock = dir.join("sync.lock");
        write_private(&lock, std::process::id().to_string().as_bytes(), true).map_err(|_| {
            "此書已有同步鎖定；確認沒有同步程序後，請檢查 info 顯示的 sync/<book-id>/sync.lock"
                .to_string()
        })?;
        let _lock = Lock(lock);
        self.command(&["--version"], &dir)?;
        let state_exists = dir.join("state.json").exists();
        let mut state = match fs::read(dir.join("state.json")) {
            Ok(raw) => serde_json::from_slice::<Value>(&raw)
                .map_err(|_| "同步狀態損壞，請先保留狀態檔並檢查；不會重新建卡".to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
            Err(e) => return Err(e.to_string()),
        };
        if !state.is_null()
            && (state["version"] != 1
                || state["book_id"] != id
                || !["ready", "creating", "saving"]
                    .contains(&state["phase"].as_str().unwrap_or("")))
        {
            return Err("同步狀態不相容；不會重新建卡".into());
        }
        if state_exists
            && (state.is_null()
                || !state["source"].is_string()
                || state["target"].is_null() && state["phase"] != "ready"
                || state["phase"] == "ready"
                    && (!state["card_id"].as_str().is_some_and(uuid)
                        || !state["md5"].is_string()
                        || !state["title"].is_string())
                || state["phase"] == "saving"
                    && (!state["card_id"].as_str().is_some_and(uuid)
                        || !state["baseline"].is_string()))
        {
            return Err("同步狀態欄位不完整；不會重新建卡，請保留狀態檔並檢查".into());
        }
        let marker = format!("Kobo highlight sync: {id}");
        let placeholder_doc = json!({"type":"doc","content":[heading("Kobo highlights",1),{"type":"paragraph","content":inline(&marker)}]});
        if let Some(card) = recover {
            if state["phase"] != "creating" || state["card_id"].is_string() {
                return Err("只有建卡結果不明時才能指定 --recover-card-id".into());
            }
            let remote = self.read(card, &dir)?;
            let marker_found = canonical(&remote["content"]) == canonical(&placeholder_doc);
            if !marker_found && canonical(&remote["content"]) != canonical(&state["target"]) {
                return Err("指定 card 與待復原書籍不符；不會綁定或覆寫".into());
            }
            state["card_id"] = card.into();
            state["baseline"] = remote["contentMd5"].clone();
            state["baseline_title"] = remote["title"].clone();
            state["phase"] = "saving".into();
            save_state(&dir, &state)?;
        }
        if state["phase"] == "creating" && !state["card_id"].is_string() {
            return Err("前次建卡結果不明，已停止自動重試以免重複建卡。請在 Heptabase 找到含書籍 ID 的初始化卡片，再使用 sync --book-id ID --recover-card-id CARD_ID --apply".into());
        }
        let mut remote = None;
        if let Some(card) = state["card_id"].as_str().map(str::to_owned) {
            let current = self.read(&card, &dir)?;
            if state["phase"] == "creating" {
                if canonical(&current["content"]) == canonical(&state["target"]) {
                    if apply {
                        state = ready(id, &card, string(&state, "source")?, &current);
                        save_state(&dir, &state)?;
                    } else {
                        return Ok(Outcome {
                            message: "先前建卡寫入已完成；確認後可修復本機紀錄。".into(),
                            card_id: Some(card),
                            needs_write: true,
                        });
                    }
                } else if canonical(&current["content"]) != canonical(&placeholder_doc) {
                    return Err("初始化 card 已被修改，停止同步以免覆寫".into());
                }
            }
            if state["phase"] == "saving" {
                if canonical(&current["content"]) == canonical(&state["target"]) {
                    if apply {
                        state = ready(id, &card, string(&state, "source")?, &current);
                        save_state(&dir, &state)?;
                    } else {
                        return Ok(Outcome {
                            message: "前次寫入已完成；執行同步可修復本機紀錄，不需重新寫入 card。"
                                .into(),
                            card_id: Some(card),
                            needs_write: true,
                        });
                    }
                } else if state["baseline"] != current["contentMd5"]
                    || state["source"] != source
                    || state["baseline_title"] != current["title"]
                {
                    return Err(
                        "前次同步未完成且內容已改變；請保留同步狀態並人工確認，不會覆寫或新建卡片"
                            .into(),
                    );
                }
            }
            if state["phase"] == "ready"
                && (state["md5"] != current["contentMd5"] || state["title"] != current["title"])
            {
                return Err("Heptabase card 已被手動修改，停止同步以免覆寫筆記".into());
            }
            if state["phase"] == "ready" && state["source"] == source {
                return Ok(Outcome {
                    message: "內容相同，已略過 Heptabase 寫入。".into(),
                    card_id: Some(card),
                    needs_write: false,
                });
            }
            remote = Some(current);
        }
        if remote.is_none() {
            self.command(&["card", "list", "--limit", "1"], &dir)?;
        }
        if !apply {
            return Ok(Outcome {
                message: if remote.is_some() {
                    "預覽：將完整更新既有 card 的工具管理內容。"
                } else {
                    "預覽：將建立新的 Kobo highlights card。"
                }
                .into(),
                card_id: state["card_id"].as_str().map(str::to_owned),
                needs_write: true,
            });
        }
        if remote.is_none() {
            state = json!({"version":1,"book_id":id,"phase":"creating","card_id":null,"source":source,"target":target});
            save_state(&dir, &state)?;
            let placeholder = dir.join("request.md");
            write_private(
                &placeholder,
                format!("# Kobo highlights\n\n{marker}\n").as_bytes(),
                false,
            )?;
            let created = self.command(
                &[
                    "note",
                    "create",
                    "--no-created-by-ai",
                    "--content-file",
                    placeholder.to_str().ok_or("路徑不是 UTF-8")?,
                ],
                &dir,
            );
            let _ = fs::remove_file(placeholder);
            let created = created?;
            let card = string(&created, "id")?;
            if !uuid(card) {
                return Err("建卡回應缺少有效 UUID，請復原同步狀態".into());
            }
            state["card_id"] = card.into();
            save_state(&dir, &state)?;
            let current = self.read(card, &dir)?;
            if canonical(&current["content"]) != canonical(&placeholder_doc) {
                return Err("初始化 card 內容不符，保留 pending 狀態；不會覆寫".into());
            }
            remote = Some(current);
        }
        let remote = remote.unwrap();
        let card = string(&remote, "id")?;
        let desired = preserve_blocks(&target, &remote["content"]);
        state = json!({"version":1,"book_id":id,"phase":"saving","card_id":card,"source":source,"target":target,"baseline":remote["contentMd5"],"baseline_title":remote["title"]});
        save_state(&dir, &state)?;
        let request = dir.join("request.json");
        write_private(
            &request,
            &serde_json::to_vec(&desired).map_err(|e| e.to_string())?,
            false,
        )?;
        let saved = self.command(
            &[
                "note",
                "save",
                card,
                "--content-md5",
                string(&remote, "contentMd5")?,
                "--content-file",
                request.to_str().ok_or("路徑不是 UTF-8")?,
            ],
            &dir,
        );
        let _ = fs::remove_file(request);
        saved?;
        let verified = self.read(card, &dir)?;
        if canonical(&verified["content"]) != canonical(&target) {
            return Err("寫入後內容核對不符；保留 pending 狀態，請人工檢查 card".into());
        }
        save_state(&dir, &ready(id, card, &source, &verified))?;
        Ok(Outcome {
            message: "已同步至 Heptabase，並重新讀取核對內容。".into(),
            card_id: Some(card.into()),
            needs_write: false,
        })
    }
}
fn ready(id: &str, card: &str, source: &str, remote: &Value) -> Value {
    json!({"version":1,"book_id":id,"phase":"ready","card_id":card,"source":source,"md5":remote["contentMd5"],"title":remote["title"]})
}

use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct CatalogBook {
    pub id: String,
    pub title: String,
    pub author: String,
    pub readable: bool,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub fn catalog(value: &Value) -> Result<Vec<CatalogBook>, String> {
    if value.get("complete").and_then(Value::as_bool) != Some(true) {
        return Err("書目清單尚未完整取得，請重新整理".into());
    }
    let rows = value
        .get("books")
        .and_then(Value::as_array)
        .ok_or("缺少書目清單")?;
    let mut seen = HashSet::new();
    rows.iter()
        .map(|b| {
            let id = b["id"]
                .as_str()
                .filter(|s| valid_id(s))
                .ok_or("書籍 ID 格式不正確")?;
            if !seen.insert(id) {
                return Err("書目有重複 ID，請重新整理".into());
            }
            let title = b["title"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("書籍缺少書名")?;
            let author = b["author"].as_str().unwrap_or("");
            let readable = b["readable"].as_bool().ok_or("書籍缺少可讀狀態")?;
            Ok(CatalogBook {
                id: id.into(),
                title: title.into(),
                author: author.into(),
                readable,
            })
        })
        .collect()
}

pub fn filtered(books: &[CatalogBook], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    books
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            format!("{} {}", b.title, b.author)
                .to_lowercase()
                .contains(&query)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Remote metadata is displayed as plain terminal text, never as escape sequences.
pub fn display_text(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub fn filename(book: &CatalogBook) -> String {
    let mut title = String::new();
    for c in book.title.trim().chars() {
        let c = if c.is_control() || "/\\:*?\"<>|".contains(c) {
            '_'
        } else {
            c
        };
        if title.len() + c.len_utf8() > 100 {
            break;
        }
        title.push(c);
    }
    let title = title.trim_matches([' ', '.']);
    format!(
        "{}--{}.md",
        if title.is_empty() { "book" } else { title },
        book.id
    )
}

/// One directory per stable Kobo book ID. Never overwrite existing snapshots.
pub fn export_markdown(dir: &Path, book: &CatalogBook, markdown: &str) -> Result<PathBuf, String> {
    if !valid_id(&book.id) {
        return Err("書籍 ID 格式不正確".into());
    }
    let dir = dir.join("books").join(&book.id);
    crate::storage::private_dir(&dir)?;
    let name = "highlights.md".to_string();
    for suffix in 0..10000 {
        let name = if suffix == 0 {
            name.clone()
        } else {
            format!("{}--{}.md", name.trim_end_matches(".md"), suffix + 1)
        };
        let path = dir.join(name);
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                if let Err(e) = file
                    .write_all(markdown.as_bytes())
                    .and_then(|_| file.sync_all())
                {
                    let _ = fs::remove_file(&path);
                    return Err(format!("無法儲存 Markdown：{e}"));
                }
                return fs::canonicalize(&path).map_err(|e| e.to_string());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("無法建立 Markdown：{e}")),
        }
    }
    Err("同名匯出檔案過多，請選擇另一個目錄".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn book() -> CatalogBook {
        CatalogBook {
            id: "abc-123".into(),
            title: "../書名/第一集".into(),
            author: "Alice".into(),
            readable: true,
        }
    }
    #[test]
    fn filename_cannot_escape_directory() {
        assert!(!filename(&book()).contains('/'));
        assert!(!filename(&book()).starts_with('.'));
    }
    #[test]
    fn searches_author_and_title() {
        let b = vec![book()];
        assert_eq!(filtered(&b, "ALICE"), vec![0]);
        assert_eq!(filtered(&b, "書名"), vec![0]);
        assert!(filtered(&b, "missing").is_empty());
    }
    #[test]
    fn rejects_partial_catalog() {
        assert!(catalog(&serde_json::json!({"books":[],"complete":false})).is_err());
    }
    #[test]
    fn strips_terminal_controls() {
        assert!(!display_text("書名\u{1b}[2J\n").contains('\u{1b}'));
    }
}

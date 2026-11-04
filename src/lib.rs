use std::collections::HashSet;

mod kobo_json;
pub use kobo_json::parse_annotations_json;
pub mod kobo_sqlite;
pub mod workflow;

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub title: String,
    pub annotations: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Book {
    pub title: String,
    pub chapters: Vec<Chapter>,
    pub duplicates: usize,
}

fn normalized(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Explicit interchange format: # book, ## chapter, > quote, optional note,
/// and --- between annotations. Unknown structures fail instead of losing data.
pub fn parse_markdown(input: &str) -> Result<Book, String> {
    let input = input.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut book = Book {
        title: String::new(),
        chapters: vec![],
        duplicates: 0,
    };
    let mut current: Option<usize> = None;
    let mut block: Vec<String> = vec![];
    for line in input.lines().chain(std::iter::once("---")) {
        if line.starts_with("# ") || line.starts_with("## ") || line.trim() == "---" {
            if !block.is_empty() {
                let index = current.ok_or("劃線缺少 ## 章節標題")?;
                let value = block.join("\n").trim().to_string();
                if !value.starts_with("> ") {
                    return Err(
                        "每筆 annotation 必須以 > 劃線開始；未確認格式的資料不會自動轉換".into(),
                    );
                }
                if value
                    .lines()
                    .any(|l| l.starts_with('#') || l.starts_with("```"))
                {
                    return Err("annotation 內含未支援的 Markdown 結構".into());
                }
                book.chapters[index].annotations.push(value);
                block.clear();
            }
            if let Some(title) = line.strip_prefix("# ") {
                if !book.title.is_empty() || current.is_some() || title.trim().is_empty() {
                    return Err("只允許一個非空的 # 書名，且須位於章節之前".into());
                }
                book.title = title.trim().to_string();
            } else if let Some(title) = line.strip_prefix("## ") {
                if book.title.is_empty() || title.trim().is_empty() {
                    return Err("章節前須有 # 書名，章節名稱不得為空".into());
                }
                // Do not merge chapters by display title: repeated titles may be distinct chapters.
                book.chapters.push(Chapter {
                    title: title.trim().into(),
                    annotations: vec![],
                });
                current = Some(book.chapters.len() - 1);
            }
        } else if !line.trim().is_empty() || !block.is_empty() {
            block.push(line.to_string());
        }
    }
    if book.title.is_empty() || book.chapters.is_empty() {
        return Err("預期 # 書名、## 章節與 > 劃線。請先依 docs/format.md 確認格式".into());
    }
    let mut count = 0;
    for chapter in &mut book.chapters {
        let mut seen = HashSet::new();
        chapter.annotations.retain(|a| {
            // Compare quote and note separately; whitespace in either can differ across clients.
            let key = a
                .lines()
                .fold((String::new(), String::new()), |mut acc, l| {
                    if let Some(q) = l.strip_prefix('>') {
                        acc.0.push_str(q);
                        acc.0.push(' ');
                    } else {
                        acc.1.push_str(l);
                        acc.1.push(' ');
                    }
                    acc
                });
            let unique = seen.insert((normalized(&key.0), normalized(&key.1)));
            if !unique {
                book.duplicates += 1;
            }
            unique
        });
        count += chapter.annotations.len();
    }
    if count == 0 {
        return Err("沒有 annotation；拒絕產生空白匯出".into());
    }
    Ok(book)
}

impl Book {
    pub fn markdown(&self) -> String {
        let mut output = format!("# {}\n", self.title);
        for chapter in &self.chapters {
            output.push_str(&format!("\n## {}\n\n", chapter.title));
            output.push_str(&chapter.annotations.join("\n\n---\n\n"));
            output.push('\n');
        }
        output
    }
}

pub fn validate_freshness(
    now: u64,
    synced: u64,
    generated: u64,
    max_age: u64,
) -> Result<(), String> {
    if synced > generated || generated > now {
        return Err("時間順序須為裝置同步 <= 產生匯出 <= 現在".into());
    }
    if now.saturating_sub(synced) > max_age {
        return Err("來源同步時間已超過 freshness 上限；請重新同步並產生匯出".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chapter_scoped_dedup_preserves_notes_and_order() {
        let b = parse_markdown("# 書\n## 一\n> A  B\n\n筆記\n---\n> A B\n\n筆記\n---\n> A B\n\n其他筆記\n## 二\n> A B\n").unwrap();
        assert_eq!(b.duplicates, 1);
        assert_eq!(b.chapters[0].annotations.len(), 2);
        assert_eq!(b.chapters[1].annotations.len(), 1);
        assert!(b.markdown().contains("其他筆記"));
    }
    #[test]
    fn repeated_chapter_titles_are_not_merged() {
        let b = parse_markdown("# 書\n## 同名\n> A\n## 同名\n> A").unwrap();
        assert_eq!(b.chapters.len(), 2);
        assert_eq!(b.duplicates, 0);
    }
    #[test]
    fn round_trip_is_stable() {
        let b = parse_markdown(include_str!("../tests/fixtures/book.md")).unwrap();
        assert_eq!(
            b.markdown(),
            parse_markdown(&b.markdown()).unwrap().markdown()
        );
    }
    #[test]
    fn rejects_unknown_or_empty_formats() {
        for input in [
            "",
            "# 書",
            "# 書\n## 章",
            "# 書\n## 章\n無法識別的資料",
            "# 書\n> A",
            "# 書\n## 章\n> A\n# 第二本",
        ] {
            assert!(parse_markdown(input).is_err(), "{input}");
        }
    }
    #[test]
    fn handles_bom_and_crlf() {
        let b = parse_markdown("\u{feff}# 書\r\n## 一\r\n> 文字\r\n").unwrap();
        assert_eq!(b.title, "書");
    }
    #[test]
    fn freshness_checks_source_not_download_time() {
        assert!(validate_freshness(1000, 950, 960, 100).is_ok());
        assert!(validate_freshness(1000, 800, 999, 100).is_err());
        assert!(validate_freshness(1000, 990, 980, 100).is_err());
        assert!(validate_freshness(1000, 1001, 1002, 100).is_err());
    }
}

pub mod storage;

pub mod heptabase;

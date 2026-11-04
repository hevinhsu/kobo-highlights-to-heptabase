use crate::{parse_annotations_json, workflow::CatalogBook, Book};
use rusqlite::{Connection, OpenFlags};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    time::Duration,
};

/// Read-only transaction: SQLite includes committed WAL pages and provides a
/// consistent snapshot even while Kobo is running. Never copy the DB file alone.
pub struct Desktop {
    connection: Connection,
}

pub fn database_path(settings: &HashMap<String, String>) -> Result<PathBuf, String> {
    if let Some(path) = settings.get("KOBO_DATABASE_PATH").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME").ok_or("無法取得 HOME，請設定 KOBO_DATABASE_PATH")?;
    Ok(PathBuf::from(home)
        .join("Library/Application Support/Kobo/Kobo Desktop Edition/Kobo.sqlite"))
}

impl Desktop {
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| {
                format!(
                    "無法唯讀開啟 Kobo SQLite：{e}；請確認 App 已登入，或設定 KOBO_DATABASE_PATH"
                )
            })?;
        connection
            .busy_timeout(Duration::from_secs(2))
            .map_err(error)?;
        connection
            .execute_batch("PRAGMA query_only=ON; BEGIN DEFERRED TRANSACTION;")
            .map_err(error)?;
        Ok(Self { connection })
    }

    pub fn books(&self) -> Result<Vec<CatalogBook>, String> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT c.ContentID, c.Title, COALESCE(c.Attribution, '') FROM content c
             WHERE c.ContentType='6' AND EXISTS (
                 SELECT 1 FROM Bookmark b WHERE b.VolumeID=c.ContentID
                   AND (b.Hidden IS NULL OR lower(CAST(b.Hidden AS TEXT)) IN ('false','0'))
                   AND lower(b.Type) IN ('highlight','note')
                   AND (trim(COALESCE(b.Text,''), char(9)||char(10)||char(13)||' ')<>''
                     OR trim(COALESCE(b.Annotation,''), char(9)||char(10)||char(13)||' ')<>'')
             ) ORDER BY c.Title COLLATE NOCASE, c.ContentID",
            )
            .map_err(error)?;
        let rows = statement
            .query_map([], |r| {
                Ok(CatalogBook {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    author: r.get(2)?,
                    readable: true,
                })
            })
            .map_err(error)?;
        let mut books = vec![];
        for row in rows {
            let book = row.map_err(error)?;
            if !crate::workflow::valid_id(&book.id) || book.title.trim().is_empty() {
                return Err("本機書目有不支援的 ID 或空白書名；無法完整載入".into());
            }
            books.push(book);
        }
        Ok(books)
    }

    /// ContentType 9 is the spine (often filenames); 899 is the navigation TOC.
    /// Their VolumeIndex values belong to different sequences: match locations
    /// first, then carry a TOC label across untitled continuation spine files.
    fn chapter_titles(&self, book_id: &str) -> Result<HashMap<String, String>, String> {
        let mut query = self
            .connection
            .prepare(
                "SELECT ContentID, ContentType, COALESCE(Title,''), VolumeIndex, Depth FROM content
             WHERE BookID=?1 AND ContentType IN ('9','899') ORDER BY VolumeIndex,ContentID",
            )
            .map_err(error)?;
        let rows = query
            .query_map([book_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            })
            .map_err(error)?;
        let mut spine = vec![];
        let mut toc = vec![];
        for row in rows {
            let row = row.map_err(error)?;
            if row.1 == "9" {
                spine.push(row);
            } else {
                toc.push(row);
            }
        }
        let spine_ids = spine
            .iter()
            .map(|row| (row.0.as_str(), row.3))
            .collect::<HashMap<_, _>>();
        let mut stack: Vec<(i64, String)> = vec![];
        let mut labels: HashMap<String, Vec<Vec<String>>> = HashMap::new();
        for (location, _, title, _, depth) in toc {
            let depth = depth.unwrap_or(1).max(0);
            while stack.last().is_some_and(|(last, _)| *last >= depth) {
                stack.pop();
            }
            if title.trim().is_empty() {
                continue;
            }
            stack.push((depth, title));
            let base = location.split('#').next().unwrap_or(&location);
            let target = if spine_ids.contains_key(base) {
                Some(base)
            } else {
                base.rsplit_once('-').and_then(|(base, suffix)| {
                    (!suffix.is_empty()
                        && suffix.bytes().all(|b| b.is_ascii_digit())
                        && spine_ids.contains_key(base))
                    .then_some(base)
                })
            };
            if let Some(target) = target {
                labels
                    .entry(target.into())
                    .or_default()
                    .push(stack.iter().map(|(_, title)| title.clone()).collect());
            }
        }
        // Order is based on the spine index, never the TOC's separate index.
        let mut ordered: BTreeMap<i64, Vec<(String, String)>> = BTreeMap::new();
        let mut titles = HashMap::new();
        for (id, _, title, index, _) in spine {
            if let Some(index) = index {
                ordered.entry(index).or_default().push((id, title));
            } else {
                titles.insert(id, title);
            }
        }
        let mut preceding = None;
        for entries in ordered.into_values() {
            // Duplicate spine positions cannot establish a reliable continuation.
            if entries.len() != 1 {
                preceding = None;
            }
            for (id, title) in entries {
                if let Some(paths) = labels.get(&id) {
                    let mut common = paths[0].clone();
                    for path in &paths[1..] {
                        let length = common.iter().zip(path).take_while(|(a, b)| a == b).count();
                        common.truncate(length);
                    }
                    // Multiple anchors in one file use their common parent; do
                    // not assign the first subsection to all annotations.
                    preceding = (!common.is_empty()).then(|| common.join(" ／ "));
                }
                let file_title = [".xhtml", ".html", ".htm"]
                    .iter()
                    .any(|extension| title.to_ascii_lowercase().ends_with(extension));
                let resolved = if labels.contains_key(&id) || file_title {
                    preceding.clone().unwrap_or(title)
                } else {
                    title
                };
                titles.insert(id, resolved);
            }
        }
        Ok(titles)
    }

    pub fn book(&self, id: &str) -> Result<Book, String> {
        // Resolve metadata inside the same transaction as the annotation query.
        let title: String = self
            .connection
            .query_row(
                "SELECT Title FROM content WHERE ContentType='6' AND ContentID=?1",
                [id],
                |r| r.get(0),
            )
            .map_err(error)?;
        let chapter_titles = self.chapter_titles(id)?;
        let mut statement = self.connection.prepare(
            "SELECT b.BookmarkID, b.Type, COALESCE(b.Text,''), COALESCE(b.Annotation,''), b.ContentID, c.Title, c.VolumeIndex, b.ChapterProgress, c.BookID
             FROM Bookmark b LEFT JOIN content c ON c.ContentID=b.ContentID
             WHERE b.VolumeID=?1 AND (b.Hidden IS NULL OR lower(CAST(b.Hidden AS TEXT)) IN ('false','0'))
             ORDER BY c.VolumeIndex, b.ChapterProgress, b.StartContainerPath, b.StartContainerChildIndex, b.StartOffset, b.BookmarkID"
        ).map_err(error)?;
        let mut rows = statement.query([id]).map_err(error)?;
        let mut annotations = vec![];
        while let Some(row) = rows.next().map_err(error)? {
            let kind: String = row.get(1).map_err(error)?;
            if kind.eq_ignore_ascii_case("dogear") {
                continue;
            }
            let chapter: Option<String> = row.get(5).map_err(error)?;
            let parent: Option<String> = row.get(8).map_err(error)?;
            if chapter.is_none() || parent.as_deref() != Some(id) {
                return Err("劃線缺少對應章節；請在 Mac Kobo App 下載書籍並完成同步後重試".into());
            }
            let chapter_id: String = row.get(4).map_err(error)?;
            let chapter = chapter_titles.get(&chapter_id).cloned().or(chapter);
            let chapter_index: Option<i64> = row.get(6).map_err(error)?;
            annotations.push(json!({
                "id": row.get::<_,String>(0).map_err(error)?,
                "type": kind,
                "highlightedText": row.get::<_,String>(2).map_err(error)?,
                "noteText": row.get::<_,String>(3).map_err(error)?,
                "location": {"span": {
                    "chapterFilename": chapter_id,
                    "chapterTitle": chapter,
                    "chapterIndex": chapter_index,
                    "chapterProgress": row.get::<_,Option<f64>>(7).map_err(error)?
                }}
            }));
        }
        parse_annotations_json(
            &json!({"annotations":annotations,"nextPageOffsetToken":null}).to_string(),
            &title,
        )
    }
}
fn error(e: rusqlite::Error) -> String {
    // Do not include source annotation text in diagnostics.
    match e {
        rusqlite::Error::SqliteFailure(_, _) => {
            "Kobo SQLite 讀取失敗；可能資料庫忙碌或 schema 不相容，請完成同步後重試".into()
        }
        _ => "Kobo SQLite 欄位缺失或格式不相容，無法完整讀取".into(),
    }
}

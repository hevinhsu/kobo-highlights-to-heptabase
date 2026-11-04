use kobo_heptabase::kobo_sqlite::Desktop;
use rusqlite::Connection;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    path: PathBuf,
    writer: Connection,
}
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "kobo-sqlite-test-{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("
            PRAGMA journal_mode=WAL;
            CREATE TABLE content(ContentID TEXT PRIMARY KEY, ContentType TEXT, Title TEXT, Attribution TEXT, BookID TEXT, VolumeIndex INTEGER, Depth INTEGER);
            CREATE TABLE Bookmark(BookmarkID TEXT, Type TEXT, Text TEXT, Annotation TEXT, VolumeID TEXT, ContentID TEXT, Hidden TEXT, ChapterProgress REAL, StartContainerPath TEXT, StartContainerChildIndex INTEGER, StartOffset INTEGER);
            INSERT INTO content(ContentID,ContentType,Title,Attribution,BookID,VolumeIndex) VALUES ('book-1','6','測試書籍','作者',NULL,NULL), ('preview','6','試閱書籍','作者',NULL,NULL), ('c1','9','同名章節','','book-1',1), ('c2','9','同名章節','','book-1',2);
            INSERT INTO Bookmark VALUES
              ('later','highlight','第二章','','book-1','c2','false',0.1,'p',0,0),
              ('b','highlight','A B','','book-1','c1','0',0.2,'p',0,10),
              ('a','highlight','A  B','','book-1','c1','false',0.1,'p',0,0),
              ('note','highlight','A B','不同筆記','book-1','c1','false',0.3,'p',0,20),
              ('deleted','highlight','已刪除','','book-1','c1','true',0.4,'p',0,30),
              ('dogear','dogear','','','book-1','c1','false',0.5,'p',0,40);
        ").unwrap();
        Self { path, writer }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
#[test]
fn lists_only_annotated_books_and_groups_deduplicates_visible_highlights() {
    let f = Fixture::new();
    let db = Desktop::open(&f.path).unwrap();
    assert_eq!(db.books().unwrap().len(), 1); // Excludes books without annotations.
    let b = db.book("book-1").unwrap();
    assert_eq!(b.chapters.len(), 2); // Equal display titles remain separate.
    assert_eq!(b.duplicates, 1);
    assert_eq!(b.chapters[0].annotations.len(), 2);
    assert!(b.chapters[0].annotations[1].contains("不同筆記"));
    assert!(b.chapters[1].annotations[0].contains("第二章"));
    assert!(!b.markdown().contains("已刪除"));
    assert!(db.book("preview").is_err());
    assert!(db.book("book-1' OR 1=1 --").is_err());
}
#[test]
fn includes_committed_wal_and_retains_consistent_snapshot_until_refresh() {
    let f = Fixture::new();
    let db = Desktop::open(&f.path).unwrap();
    db.books().unwrap(); // Establish the transaction's snapshot.
    f.writer
        .execute(
            "UPDATE Bookmark SET Text='同步後內容' WHERE BookmarkID='later'",
            [],
        )
        .unwrap();
    assert!(!db.book("book-1").unwrap().markdown().contains("同步後內容"));
    assert!(Desktop::open(&f.path)
        .unwrap()
        .book("book-1")
        .unwrap()
        .markdown()
        .contains("同步後內容"));
    assert_eq!(
        f.writer
            .query_row("SELECT count(*) FROM Bookmark", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        6
    );
}
#[test]
fn refuses_missing_chapters_unknown_types_and_incompatible_schema() {
    let f = Fixture::new();
    f.writer
        .execute(
            "UPDATE Bookmark SET ContentID='missing' WHERE BookmarkID='later'",
            [],
        )
        .unwrap();
    assert!(Desktop::open(&f.path).unwrap().book("book-1").is_err());
    f.writer
        .execute(
            "UPDATE Bookmark SET ContentID='c2',Type='unknown' WHERE BookmarkID='later'",
            [],
        )
        .unwrap();
    assert!(Desktop::open(&f.path).unwrap().book("book-1").is_err());
    f.writer.execute("DROP TABLE content", []).unwrap();
    assert!(Desktop::open(&f.path).unwrap().books().is_err());
}
#[test]
fn missing_database_is_never_created() {
    let f = Fixture::new();
    let missing = f.path.with_extension("missing");
    assert!(Desktop::open(&missing).is_err());
    assert!(!missing.exists());
}

#[test]
fn book_filter_includes_note_only_and_excludes_bookmarks_deleted_and_empty() {
    let f = Fixture::new();
    f.writer
        .execute_batch(
            "
      INSERT INTO content(ContentID,ContentType,Title,Attribution,BookID,VolumeIndex) VALUES
        ('note-only','6','只有筆記','作者',NULL,NULL),
        ('dogear-only','6','只有書籤','作者',NULL,NULL),
        ('hidden-only','6','已刪除劃線','作者',NULL,NULL),
        ('empty-only','6','空白記錄','作者',NULL,NULL);
      INSERT INTO Bookmark VALUES
        ('n','note','','筆記內容','note-only','x',NULL,0,'p',0,0),
        ('d','dogear','書籤文字','','dogear-only','x','false',0,'p',0,0),
        ('h','highlight','已刪除','','hidden-only','x','true',0,'p',0,0),
        ('h2','highlight','已刪除','','hidden-only','x','1',0,'p',0,0),
        ('e','highlight','  ','  ','empty-only','x','false',0,'p',0,0);
    ",
        )
        .unwrap();
    let db = Desktop::open(&f.path).unwrap();
    let mut ids = db
        .books()
        .unwrap()
        .into_iter()
        .map(|b| b.id)
        .collect::<Vec<_>>();
    ids.sort();
    assert_eq!(ids, vec!["book-1", "note-only"]);
    // Re-reading after the final visible annotation is deleted removes the book.
    drop(db);
    f.writer
        .execute(
            "UPDATE Bookmark SET Hidden='true' WHERE VolumeID='book-1'",
            [],
        )
        .unwrap();
    assert_eq!(
        Desktop::open(&f.path)
            .unwrap()
            .books()
            .unwrap()
            .iter()
            .map(|b| b.id.as_str())
            .collect::<Vec<_>>(),
        vec!["note-only"]
    );
}

#[test]
fn resolves_toc_names_and_continuation_files_using_spine_order() {
    let f = Fixture::new();
    f.writer
        .execute_batch(
            "
      UPDATE content SET Title='Text/1-0.xhtml',VolumeIndex=9 WHERE ContentID='c1';
      UPDATE content SET Title='Text/2-0.xhtml',VolumeIndex=11 WHERE ContentID='c2';
      INSERT INTO content VALUES
        ('book-1!Ch1.xhtml','9','Ch1.xhtml','','book-1',8,0),
        ('book-1!Ch2.xhtml','9','Ch2.xhtml','','book-1',10,0),
        ('book-1!Ch1.xhtml-1','899','第一章 自由','','book-1',1,1),
        ('book-1!Ch2.xhtml-1','899','第二章 個體化','','book-1',2,1),
        ('c2#section-2','899','小節','','book-1',3,2);
    ",
        )
        .unwrap();
    let b = Desktop::open(&f.path).unwrap().book("book-1").unwrap();
    assert_eq!(b.chapters[0].title, "第一章 自由");
    assert_eq!(b.chapters[1].title, "第二章 個體化 ／ 小節");
    assert!(b.chapters[0].annotations[1].contains("不同筆記"));
}
#[test]
fn multiple_toc_anchors_use_common_parent_instead_of_guessing_a_subsection() {
    let f = Fixture::new();
    f.writer
        .execute_batch(
            "
      UPDATE content SET Title='Text/chapter.xhtml' WHERE ContentID='c1';
      INSERT INTO content VALUES
        ('c1-1','899','第三章','','book-1',1,1),
        ('c1#first-2','899','第一節','','book-1',2,2),
        ('c1#second-2','899','第二節','','book-1',3,2);
    ",
        )
        .unwrap();
    let b = Desktop::open(&f.path).unwrap().book("book-1").unwrap();
    assert_eq!(b.chapters[0].title, "第三章");
}

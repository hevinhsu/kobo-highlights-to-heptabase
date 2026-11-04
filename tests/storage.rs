use kobo_heptabase::{
    storage::Paths,
    workflow::{export_markdown, CatalogBook},
};
use std::{collections::HashMap, fs};
#[test]
fn groups_exports_by_stable_book_id_and_never_overwrites() {
    let dir = std::env::temp_dir().join(format!("kobo-storage-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let settings = HashMap::from([(
        "KOBO_APP_DIR".into(),
        dir.join("app").to_str().unwrap().into(),
    )]);
    let paths = Paths::load(&settings).unwrap();
    assert!(!paths.initialized);
    let mut book = CatalogBook {
        id: "book-id".into(),
        title: "書名".into(),
        author: "作者".into(),
        readable: true,
    };
    let first = export_markdown(&paths.data, &book, "first").unwrap();
    book.title = "更新的書名".into();
    let second = export_markdown(&paths.data, &book, "second").unwrap();
    assert_eq!(first.parent(), second.parent());
    assert_eq!(first.file_name().unwrap(), "highlights.md");
    assert_eq!(second.file_name().unwrap(), "highlights--2.md");
    assert_eq!(fs::read_to_string(first).unwrap(), "first");
    assert_eq!(fs::read_to_string(second).unwrap(), "second");
    book.id = "../escape".into();
    assert!(export_markdown(&paths.data, &book, "bad").is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(paths.data.join("books/book-id"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

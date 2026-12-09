use kobo_heptabase::{
    heptabase::{document, Client},
    parse_annotations_json,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    root: PathBuf,
    client: Client,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "kobo-hepta-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let program = root.join("heptabase");
        fs::write(&program, include_str!("support/heptabase_mock.py")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            root,
            client: Client { program },
        }
    }
    fn remote(&self) -> Value {
        serde_json::from_slice(&fs::read(self.root.join("remote.json")).unwrap()).unwrap()
    }
    fn fault(&self, name: &str) {
        fs::write(self.root.join(name), "").unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn book(text: &str) -> kobo_heptabase::Book {
    parse_annotations_json(&json!({"nextPageOffsetToken":null,"annotations":[{"id":"a","type":"highlight","highlightedText":text,"noteText":"筆記 < > & *","location":{"span":{"chapterFilename":"c1","chapterTitle":"章節","chapterIndex":0,"chapterProgress":0.1}}}]}).to_string(),"Kobo CLI integration test").unwrap()
}
#[test]
fn version_is_diagnostic_and_does_not_gate_sync() {
    for version in ["1.120.0", "future-version-format", ""] {
        let f = Fixture::new();
        fs::write(f.root.join("cli-version"), version).unwrap();
        if version.is_empty() {
            f.fault("fail-version");
        }
        let b = book("新版 App CLI");
        assert!(
            f.client
                .sync(&f.root, "book", &b, false, None)
                .unwrap()
                .needs_write
        );
        assert!(!f.root.join("remote.json").exists());
        f.client.sync(&f.root, "book", &b, true, None).unwrap();
        f.client
            .sync(&f.root, "book", &book("更新內容"), true, None)
            .unwrap();
        assert!(
            !f.client
                .sync(&f.root, "book", &book("更新內容"), false, None)
                .unwrap()
                .needs_write
        );
        assert_eq!(f.remote()["creates"], 1);
        assert_eq!(f.remote()["saves"], 2);
    }
}
#[test]
fn missing_required_response_field_stops_writes() {
    let f = Fixture::new();
    let b = book("內容");
    f.client.sync(&f.root, "book", &b, true, None).unwrap();
    let mut remote = f.remote();
    remote["contentMd5"] = Value::Null;
    fs::write(f.root.join("remote.json"), remote.to_string()).unwrap();
    assert!(f
        .client
        .sync(&f.root, "book", &book("更新內容"), true, None)
        .unwrap_err()
        .contains("缺少 contentMd5"));
    assert_eq!(f.remote()["creates"], 1);
    assert_eq!(f.remote()["saves"], 1);
}
#[test]
fn preview_create_update_skip_and_protect_manual_edits() {
    let f = Fixture::new();
    let b = book("第一筆");
    let preview = f.client.sync(&f.root, "book", &b, false, None).unwrap();
    assert!(preview.needs_write);
    assert!(!f.root.join("remote.json").exists());
    let first = f.client.sync(&f.root, "book", &b, true, None).unwrap();
    assert!(first.card_id.is_some());
    assert_eq!(f.remote()["creates"], 1);
    assert_eq!(f.remote()["saves"], 1);
    assert!(
        !f.client
            .sync(&f.root, "book", &b, false, None)
            .unwrap()
            .needs_write
    );
    f.client.sync(&f.root, "book", &b, true, None).unwrap();
    assert_eq!(f.remote()["saves"], 1);
    f.client
        .sync(&f.root, "book", &book("更新與刪除後內容"), true, None)
        .unwrap();
    assert_eq!(f.remote()["creates"], 1);
    assert_eq!(f.remote()["saves"], 2);
    let mut edited = f.remote();
    edited["contentMd5"] = "manual edit".into();
    fs::write(f.root.join("remote.json"), edited.to_string()).unwrap();
    assert!(f
        .client
        .sync(&f.root, "book", &b, true, None)
        .unwrap_err()
        .contains("手動修改"));
    assert_eq!(f.remote()["saves"], 2);
}
#[test]
fn ambiguous_save_is_reconciled_without_duplicate_writes() {
    let f = Fixture::new();
    let b = book("完整內容");
    f.fault("fail-save-after-commit");
    assert!(f.client.sync(&f.root, "book", &b, true, None).is_err());
    assert!(
        f.client
            .sync(&f.root, "book", &b, false, None)
            .unwrap()
            .needs_write
    );
    f.client.sync(&f.root, "book", &b, true, None).unwrap();
    assert_eq!(f.remote()["creates"], 1);
    assert_eq!(f.remote()["saves"], 1);
}
#[test]
fn ambiguous_create_never_retries_and_explicit_recovery_checks_identity() {
    let f = Fixture::new();
    let b = book("完整內容");
    f.fault("fail-create-after-commit");
    assert!(f.client.sync(&f.root, "book", &b, true, None).is_err());
    assert!(f
        .client
        .sync(&f.root, "book", &b, true, None)
        .unwrap_err()
        .contains("建卡結果不明"));
    let card = f.remote()["id"].as_str().unwrap().to_owned();
    f.client
        .sync(&f.root, "book", &b, true, Some(&card))
        .unwrap();
    assert_eq!(f.remote()["creates"], 1);
    assert_eq!(f.remote()["saves"], 1);
}
#[test]
fn rejects_corrupt_mapping_and_respects_book_lock() {
    let f = Fixture::new();
    let b = book("內容");
    let dir = f.root.join("sync/book");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("state.json"), "null").unwrap();
    assert!(f.client.sync(&f.root, "book", &b, true, None).is_err());
    fs::write(dir.join("sync.lock"), "existing process").unwrap();
    assert!(f
        .client
        .sync(&f.root, "book", &b, false, None)
        .unwrap_err()
        .contains("鎖定"));
    assert_eq!(
        fs::read_to_string(dir.join("sync.lock")).unwrap(),
        "existing process"
    );
    assert!(!f.root.join("remote.json").exists());
}
#[test]
fn quoted_markup_is_literal_text_in_prosemirror() {
    let value = document(&book(
        "$math$ {{card 11111111-1111-4111-8111-111111111111}} < & \\ *",
    ))
    .unwrap();
    let quote = &value["content"][2]["content"][0]["content"][0];
    assert_eq!(quote["type"], "text");
    assert!(quote["text"].as_str().unwrap().contains("{{card"));
    assert!(quote["text"].as_str().unwrap().contains("< & \\ *"));
}

#[test]
fn recovery_refuses_a_placeholder_modified_by_the_user() {
    let f = Fixture::new();
    let b = book("內容");
    f.fault("fail-create-after-commit");
    assert!(f.client.sync(&f.root, "book", &b, true, None).is_err());
    let mut remote = f.remote();
    remote["content"]["content"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"paragraph","content":[{"type":"text","text":"使用者補充"}]}));
    let card = remote["id"].as_str().unwrap().to_owned();
    fs::write(f.root.join("remote.json"), remote.to_string()).unwrap();
    assert!(f
        .client
        .sync(&f.root, "book", &b, true, Some(&card))
        .unwrap_err()
        .contains("不符"));
    assert_eq!(f.remote()["saves"], 0);
    assert_eq!(f.remote()["creates"], 1);
}
#[test]
fn interrupted_create_preserves_known_card_and_existing_block_ids() {
    let f = Fixture::new();
    let b = book("第一版");
    f.fault("fail-read");
    assert!(f.client.sync(&f.root, "book", &b, true, None).is_err());
    f.client.sync(&f.root, "book", &b, true, None).unwrap();
    let heading_id = f.remote()["content"]["content"][0]["attrs"]["id"].clone();
    f.client
        .sync(&f.root, "book", &book("第二版"), true, None)
        .unwrap();
    assert_eq!(
        f.remote()["content"]["content"][0]["attrs"]["id"],
        heading_id
    );
    assert_eq!(f.remote()["creates"], 1);
}

#[test]
#[ignore = "Creates and updates a temporary card through the real CLI, then moves it to Trash"]
fn live_cli_create_update_and_noop() {
    assert_eq!(
        std::env::var("KOBO_LIVE_HEPTABASE_TEST").as_deref(),
        Ok("1")
    );
    let root = std::env::temp_dir().join(format!("kobo-hepta-live-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let client = Client {
        program: "heptabase".into(),
    };
    let result = (|| {
        client.sync(&root, "integration-test", &book("測試第一版"), false, None)?;
        let created = client.sync(&root, "integration-test", &book("測試第一版"), true, None)?;
        println!("Created test card: {}", created.card_id.as_deref().unwrap());
        let updated = client.sync(
            &root,
            "integration-test",
            &book("測試第二版，驗證更新"),
            true,
            None,
        )?;
        assert_eq!(created.card_id, updated.card_id);
        assert!(
            !client
                .sync(
                    &root,
                    "integration-test",
                    &book("測試第二版，驗證更新"),
                    false,
                    None
                )?
                .needs_write
        );
        Ok::<(), String>(())
    })();
    let state: Value =
        serde_json::from_slice(&fs::read(root.join("sync/integration-test/state.json")).unwrap())
            .unwrap();
    if let Some(card) = state["card_id"].as_str() {
        let output = std::process::Command::new("heptabase")
            .args(["card", "trash", card])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "Failed to move test card to Trash: {card}"
        );
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(response.get("error").is_none() && response["status"] != "failed");
        println!("Test card moved to Trash: {card}");
    }
    result.unwrap();
    println!("Live CLI verification state: {}", root.display());
}

use chrono::Utc;

use crate::knowledge::domain::*;

use super::{doc_folder_path, escape_like_pattern, normalize_folder_path, KbStore, MemoryKbStore};

fn mk_doc(id: &str, rel: &str, name: &str, status: &str) -> KbDocumentRecord {
    let now = Utc::now();
    KbDocumentRecord {
        id: id.to_string(),
        kb_id: "kb1".to_string(),
        file_name: name.to_string(),
        relative_path: rel.to_string(),
        path_aliases: Vec::new(),
        file_ext: "md".to_string(),
        mime_type: "text/markdown".to_string(),
        file_size: 12,
        file_hash: id.to_string(),
        storage_path: String::new(),
        parsed_markdown: String::new(),
        parse_status: status.to_string(),
        parse_stage: String::new(),
        error_message: String::new(),
        summary: String::new(),
        chunk_count: 1,
        image_count: 0,
        uploaded_by: "u1".to_string(),
        uploaded_by_name: "u1".to_string(),
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn memory_pagination_folder_summary_and_ids() {
    let store = MemoryKbStore::new();
    store
        .create_document(mk_doc("d1", "root.md", "root.md", "completed"))
        .await
        .unwrap();
    store
        .create_document(mk_doc("d2", "a/b/c1.md", "c1.md", "processing"))
        .await
        .unwrap();
    store
        .create_document(mk_doc("d3", "a/b/c2.md", "c2.md", "completed"))
        .await
        .unwrap();
    store
        .create_document(mk_doc("d4", "a/b/c3.md", "c3.md", "completed"))
        .await
        .unwrap();
    store
        .create_document(mk_doc("d5", r#"x\y\z.md"#, "z.md", "pending"))
        .await
        .unwrap();

    let summary = store.summarize_document_folders("kb1").await.unwrap();
    assert_eq!(summary.kb_total, 5);
    assert_eq!(summary.root_count, 1);
    assert_eq!(summary.root_active_count, 0);
    assert_eq!(summary.active_count, 2);
    let a = summary.folders.iter().find(|f| f.path == "a").unwrap();
    assert_eq!((a.direct_count, a.file_count, a.active_count), (0, 3, 1));
    let ab = summary.folders.iter().find(|f| f.path == "a/b").unwrap();
    assert_eq!((ab.direct_count, ab.file_count, ab.active_count), (3, 3, 1));
    assert!(summary.folders.iter().any(|f| f.path == "x/y"));

    let p1 = store
        .list_documents_page(
            "kb1",
            &KbDocumentQuery {
                page: Some(1),
                page_size: Some(2),
                folder: Some("a/b".to_string()),
                recursive: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(p1.total, 3);
    assert_eq!(p1.kb_total, 5);
    assert_eq!(p1.active_count, 2);
    assert!(p1.has_folders);
    assert!(p1.has_more);
    assert_eq!(p1.items.len(), 2);

    let p2 = store
        .list_documents_page(
            "kb1",
            &KbDocumentQuery {
                page: Some(2),
                page_size: Some(2),
                folder: Some("a/b".to_string()),
                recursive: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!p2.has_more);
    assert_eq!(p2.items.len(), 1);
    assert_eq!(p2.items[0].id, "d4");

    let root_only = store
        .list_documents_page(
            "kb1",
            &KbDocumentQuery {
                page: Some(1),
                page_size: Some(10),
                folder: Some(String::new()),
                recursive: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(root_only.total, 1);
    assert_eq!(root_only.items[0].id, "d1");

    let ids = store
        .list_document_ids(
            "kb1",
            &KbDocumentQuery {
                folder: Some("a".to_string()),
                recursive: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(ids, vec!["d2", "d3", "d4"]);
}

#[test]
fn escape_like_and_normalize_folder() {
    assert_eq!(escape_like_pattern(r#"a%b_c\d"#), r#"a\%b\_c\\d"#);
    assert_eq!(normalize_folder_path(r#"\a\\b/.././c/"#), "a/b/c");
    assert_eq!(doc_folder_path("", "plain.txt"), "");
    assert_eq!(doc_folder_path("dir\\sub/file.txt", "file.txt"), "dir/sub");
}

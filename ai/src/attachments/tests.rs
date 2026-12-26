use super::*;
use crate::store::memory::MemoryAiStore;

#[test]
fn glob_matches_filenames_and_nested_paths() {
    assert!(glob_matches(
        "tool_*.json",
        "tool_execution_cases.json",
        true
    ));
    assert!(glob_matches("*.{log,txt}", "pytest.LOG", true));
    assert!(!glob_matches("*.log", "report.json", true));
    assert!(glob_matches("**/*.log", "a/b/run.log", true));
    assert!(glob_matches("diag/app?.log", "diag/app1.log", false));
    assert!(!glob_matches("diag/app?.log", "diag/app12.log", false));
}

#[tokio::test]
async fn grep_and_query_json_work_on_saved_attachments() {
    let dir = std::env::temp_dir().join(format!("testx-ai-att-test-{}", Uuid::new_v4()));
    let store: Arc<dyn AiStore> = Arc::new(MemoryAiStore::new());
    let svc = AttachmentService::new(store, &dir, 24, String::new(), String::new());

    // 1) GB18030 日志 grep（支持字面量特殊字符、正则与上下文行）
    let log_text = "line1 info ok\nline2 [ERROR] TimeoutError on m-001\nline3 stack detail\nline4 [WARN] retry\nline5 [ERROR] ConnectionRefused on m-002\n";
    let (gbk_bytes, _, _) = encoding_rs::GB18030.encode(log_text);
    let log_rec = svc
        .save_upload(
            "u1",
            "s1",
            "agent_run.log",
            "text/plain",
            gbk_bytes.as_ref(),
        )
        .await
        .unwrap();

    let literal = svc
        .grep_text(
            &log_rec,
            &GrepOptions {
                pattern: "[ERROR]".into(),
                is_regex: false,
                case_insensitive: true,
                line_start: 1,
                line_end: None,
                context_lines: 1,
                max_matches: 10,
                count_only: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(literal["total_matches"], json!(2));
    assert_eq!(literal["matches"][0]["line"], json!(2));
    assert_eq!(literal["matches"][0]["before"][0]["line"], json!(1));
    assert_eq!(literal["matches"][0]["after"][0]["line"], json!(3));

    let regex_res = svc
        .grep_text(
            &log_rec,
            &GrepOptions {
                pattern: "TimeoutError|ConnectionRefused".into(),
                is_regex: true,
                case_insensitive: false,
                line_start: 1,
                line_end: None,
                context_lines: 0,
                max_matches: 1,
                count_only: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(regex_res["total_matches"], json!(2));
    assert_eq!(regex_res["returned_matches"], json!(1));
    assert_eq!(regex_res["truncated"], json!(true));

    // 2) 结构化 JSON 过滤、字段投影、排序与分组聚合
    let payload = json!({
        "total": 4,
        "data": {
            "items": [
                { "case": "test_login", "status": "failed", "machine": "m-001", "duration": 12.5, "err": { "kind": "Timeout" } },
                { "case": "test_pay", "status": "failed", "machine": "m-002", "duration": 45.0, "err": { "kind": "Assertion" } },
                { "case": "test_cart", "status": "passed", "machine": "m-001", "duration": 3.1, "err": null },
                { "case": "test_order", "status": "failed", "machine": "m-001", "duration": 22.0, "err": { "kind": "Timeout" } }
            ]
        }
    });
    let json_bytes = serde_json::to_vec_pretty(&payload).unwrap();
    let json_rec = svc
        .save_upload(
            "u1",
            "s1",
            "tool_cases.json",
            "application/json",
            &json_bytes,
        )
        .await
        .unwrap();

    // 自动探测 data.items + 过滤 + 投影 + 降序排序
    let q = svc
        .query_json(
            &json_rec,
            &JsonQueryOptions {
                path: None,
                filters: vec![
                    JsonQueryFilter {
                        field: "status".into(),
                        op: "eq".into(),
                        value: json!("failed"),
                        case_insensitive: None,
                    },
                    JsonQueryFilter {
                        field: "duration".into(),
                        op: "gte".into(),
                        value: json!(15),
                        case_insensitive: None,
                    },
                ],
                fields: vec!["case".into(), "duration".into(), "err.kind".into()],
                group_by: None,
                sort_by: Some("duration".into()),
                sort_desc: true,
                offset: 0,
                limit: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(q["path"], json!("data.items"));
    assert_eq!(q["matched_total"], json!(2));
    assert_eq!(q["items"][0]["case"], json!("test_pay"));
    assert_eq!(q["items"][0]["err.kind"], json!("Assertion"));
    assert_eq!(q["items"][1]["case"], json!("test_order"));

    // 分组计数
    let grp = svc
        .query_json(
            &json_rec,
            &JsonQueryOptions {
                path: Some("data.items".into()),
                filters: vec![JsonQueryFilter {
                    field: "status".into(),
                    op: "eq".into(),
                    value: json!("failed"),
                    case_insensitive: None,
                }],
                fields: vec![],
                group_by: Some("err.kind".into()),
                sort_by: None,
                sort_desc: false,
                offset: 0,
                limit: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(grp["groups"][0], json!({ "value": "Timeout", "count": 2 }));
    assert_eq!(
        grp["groups"][1],
        json!({ "value": "Assertion", "count": 1 })
    );

    let _ = std::fs::remove_dir_all(&dir);
}

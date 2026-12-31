use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use testx_ai::attachments::AttachmentService;
use testx_ai::gateway::ModelGateway;
use testx_ai::httpapi::{build_router, AppState};
use testx_ai::knowledge::bm25::TantivyBm25Index;
use testx_ai::knowledge::store::{KbStore, MemoryKbStore};
use testx_ai::knowledge::KnowledgeService;
use testx_ai::mcp_client::RemoteMcpClient;
use testx_ai::skills::ensure_builtin_skills;
use testx_ai::store::memory::MemoryAiStore;
use testx_ai::store::AiStore;
use testx_ai::testx_client::TestXCoreClient;
use testx_ai::workspace::WorkspaceOrchestrator;

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("failed to run git {:?}: {e}", args));
    if !out.status.success() {
        panic!(
            "git {:?} failed (status={:?}):\nstdout: {}\nstderr: {}",
            args,
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write_repo_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, content).unwrap();
}

/// 构造包含 C++/Qt/QtitanRibbon/.ui/.ts + React TSX + Python FastAPI 的混合多栈测试 Git 仓库。
fn create_sample_git_repo(dir: &Path) -> (String, String) {
    fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-b", "main"]);
    run_git(dir, &["config", "user.name", "TestX Bot"]);
    run_git(dir, &["config", "user.email", "bot@testx.local"]);

    write_repo_file(
        dir,
        "src/mesh/BaseDialog.h",
        r#"#pragma once
#include <QDialog>

class BaseMeshDialog : public QDialog {
    Q_OBJECT
public:
    explicit BaseMeshDialog(QWidget* parent = nullptr);
    virtual bool validateInputs() const;
};
"#,
    );

    write_repo_file(
        dir,
        "src/mesh/MeshDialog.h",
        r#"#pragma once
#include "BaseDialog.h"
#include <QDoubleSpinBox>
#include <QComboBox>
#include <QPushButton>

class TetraMeshDialog : public BaseMeshDialog {
    Q_OBJECT
public:
    explicit TetraMeshDialog(QWidget* parent = nullptr);
    void generateMesh();

private slots:
    void onApplyClicked();

private:
    QDoubleSpinBox* m_sizeSpin = nullptr;
    QComboBox* m_orderCombo = nullptr;
    QPushButton* m_applyBtn = nullptr;
};
"#,
    );

    write_repo_file(
        dir,
        "src/mesh/MeshDialog.cpp",
        r#"#include "MeshDialog.h"
#include <QMessageBox>

TetraMeshDialog::TetraMeshDialog(QWidget* parent)
    : BaseMeshDialog(parent) {
    m_sizeSpin = new QDoubleSpinBox(this);
    m_sizeSpin->setRange(0.01, 500.0);
    m_sizeSpin->setSingleStep(0.1);
    m_sizeSpin->setValue(2.5);
    m_sizeSpin->setSuffix(" mm");

    m_orderCombo = new QComboBox(this);
    m_orderCombo->addItem(tr("Linear"));
    m_orderCombo->addItem(tr("Quadratic"));

    m_applyBtn = new QPushButton(tr("Generate Tetrahedral Mesh"), this);
    connect(m_applyBtn, &QPushButton::clicked, this, &TetraMeshDialog::onApplyClicked);
}

void TetraMeshDialog::onApplyClicked() {
    if (m_sizeSpin->value() <= 0.0) {
        QMessageBox::warning(this, tr("Invalid Mesh Size"), tr("Mesh size must be positive"));
        return;
    }
    generateMesh();
}

void TetraMeshDialog::generateMesh() {
    // 核心网格剖分入口
}
"#,
    );

    write_repo_file(
        dir,
        "src/app/MainRibbonWindow.cpp",
        r#"#include <QMainWindow>
#include "MeshDialog.h"

class MainRibbonWindow : public QMainWindow {
public:
    void setupRibbon() {
        auto* pageMesh = ribbonBar()->addPage(tr("Mesh"));
        auto* groupVol = pageMesh->addGroup(tr("Volume Mesh"));
        auto* actTetra = groupVol->addAction(tr("Generate Tetrahedral Mesh"));
        connect(actTetra, &QAction::triggered, this, &MainRibbonWindow::openTetraDialog);
    }

    void openTetraDialog() {
        TetraMeshDialog dlg(this);
        dlg.exec();
    }
};
"#,
    );

    write_repo_file(
        dir,
        "src/mesh/MeshSettings.ui",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<ui version="4.0">
 <class>MeshSettingsPanel</class>
 <widget class="QWidget" name="MeshSettingsPanel">
  <widget class="QDoubleSpinBox" name="growthRateSpin">
   <property name="minimum"><double>1.05</double></property>
   <property name="maximum"><double>3.0</double></property>
   <property name="value"><double>1.2</double></property>
   <property name="toolTip"><string>Growth Rate</string></property>
  </widget>
  <widget class="QCheckBox" name="curvatureCheck">
   <property name="text"><string>Enable Curvature Refinement</string></property>
  </widget>
 </widget>
</ui>
"#,
    );

    write_repo_file(
        dir,
        "translations/app_zh_CN.ts",
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE TS>
<TS version="2.1" language="zh_CN">
<context>
  <name>TetraMeshDialog</name>
  <message>
    <source>Generate Tetrahedral Mesh</source>
    <translation>生成四面体网格</translation>
  </message>
  <message>
    <source>Invalid Mesh Size</source>
    <translation>无效的网格尺寸</translation>
  </message>
</context>
<context>
  <name>MeshSettingsPanel</name>
  <message>
    <source>Growth Rate</source>
    <translation>网格增长率</translation>
  </message>
  <message>
    <source>Enable Curvature Refinement</source>
    <translation>启用曲率加密</translation>
  </message>
</context>
</TS>
"#,
    );

    write_repo_file(
        dir,
        "web/src/pages/TaskRunner.tsx",
        r#"import React from 'react';

export function TaskRunnerPage() {
  const handleStart = async () => {
    await fetch('/api/v1/tasks/execute', { method: 'POST' });
  };
  return (
    <div>
      <button onClick={handleStart}>启动仿真任务</button>
    </div>
  );
}
"#,
    );

    write_repo_file(
        dir,
        "server/api/tasks.py",
        r#"from fastapi import APIRouter

router = APIRouter()

@router.post("/api/v1/tasks/execute")
def execute_simulation_task(task_id: str):
    return {"status": "queued", "task_id": task_id}
"#,
    );

    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-m", "feat: initial mesh and task runner"]);
    let commit1 = run_git(dir, &["rev-parse", "HEAD"]);
    run_git(dir, &["tag", "v1.0.0"]);

    // 第二个提交：调整网格最大尺寸上限并新增一个 Python 接口（用于验证增量索引与 code_diff）
    write_repo_file(
        dir,
        "src/mesh/MeshDialog.cpp",
        r#"#include "MeshDialog.h"
#include <QMessageBox>

TetraMeshDialog::TetraMeshDialog(QWidget* parent)
    : BaseMeshDialog(parent) {
    m_sizeSpin = new QDoubleSpinBox(this);
    m_sizeSpin->setRange(0.01, 1000.0);
    m_sizeSpin->setSingleStep(0.1);
    m_sizeSpin->setValue(2.5);
    m_sizeSpin->setSuffix(" mm");

    m_orderCombo = new QComboBox(this);
    m_orderCombo->addItem(tr("Linear"));
    m_orderCombo->addItem(tr("Quadratic"));

    m_applyBtn = new QPushButton(tr("Generate Tetrahedral Mesh"), this);
    connect(m_applyBtn, &QPushButton::clicked, this, &TetraMeshDialog::onApplyClicked);
}

void TetraMeshDialog::onApplyClicked() {
    if (m_sizeSpin->value() <= 0.0) {
        QMessageBox::warning(this, tr("Invalid Mesh Size"), tr("Mesh size must be positive"));
        return;
    }
    generateMesh();
}

void TetraMeshDialog::generateMesh() {
    // 核心网格剖分入口（v2 支持更大尺寸上限）
}
"#,
    );
    write_repo_file(
        dir,
        "server/api/tasks.py",
        r#"from fastapi import APIRouter

router = APIRouter()

@router.post("/api/v1/tasks/execute")
def execute_simulation_task(task_id: str):
    return {"status": "queued", "task_id": task_id}

@router.get("/api/v1/tasks/status")
def get_simulation_status(task_id: str):
    return {"status": "running", "task_id": task_id}
"#,
    );
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-m", "feat: raise max mesh size and add status route"]);
    let commit2 = run_git(dir, &["rev-parse", "HEAD"]);
    run_git(dir, &["tag", "v1.1.0"]);

    (commit1, commit2)
}

#[tokio::test]
async fn code_knowledge_base_full_lifecycle_and_queries_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let sample_repo = tmp.path().join("sample-repo");
    let (commit1, commit2) = create_sample_git_repo(&sample_repo);

    // 先把仓库 HEAD 暂时指回 v1.0.0 以便测首次同步 + 再快进到 v1.1.0 测增量同步
    run_git(&sample_repo, &["reset", "--hard", &commit1]);

    // 1. 启动完整 testx-ai HTTP 服务
    let store: Arc<dyn AiStore> = Arc::new(MemoryAiStore::new());
    ensure_builtin_skills(&store).await;
    let gateway = Arc::new(ModelGateway::new(Arc::clone(&store), "code-kb-secret"));
    let kb_store: Arc<dyn KbStore> = Arc::new(MemoryKbStore::new());
    let bm25 = Arc::new(TantivyBm25Index::open_or_create(tmp.path().join("doc_bm25")).unwrap());
    let core_client = TestXCoreClient::new("http://127.0.0.1:9");
    let internal_token = "tok-code-kb-e2e".to_string();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ai_base = format!("http://{}", listener.local_addr().unwrap());

    let knowledge = Arc::new(
        KnowledgeService::new(
            kb_store,
            Arc::clone(&gateway),
            bm25,
            tmp.path().join("kb_files"),
            "code-kb-secret",
        )
        .with_code_repo_runtime(
            tmp.path().join("kb_repos"),
            core_client.clone(),
            internal_token.clone(),
            Arc::clone(&store),
            format!("{ai_base}/v1"),
        ),
    );
    let attachments = Arc::new(AttachmentService::new(
        Arc::clone(&store),
        tmp.path().join("att"),
        24,
        String::new(),
        String::new(),
    ));
    let orchestrator = Arc::new(WorkspaceOrchestrator::new(
        Arc::clone(&store),
        Arc::clone(&gateway),
        core_client.clone(),
        Arc::clone(&attachments),
        Arc::clone(&knowledge),
        format!("{ai_base}/v1"),
        internal_token.clone(),
    ));
    let app = build_router(AppState {
        store: Arc::clone(&store),
        gateway,
        orchestrator,
        attachments,
        knowledge: Arc::clone(&knowledge),
        core_client,
        mcp_client: RemoteMcpClient::new(),
        internal_token: internal_token.clone(),
        secret_key: "code-kb-secret".to_string(),
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let as_admin = |rb: reqwest::RequestBuilder| {
        rb.header("X-TestX-Internal-Token", &internal_token)
            .header("X-TestX-User-Id", "u-admin")
            .header("X-TestX-Username", "admin")
            .header("X-TestX-Is-Superuser", "true")
    };

    // 2. 验证内置 `code-kb-strategy` 技能已注册并支持按需加载子手册
    let all_skills = store.list_global_skills().await.unwrap();
    let skill = all_skills
        .into_iter()
        .find(|s| s.slug == "code-kb-strategy")
        .expect("code-kb-strategy skill should be seeded");
    assert!(skill.content.contains("manual-testcase.md"));
    assert!(skill.files.len() >= 6);

    // 3. 创建知识空间 + 代码知识库
    let space_resp: Value = as_admin(client.post(format!("{ai_base}/api/v1/knowledge/spaces")))
        .json(&json!({ "name": "仿真产品线", "description": "代码与测试知识空间" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let space_id = space_resp["item"]["id"].as_str().unwrap().to_string();

    let kb_resp = as_admin(client.post(format!("{ai_base}/api/v1/knowledge/bases")))
        .json(&json!({
            "space_id": space_id,
            "name": "主工程代码库",
            "description": "C++/Qt 客户端 + Web/FastAPI 服务端",
            "kb_kind": "code_repo",
            "code_repo": {
                "repo_url": sample_repo.to_string_lossy().to_string(),
                "branch": "main"
            }
        }))
        .send()
        .await
        .unwrap();
    assert!(
        kb_resp.status().is_success(),
        "create code kb failed: {}",
        kb_resp.text().await.unwrap()
    );
    let kb_wrap: Value = kb_resp.json().await.unwrap();
    let kb = &kb_wrap["item"];
    let kb_id = kb["id"].as_str().unwrap().to_string();
    assert_eq!(kb["kb_kind"].as_str(), Some("code_repo"));

    // 4. 触发首次同步并轮询至 ready
    let sync_start = as_admin(client.post(format!(
        "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/sync"
    )))
    .send()
    .await
    .unwrap();
    assert!(sync_start.status().is_success());

    let mut overview = Value::Null;
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let wrap: Value = as_admin(client.get(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/overview"
        )))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        overview = wrap["overview"].clone();
        let st = overview["repo"]["sync_status"].as_str().unwrap_or("");
        if st == "ready" {
            break;
        }
        assert_ne!(
            st, "failed",
            "code sync failed: {}",
            overview["repo"]["sync_error"]
        );
    }
    assert_eq!(overview["repo"]["sync_status"].as_str(), Some("ready"));
    assert_eq!(
        overview["repo"]["indexed_commit"].as_str(),
        Some(commit1.as_str())
    );
    assert!(overview["repo"]["index_stats"]["files"].as_u64().unwrap() >= 8);
    assert!(overview["repo"]["index_stats"]["symbols"].as_u64().unwrap() >= 5);
    assert!(overview["repo"]["index_stats"]["ui_widgets"].as_u64().unwrap() >= 3);
    assert!(overview["repo"]["index_stats"]["translations"].as_u64().unwrap() >= 4);
    assert!(overview["repo"]["index_stats"]["api_routes"].as_u64().unwrap() >= 1);
    assert!(overview["builtin_stack_hint"]
        .as_str()
        .unwrap()
        .contains("C++/Qt"));

    // 5. 验证目录树与文件列表
    let tree: Value = as_admin(client.get(format!(
        "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/tree"
    )))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let dir_names: Vec<&str> = tree["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["name"].as_str())
        .collect();
    assert!(dir_names.contains(&"src"));
    assert!(dir_names.contains(&"web"));
    assert!(dir_names.contains(&"server"));

    // 6. 验证全部查询模式：i18n / widgets / entries / symbol / hierarchy / callers / api_links / bm25 / grep
    let search = |payload: Value| {
        let req = as_admin(client.post(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/search"
        )))
        .json(&payload);
        async move {
            let wrap = req.send().await.unwrap().json::<Value>().await.unwrap();
            wrap["result"].clone()
        }
    };

    // 6a. 中文翻译反查（i18n）
    let i18n_res = search(json!({ "mode": "i18n", "query": "四面体网格" })).await;
    let i18n_hits = i18n_res["hits"].as_array().unwrap();
    assert!(
        i18n_hits
            .iter()
            .any(|h| h["source_text"].as_str() == Some("Generate Tetrahedral Mesh")),
        "expected translation hit, got {i18n_res}"
    );

    // 6b. UI 控件与参数范围（widgets，涵盖手写 C++ 与 .ui XML）
    let widget_res = search(json!({ "mode": "widgets", "query": "m_sizeSpin" })).await;
    let widget_hits = widget_res["hits"].as_array().unwrap();
    assert!(
        widget_hits.iter().any(|h| {
            h["widget_type"].as_str() == Some("QDoubleSpinBox")
                && h["properties"].to_string().contains("500")
        }),
        "expected QDoubleSpinBox range hit, got {widget_res}"
    );
    let ui_widget_res = search(json!({ "mode": "widgets", "query": "网格增长率" })).await;
    assert!(
        !ui_widget_res["hits"].as_array().unwrap().is_empty(),
        "expected .ui widget with backfilled Chinese label, got {ui_widget_res}"
    );

    // 6c. 入口候选（QtitanRibbon addPage/addGroup/addAction）
    let entry_res = search(json!({ "mode": "entries", "query": "四面体" })).await;
    assert!(
        !entry_res["hits"].as_array().unwrap().is_empty(),
        "expected ribbon entry candidate hit, got {entry_res}"
    );

    // 6d. 符号与类继承树（hierarchy）
    let sym_res = search(json!({ "mode": "symbol", "query": "TetraMeshDialog" })).await;
    assert!(sym_res["hits"]
        .as_array()
        .unwrap()
        .iter()
        .any(|h| h["name"].as_str() == Some("TetraMeshDialog")));

    let hier_res = search(json!({ "mode": "hierarchy", "query": "TetraMeshDialog" })).await;
    let ancestors: Vec<&str> = hier_res["hierarchy"]["ancestors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        ancestors.contains(&"BaseMeshDialog") && ancestors.contains(&"QDialog"),
        "expected transitive ancestors, got {hier_res}"
    );

    // 6e. 信号槽与调用方（callers）
    let caller_res = search(json!({ "mode": "callers", "query": "onApplyClicked" })).await;
    assert!(
        !caller_res["hits"].as_array().unwrap().is_empty(),
        "expected signal-slot caller hit, got {caller_res}"
    );

    // 6f. 前后端 API 路由关联（api_links）
    let api_res = search(json!({ "mode": "api_links", "query": "/api/v1/tasks/execute" })).await;
    assert!(
        !api_res["result"]["backend_routes"].as_array().unwrap().is_empty()
            && !api_res["result"]["frontend_to_backend_links"].as_array().unwrap().is_empty(),
        "expected both backend route and frontend link, got {api_res}"
    );

    // 6g. Tantivy 代码全文 BM25（含中文与驼峰拆分） + ripgrep 正则搜索
    let bm25_res = search(json!({ "mode": "bm25", "query": "TetraMeshDialog" })).await;
    assert!(!bm25_res["hits"].as_array().unwrap().is_empty());

    let grep_res = search(json!({
        "mode": "grep",
        "query": "setRange\\(0\\.01,\\s*\\d+",
        "is_regex": true
    }))
    .await;
    assert!(!grep_res["matches"].as_array().unwrap().is_empty());

    // 7. 源码行段精读与符号大纲
    let src_wrap: Value = as_admin(client.get(format!(
        "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/file?path=src/mesh/MeshDialog.cpp&start_line=1&end_line=20"
    )))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let src_file = &src_wrap["file"];
    assert_eq!(src_file["path"].as_str(), Some("src/mesh/MeshDialog.cpp"));
    assert!(src_file["content"].as_str().unwrap().contains("setRange(0.01, 500.0)"));
    assert!(!src_file["symbols"].as_array().unwrap().is_empty());

    // 8. 手动写入 overview 引导（记录 commit1），再将远端分支推进到 commit2 触发增量同步并验证漂移提示与 code_diff
    let put_guide = as_admin(client.put(format!(
        "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/guides/overview"
    )))
    .json(&json!({
        "title": "主工程总导览",
        "scope_path": "",
        "content": "# 主工程总导览\n- `src/mesh/`：四面体网格参数弹窗与剖分核心\n- `web/` + `server/`：仿真任务执行前后端\n"
    }))
    .send()
    .await
    .unwrap();
    assert!(put_guide.status().is_success());

    // 将源仓库 main 分支快进至 commit2，再次触发同步（走增量更新路径）
    run_git(&sample_repo, &["reset", "--hard", &commit2]);
    let sync2 = as_admin(client.post(format!(
        "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/sync"
    )))
    .send()
    .await
    .unwrap();
    assert!(sync2.status().is_success());

    let mut overview2 = Value::Null;
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let wrap: Value = as_admin(client.get(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/overview"
        )))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        overview2 = wrap["overview"].clone();
        let st = overview2["repo"]["sync_status"].as_str().unwrap_or("");
        if st == "ready" && overview2["repo"]["indexed_commit"].as_str() == Some(commit2.as_str())
        {
            break;
        }
        assert_ne!(st, "failed", "sync2 failed: {}", overview2["repo"]["sync_error"]);
    }
    assert_eq!(
        overview2["repo"]["indexed_commit"].as_str(),
        Some(commit2.as_str())
    );
    // 增量更新后，新上限 1000.0 与新接口 /api/v1/tasks/status 应立即反映在索引中
    let widget_v2 = search(json!({ "mode": "widgets", "query": "m_sizeSpin" })).await;
    assert!(
        widget_v2["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["properties"].to_string().contains("1000")),
        "incremental index should update widget max range to 1000, got {widget_v2}"
    );
    let api_v2 = search(json!({ "mode": "api_links", "query": "/api/v1/tasks/status" })).await;
    assert!(
        !api_v2["result"]["backend_routes"].as_array().unwrap().is_empty(),
        "incremental index should pick up new status route, got {api_v2}"
    );
    // 零 Token 漂移提示应精确识别自 commit1 以来有 2 个文件变更
    assert_eq!(overview2["drift_changed_files"].as_u64(), Some(2));

    // 9. 验证任意版本 Diff（v1.0.0 -> v1.1.0）
    let diff_wrap: Value = as_admin(client.post(format!(
        "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/diff"
    )))
    .json(&json!({
        "base_ref": "v1.0.0",
        "head_ref": "v1.1.0",
        "include_patch": true
    }))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let diff = &diff_wrap["diff"];
    assert_eq!(diff["total_files"].as_u64(), Some(2));
    assert!(diff["patch"].as_str().unwrap().contains("1000.0"));
}

fn sse_chunk(v: Value) -> String {
    format!("data: {}\n\n", v)
}

async fn spawn_mock_router(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn code_kb_subpath_excludes_rbac_and_config_invalidation_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let sample_repo = tmp.path().join("sample-repo");
    let (_commit1, _commit2) = create_sample_git_repo(&sample_repo);

    let store: Arc<dyn AiStore> = Arc::new(MemoryAiStore::new());
    ensure_builtin_skills(&store).await;
    let gateway = Arc::new(ModelGateway::new(Arc::clone(&store), "code-kb-sec-2"));
    let kb_store: Arc<dyn KbStore> = Arc::new(MemoryKbStore::new());
    let bm25 = Arc::new(TantivyBm25Index::open_or_create(tmp.path().join("doc_bm25")).unwrap());
    let core_client = TestXCoreClient::new("http://127.0.0.1:9");
    let internal_token = "tok-code-kb-sec".to_string();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ai_base = format!("http://{}", listener.local_addr().unwrap());

    let knowledge = Arc::new(
        KnowledgeService::new(
            kb_store,
            Arc::clone(&gateway),
            bm25,
            tmp.path().join("kb_files"),
            "code-kb-sec-2",
        )
        .with_code_repo_runtime(
            tmp.path().join("kb_repos"),
            core_client.clone(),
            internal_token.clone(),
            Arc::clone(&store),
            format!("{ai_base}/v1"),
        ),
    );
    let attachments = Arc::new(AttachmentService::new(
        Arc::clone(&store),
        tmp.path().join("att"),
        24,
        String::new(),
        String::new(),
    ));
    let orchestrator = Arc::new(WorkspaceOrchestrator::new(
        Arc::clone(&store),
        Arc::clone(&gateway),
        core_client.clone(),
        Arc::clone(&attachments),
        Arc::clone(&knowledge),
        format!("{ai_base}/v1"),
        internal_token.clone(),
    ));
    let app = build_router(AppState {
        store,
        gateway,
        orchestrator,
        attachments,
        knowledge,
        core_client,
        mcp_client: RemoteMcpClient::new(),
        internal_token: internal_token.clone(),
        secret_key: "code-kb-sec-2".to_string(),
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let as_user = |rb: reqwest::RequestBuilder, uid: &str, uname: &str, is_super: bool| {
        rb.header("X-TestX-Internal-Token", &internal_token)
            .header("X-TestX-User-Id", uid)
            .header("X-TestX-Username", uname)
            .header(
                "X-TestX-Is-Superuser",
                if is_super { "true" } else { "false" },
            )
    };

    // 1. 创建空间与限定 subpath + exclude_globs 的代码知识库
    let space_resp: Value = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/spaces")),
        "u-admin",
        "admin",
        true,
    )
    .json(&json!({ "name": "Monorepo空间" }))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let space_id = space_resp["item"]["id"].as_str().unwrap().to_string();

    let kb_resp: Value = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/bases")),
        "u-admin",
        "admin",
        true,
    )
    .json(&json!({
        "space_id": space_id,
        "name": "仅网格子目录代码库",
        "kb_kind": "code_repo",
        "code_repo": {
            "repo_url": sample_repo.to_string_lossy().to_string(),
            "branch": "main",
            "subpath": "src/mesh",
            "exclude_globs": ["**/BaseDialog.h"]
        }
    }))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let kb_id = kb_resp["item"]["id"].as_str().unwrap().to_string();

    // 授予 u-viewer 只读权限
    let _ = as_user(
        client.put(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/members")),
        "u-admin",
        "admin",
        true,
    )
    .json(&json!({
        "members": [{ "user_id": "u-viewer", "username": "viewer", "role": "viewer" }]
    }))
    .send()
    .await
    .unwrap();

    // 触发同步并等待 ready
    let _ = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/sync")),
        "u-admin",
        "admin",
        true,
    )
    .send()
    .await
    .unwrap();
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let wrap: Value = as_user(
            client.get(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/overview")),
            "u-admin",
            "admin",
            true,
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let st = wrap["overview"]["repo"]["sync_status"].as_str().unwrap_or("");
        if st == "ready" {
            break;
        }
        assert_ne!(st, "failed", "sync failed: {}", wrap["overview"]["repo"]["sync_error"]);
    }

    // 2. 验证 subpath / exclude_globs / 路径穿越硬隔离
    let ok_file = as_user(
        client.get(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/file?path=src/mesh/MeshDialog.cpp"
        )),
        "u-viewer",
        "viewer",
        false,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(ok_file.status(), reqwest::StatusCode::OK);

    let excluded_file = as_user(
        client.get(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/file?path=src/mesh/BaseDialog.h"
        )),
        "u-viewer",
        "viewer",
        false,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(excluded_file.status(), reqwest::StatusCode::BAD_REQUEST);

    let escaped_subpath = as_user(
        client.get(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/file?path=server/api/tasks.py"
        )),
        "u-viewer",
        "viewer",
        false,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(escaped_subpath.status(), reqwest::StatusCode::BAD_REQUEST);

    let traversal = as_user(
        client.get(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/file?path=../../etc/passwd"
        )),
        "u-viewer",
        "viewer",
        false,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(traversal.status(), reqwest::StatusCode::BAD_REQUEST);

    // 3. 验证 code_diff 同样受 subpath 约束
    let diff_out_of_scope = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/diff")),
        "u-viewer",
        "viewer",
        false,
    )
    .json(&json!({ "base_ref": "v1.0.0", "head_ref": "v1.1.0", "paths": ["server/api/tasks.py"] }))
    .send()
    .await
    .unwrap();
    assert_eq!(diff_out_of_scope.status(), reqwest::StatusCode::BAD_REQUEST);

    let diff_scoped: Value = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/diff")),
        "u-viewer",
        "viewer",
        false,
    )
    .json(&json!({ "base_ref": "v1.0.0", "head_ref": "v1.1.0", "include_patch": false }))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    // 只有 src/mesh/MeshDialog.cpp 1 个文件变更（server/api/tasks.py 被 subpath 自动过滤）
    assert_eq!(diff_scoped["diff"]["total_files"].as_u64(), Some(1));

    // 4. 验证三层 RBAC：非成员被拒 403，Viewer 写操作被拒 403
    let outsider_ov = as_user(
        client.get(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/overview")),
        "u-outsider",
        "outsider",
        false,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(outsider_ov.status(), reqwest::StatusCode::FORBIDDEN);

    let viewer_sync = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/sync")),
        "u-viewer",
        "viewer",
        false,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(viewer_sync.status(), reqwest::StatusCode::FORBIDDEN);

    let viewer_guide_put = as_user(
        client.put(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/guides/overview"
        )),
        "u-viewer",
        "viewer",
        false,
    )
    .json(&json!({ "title": "hack", "content": "hack" }))
    .send()
    .await
    .unwrap();
    assert_eq!(viewer_guide_put.status(), reqwest::StatusCode::FORBIDDEN);

    // 5. 验证禁止向代码知识库上传文档，且文档检索命中代码库时返回明确引导提示
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(b"hello".to_vec()).file_name("note.txt"),
    );
    let upload_resp = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/documents")),
        "u-admin",
        "admin",
        true,
    )
    .multipart(form)
    .send()
    .await
    .unwrap();
    assert_eq!(upload_resp.status(), reqwest::StatusCode::BAD_REQUEST);

    let doc_search: Value = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/search")),
        "u-admin",
        "admin",
        true,
    )
    .json(&json!({ "query": "四面体网格", "kb_ids": [kb_id] }))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert!(
        doc_search["result"]["degraded_reason"]
            .as_str()
            .unwrap_or("")
            .contains("code_enter"),
        "expected redirect hint to code_enter, got {doc_search}"
    );

    // 6. 验证修改 subpath/exclude_globs 后自动清除旧 indexed_commit，重新同步后全仓生效
    let upd_resp = as_user(
        client.put(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}")),
        "u-admin",
        "admin",
        true,
    )
    .json(&json!({
        "code_repo": {
            "repo_url": sample_repo.to_string_lossy().to_string(),
            "branch": "main",
            "subpath": "",
            "exclude_globs": []
        }
    }))
    .send()
    .await
    .unwrap();
    assert!(upd_resp.status().is_success());

    let ov_after_upd: Value = as_user(
        client.get(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/overview")),
        "u-admin",
        "admin",
        true,
    )
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(ov_after_upd["overview"]["repo"]["indexed_commit"].as_str(), Some(""));
    assert_eq!(ov_after_upd["overview"]["repo"]["sync_status"].as_str(), Some("idle"));

    // 重新同步后，原先被排除的 server/api/tasks.py 即可正常访问
    let _ = as_user(
        client.post(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/sync")),
        "u-admin",
        "admin",
        true,
    )
    .send()
    .await
    .unwrap();
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let wrap: Value = as_user(
            client.get(format!("{ai_base}/api/v1/knowledge/bases/{kb_id}/code/overview")),
            "u-admin",
            "admin",
            true,
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        if wrap["overview"]["repo"]["sync_status"].as_str() == Some("ready") {
            break;
        }
    }
    let now_readable = as_user(
        client.get(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/file?path=server/api/tasks.py"
        )),
        "u-viewer",
        "viewer",
        false,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(now_readable.status(), reqwest::StatusCode::OK);
}

#[tokio::test]
async fn code_kb_agent_tools_skill_progressive_load_and_evidence_hydration_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let sample_repo = tmp.path().join("agent-repo");
    let (_commit1, _commit2) = create_sample_git_repo(&sample_repo);

    // 1. 准备带动态 kb_id 占位替换的 Mock OpenAI Chat SSE 服务（测试真实 Agent 多轮工具调用闭环）
    let kb_id_slot: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let turn_counter = Arc::new(Mutex::new(0usize));
    let seen_tool_results: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let kb_slot_for_ai = Arc::clone(&kb_id_slot);
    let tc_for_ai = Arc::clone(&turn_counter);
    let seen_for_ai = Arc::clone(&seen_tool_results);

    let mock_ai = spawn_mock_router(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let kb_slot = Arc::clone(&kb_slot_for_ai);
            let tc = Arc::clone(&tc_for_ai);
            let seen = Arc::clone(&seen_for_ai);
            async move {
                if let Some(msgs) = body["messages"].as_array() {
                    let mut guard = seen.lock().unwrap();
                    for m in msgs {
                        if m["role"].as_str() == Some("tool") {
                            if let Some(c) = m["content"].as_str() {
                                if !guard.iter().any(|x| x == c) {
                                    guard.push(c.to_string());
                                }
                            }
                        }
                    }
                }
                let kb_id = kb_slot.lock().unwrap().clone();
                let turn = {
                    let mut c = tc.lock().unwrap();
                    *c += 1;
                    *c
                };
                let sse = match turn {
                    1 => {
                        // Turn 1: 加载 code-kb-strategy 技能 + 子手册 + code_enter
                        let args_enter = json!({ "kb_id": kb_id }).to_string();
                        [
                            sse_chunk(json!({"id":"c1","model":"mock-chat","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[
                                {"index":0,"id":"tc1","type":"function","function":{"name":"load_skill","arguments":"{\"slug\":\"code-kb-strategy\"}"}},
                                {"index":1,"id":"tc2","type":"function","function":{"name":"load_skill","arguments":"{\"slug\":\"code-kb-strategy\",\"file\":\"references/code-qa-and-troubleshooting.md\"}"}},
                                {"index":2,"id":"tc3","type":"function","function":{"name":"code_enter","arguments":args_enter}}
                            ]},"finish_reason":null}]})),
                            sse_chunk(json!({"id":"c1","model":"mock-chat","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":120,"completion_tokens":40}})),
                            "data: [DONE]\n\n".to_string(),
                        ]
                        .concat()
                    }
                    2 => {
                        // Turn 2: 并发调用 code_ui / code_symbol / code_read / code_diff
                        let a_i18n = json!({ "kb_id": kb_id, "mode": "i18n", "query": "四面体网格" }).to_string();
                        let a_hier = json!({ "kb_id": kb_id, "mode": "hierarchy", "query": "TetraMeshDialog" }).to_string();
                        let a_read = json!({ "kb_id": kb_id, "path": "src/mesh/MeshDialog.cpp", "start_line": 1, "end_line": 20 }).to_string();
                        let a_diff = json!({ "kb_id": kb_id, "base_ref": "v1.0.0", "head_ref": "v1.1.0" }).to_string();
                        [
                            sse_chunk(json!({"id":"c2","model":"mock-chat","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[
                                {"index":0,"id":"tc4","type":"function","function":{"name":"code_ui","arguments":a_i18n}},
                                {"index":1,"id":"tc5","type":"function","function":{"name":"code_symbol","arguments":a_hier}},
                                {"index":2,"id":"tc6","type":"function","function":{"name":"code_read","arguments":a_read}},
                                {"index":3,"id":"tc7","type":"function","function":{"name":"code_diff","arguments":a_diff}}
                            ]},"finish_reason":null}]})),
                            sse_chunk(json!({"id":"c2","model":"mock-chat","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":300,"completion_tokens":60}})),
                            "data: [DONE]\n\n".to_string(),
                        ]
                        .concat()
                    }
                    _ => {
                        // Turn 3: 最终回答引用两条代码证据：一条来自 code_read 工具结果，另一条用于验证会话重载动态补全
                        let final_text = format!(
                            "四面体网格弹窗 `TetraMeshDialog` 继承自 `BaseMeshDialog`，新版上限已调至 `1000.0` [MeshDialog.cpp#L1-L20](#evidence:code:{kb_id}:src/mesh/MeshDialog.cpp#L1-L20)，类声明位于 [MeshDialog.h#L7-L20](#evidence:code:{kb_id}:src/mesh/MeshDialog.h#L7-L20)。"
                        );
                        [
                            sse_chunk(json!({"id":"c3","model":"mock-chat","choices":[{"index":0,"delta":{"role":"assistant","content":final_text},"finish_reason":null}]})),
                            sse_chunk(json!({"id":"c3","model":"mock-chat","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":450,"completion_tokens":80}})),
                            "data: [DONE]\n\n".to_string(),
                        ]
                        .concat()
                    }
                };
                (
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    Body::from(sse),
                )
                    .into_response()
            }
        }),
    ))
    .await;

    // 2. 启动完整 testx-ai 实例并创建 Chat 模型 + Code KB + 同步
    let store: Arc<dyn AiStore> = Arc::new(MemoryAiStore::new());
    ensure_builtin_skills(&store).await;
    let gateway = Arc::new(ModelGateway::new(Arc::clone(&store), "code-agent-sec"));
    let kb_store: Arc<dyn KbStore> = Arc::new(MemoryKbStore::new());
    let bm25 = Arc::new(TantivyBm25Index::open_or_create(tmp.path().join("doc_bm25")).unwrap());
    let core_client = TestXCoreClient::new("http://127.0.0.1:9");
    let internal_token = "tok-code-agent".to_string();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ai_base = format!("http://{}", listener.local_addr().unwrap());

    let knowledge = Arc::new(
        KnowledgeService::new(
            kb_store,
            Arc::clone(&gateway),
            bm25,
            tmp.path().join("kb_files"),
            "code-agent-sec",
        )
        .with_code_repo_runtime(
            tmp.path().join("kb_repos"),
            core_client.clone(),
            internal_token.clone(),
            Arc::clone(&store),
            format!("{ai_base}/v1"),
        ),
    );
    let attachments = Arc::new(AttachmentService::new(
        Arc::clone(&store),
        tmp.path().join("att"),
        24,
        String::new(),
        String::new(),
    ));
    let orchestrator = Arc::new(WorkspaceOrchestrator::new(
        Arc::clone(&store),
        Arc::clone(&gateway),
        core_client.clone(),
        Arc::clone(&attachments),
        Arc::clone(&knowledge),
        format!("{ai_base}/v1"),
        internal_token.clone(),
    ));
    let app = build_router(AppState {
        store,
        gateway,
        orchestrator,
        attachments,
        knowledge,
        core_client,
        mcp_client: RemoteMcpClient::new(),
        internal_token: internal_token.clone(),
        secret_key: "code-agent-sec".to_string(),
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let as_admin = |rb: reqwest::RequestBuilder| {
        rb.header("X-TestX-Internal-Token", &internal_token)
            .header("X-TestX-User-Id", "u-admin")
            .header("X-TestX-Username", "admin")
            .header("X-TestX-Is-Superuser", "true")
    };

    let _ = as_admin(client.post(format!("{ai_base}/api/v1/ai/admin/models")))
        .json(&json!({
            "name": "Mock-Code-Chat",
            "provider": "openai",
            "model_type": "chat",
            "model_id": "mock-chat",
            "base_url": format!("{mock_ai}/v1"),
            "is_default": true
        }))
        .send()
        .await
        .unwrap();

    let sp: Value = as_admin(client.post(format!("{ai_base}/api/v1/knowledge/spaces")))
        .json(&json!({ "name": "研发代码空间" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let space_id = sp["item"]["id"].as_str().unwrap().to_string();

    let kb: Value = as_admin(client.post(format!("{ai_base}/api/v1/knowledge/bases")))
        .json(&json!({
            "space_id": space_id,
            "name": "核心仿真源码",
            "kb_kind": "code_repo",
            "code_repo": {
                "repo_url": sample_repo.to_string_lossy().to_string(),
                "branch": "main"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let kb_id = kb["item"]["id"].as_str().unwrap().to_string();
    *kb_id_slot.lock().unwrap() = kb_id.clone();

    let _ = as_admin(client.post(format!(
        "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/sync"
    )))
    .send()
    .await
    .unwrap();
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let wrap: Value = as_admin(client.get(format!(
            "{ai_base}/api/v1/knowledge/bases/{kb_id}/code/overview"
        )))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        if wrap["overview"]["repo"]["sync_status"].as_str() == Some("ready") {
            break;
        }
    }

    // 3. 创建真实工作台会话，附带 code_paths 范围发问，跑完整 Agent 多轮工具调用闭环
    let sess: Value = as_admin(client.post(format!("{ai_base}/api/v1/ai/workspace/sessions")))
        .json(&json!({ "title": "代码查码闭环测试" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let session_id = sess["id"]
        .as_str()
        .or_else(|| sess["item"]["id"].as_str())
        .or_else(|| sess["session"]["id"].as_str())
        .unwrap_or_else(|| panic!("unexpected create session response: {sess}"))
        .to_string();

    let prompt_resp = as_admin(client.post(format!(
        "{ai_base}/api/v1/ai/workspace/sessions/{session_id}/prompt"
    )))
    .json(&json!({
        "text": "帮我从代码角度查一下四面体网格尺寸上限以及 v1.0.0 到 v1.1.0 的改动",
        "knowledge_scope": {
            "kb_ids": [kb_id],
            "code_paths": [{ "kb_id": kb_id, "path": "src/mesh", "is_dir": true }],
            "labels": ["代码：核心仿真源码/src/mesh"]
        }
    }))
    .send()
    .await
    .unwrap();
    assert!(prompt_resp.status().is_success());

    // 轮询等待会话运行结束（3 轮对话含全部工具结果与最终回复）
    let mut detail = Value::Null;
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        detail = as_admin(client.get(format!(
            "{ai_base}/api/v1/ai/workspace/sessions/{session_id}"
        )))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let has_final_assistant = detail["messages"]
            .as_array()
            .is_some_and(|arr| {
                arr.iter().any(|m| {
                    m["role"].as_str() == Some("assistant")
                        && m["text"]
                            .as_str()
                            .is_some_and(|t| t.contains("#evidence:code:"))
                })
            });
        if detail["running"].as_bool() == Some(false) && has_final_assistant {
            break;
        }
    }
    assert_eq!(detail["running"].as_bool(), Some(false));

    // 4. 校验每类工具真实返回值都已喂回 LLM
    let tool_outputs = seen_tool_results.lock().unwrap().join("\n---\n");
    assert!(
        tool_outputs.contains("manual-testcase.md"),
        "load_skill(code-kb-strategy) should return index"
    );
    assert!(
        tool_outputs.contains("#evidence:code:"),
        "references/code-qa-triage.md & code_read should mention code evidence"
    );
    assert!(
        tool_outputs.contains("Generate Tetrahedral Mesh"),
        "code_ui(i18n) should return English source"
    );
    assert!(
        tool_outputs.contains("BaseMeshDialog"),
        "code_symbol(hierarchy) should return parent class"
    );
    assert!(
        tool_outputs.contains("1000.0"),
        "code_read & code_diff should return updated range 1000.0"
    );

    // 5. 校验会话详情 evidences 同时包含工具签发的 code 证据 + 正文动态权限补全的 code 证据
    let ev_read_key = format!("code:{kb_id}:src/mesh/MeshDialog.cpp#L1-L20");
    let ev_hydrated_key = format!("code:{kb_id}:src/mesh/MeshDialog.h#L7-L20");
    let ev_map = detail["evidences"].as_object().expect("evidences object");
    assert!(
        ev_map.contains_key(&ev_read_key),
        "missing direct code_read evidence {ev_read_key}, got {:?}, messages={}",
        ev_map.keys().collect::<Vec<_>>(),
        serde_json::to_string_pretty(&detail["messages"]).unwrap_or_default()
    );
    assert!(
        ev_map.contains_key(&ev_hydrated_key),
        "missing dynamically hydrated code evidence {ev_hydrated_key}, got {:?}",
        ev_map.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        ev_map[&ev_hydrated_key]["file_name"].as_str(),
        Some("MeshDialog.h")
    );
    assert_eq!(ev_map[&ev_hydrated_key]["chunk_index"].as_i64(), Some(7));
    assert_eq!(ev_map[&ev_hydrated_key]["page_no"].as_i64(), Some(20));

    // 6. 校验用户消息保留了 @代码路径 的 context_tags 且剥离了内部 XML 块
    let user_msg = detail["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"].as_str() == Some("user"))
        .unwrap();
    assert!(!user_msg["text"].as_str().unwrap().contains("<testx-knowledge-scope>"));
    assert!(user_msg["context_tags"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["label"].as_str() == Some("代码：核心仿真源码/src/mesh")));
}

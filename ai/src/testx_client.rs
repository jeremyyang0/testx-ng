//! 回调 `testx-ng` 内核的 HTTP 客户端（透传当前用户短期委托 JWT，实时继承 Casbin RBAC）。

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone)]
pub struct TestXCoreClient {
    base_url: String,
    http: reqwest::Client,
}

impl TestXCoreClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(3615))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http,
        }
    }

    fn apply_headers(
        &self,
        mut rb: reqwest::RequestBuilder,
        delegated_auth: Option<&str>,
    ) -> reqwest::RequestBuilder {
        rb = rb.header("X-Command-Source", "ai");
        if let Some(auth) = delegated_auth {
            let trimmed = auth.trim();
            if !trimmed.is_empty() {
                rb = rb.header(AUTHORIZATION, trimmed);
            }
        }
        rb
    }

    async fn decode_response(resp: reqwest::Response) -> Result<Value, (u16, String)> {
        let code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if (200..300).contains(&code) {
            let val =
                serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "raw": text }));
            Ok(val)
        } else {
            let detail = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("detail")
                        .or_else(|| v.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| text.trim().chars().take(400).collect());
            Err((
                code,
                if detail.is_empty() {
                    format!("HTTP {code}")
                } else {
                    detail
                },
            ))
        }
    }

    pub async fn get_machine(
        &self,
        auth: Option<&str>,
        machine_code: &str,
    ) -> Result<Value, (u16, String)> {
        let code = machine_code.trim();
        let url = format!("{}/api/v1/machines/{}", self.base_url, code);
        let resp = self
            .apply_headers(self.http.get(&url), auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    /// 列出目标测试机指定目录的直接子项（经 testx-ng 代理至 PZAgent `/api/v1/agent/files/list`，继承用户 RBAC）。
    pub async fn list_machine_files(
        &self,
        auth: Option<&str>,
        machine_code: &str,
        path: Option<&str>,
    ) -> Result<Value, (u16, String)> {
        let code = machine_code.trim();
        let url = format!("{}/api/v1/machines/{}/files/list", self.base_url, code);
        let mut req = self.apply_headers(self.http.get(&url), auth);
        if let Some(p) = path.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.query(&[("path", p)]);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    /// 读取目标测试机文本文件切片（经 testx-ng 代理至 PZAgent `/api/v1/agent/files/read`，仅只读文本、绝不执行）。
    pub async fn read_machine_file(
        &self,
        auth: Option<&str>,
        machine_code: &str,
        path: &str,
        offset_line: Option<usize>,
        limit_lines: Option<usize>,
        max_bytes: Option<usize>,
    ) -> Result<Value, (u16, String)> {
        let code = machine_code.trim();
        let url = format!("{}/api/v1/machines/{}/files/read", self.base_url, code);
        let mut q: Vec<(&str, String)> = vec![("path", path.to_string())];
        if let Some(off) = offset_line {
            q.push(("offset_line", off.to_string()));
        }
        if let Some(lim) = limit_lines {
            q.push(("limit_lines", lim.to_string()));
        }
        if let Some(mb) = max_bytes {
            q.push(("max_bytes", mb.to_string()));
        }
        let resp = self
            .apply_headers(self.http.get(&url).query(&q), auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn search_commands(
        &self,
        auth: Option<&str>,
        keyword: &str,
        domain: &str,
        mode: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/api/v1/commands", self.base_url);
        let mut q = Vec::new();
        if !keyword.trim().is_empty() {
            q.push(("keyword", keyword.trim().to_string()));
        }
        if !domain.trim().is_empty() {
            q.push(("domain", domain.trim().to_string()));
        }
        if !mode.trim().is_empty() {
            q.push(("mode", mode.trim().to_string()));
        }
        let resp = self
            .apply_headers(self.http.get(&url).query(&q), auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn describe_command(
        &self,
        auth: Option<&str>,
        command_id: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/api/v1/commands/{}", self.base_url, command_id.trim());
        let resp = self
            .apply_headers(self.http.get(&url), auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn draft_command_form(
        &self,
        auth: Option<&str>,
        command_id: &str,
        values: &Value,
    ) -> Result<Value, (u16, String)> {
        let url = format!(
            "{}/api/v1/commands/{}/draft",
            self.base_url,
            command_id.trim()
        );
        let resp = self
            .apply_headers(
                self.http
                    .post(&url)
                    .header(CONTENT_TYPE, "application/json")
                    .json(&json!({ "values": values, "precheck": false })),
                auth,
            )
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn execute_command(
        &self,
        auth: Option<&str>,
        command_id: &str,
        payload: &Value,
    ) -> Result<Value, (u16, String)> {
        let url = format!(
            "{}/api/v1/commands/{}/execute",
            self.base_url,
            command_id.trim()
        );
        let resp = self
            .apply_headers(
                self.http
                    .post(&url)
                    .header(CONTENT_TYPE, "application/json")
                    .json(&json!({ "payload": payload })),
                auth,
            )
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    /// Bypass 模式下免审批直接校验并执行写命令（走动态表单校验与默认值补全，不生成审批卡片/草稿）。
    pub async fn submit_command_form(
        &self,
        auth: Option<&str>,
        command_id: &str,
        values: &Value,
    ) -> Result<Value, (u16, String)> {
        self.submit_command_form_with_session(auth, None, command_id, values)
            .await
    }

    /// Bypass 模式下免审批执行写命令，并透传 `X-AI-Session-Id` 供平台绑定排障机会话占用租约。
    pub async fn submit_command_form_with_session(
        &self,
        auth: Option<&str>,
        session_id: Option<&str>,
        command_id: &str,
        values: &Value,
    ) -> Result<Value, (u16, String)> {
        let url = format!(
            "{}/api/v1/commands/{}/submit",
            self.base_url,
            command_id.trim()
        );
        let mut rb = self.apply_headers(
            self.http
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .json(&json!({ "values": values })),
            auth,
        );
        if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
            rb = rb.header("X-AI-Session-Id", sid);
        }
        let resp = rb
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        let code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if (200..300).contains(&code) {
            let val =
                serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "raw": text }));
            Ok(val)
        } else {
            let parsed = serde_json::from_str::<Value>(&text).ok();
            let mut detail = parsed
                .as_ref()
                .and_then(|v| {
                    v.get("detail")
                        .or_else(|| v.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| text.trim().chars().take(400).collect());
            if let Some(fe) = parsed
                .as_ref()
                .and_then(|v| v.get("field_errors"))
                .and_then(Value::as_object)
            {
                if !fe.is_empty() {
                    let parts: Vec<String> = fe
                        .iter()
                        .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or(&v.to_string())))
                        .collect();
                    if detail.is_empty() {
                        detail = parts.join("；");
                    } else {
                        detail.push('（');
                        detail.push_str(&parts.join("；"));
                        detail.push('）');
                    }
                }
            }
            Err((
                code,
                if detail.is_empty() {
                    format!("HTTP {code}")
                } else {
                    detail
                },
            ))
        }
    }

    pub async fn create_action_draft(
        &self,
        auth: Option<&str>,
        body: &Value,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/api/v1/commands/actions/draft", self.base_url);
        let resp = self
            .apply_headers(
                self.http
                    .post(&url)
                    .header(CONTENT_TYPE, "application/json")
                    .json(body),
                auth,
            )
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn resolve_action_form(
        &self,
        auth: Option<&str>,
        audit_id: &str,
        values: &Value,
    ) -> Result<Value, (u16, String)> {
        let url = format!(
            "{}/api/v1/commands/actions/{}/resolve",
            self.base_url, audit_id
        );
        let resp = self
            .apply_headers(
                self.http
                    .post(&url)
                    .header(CONTENT_TYPE, "application/json")
                    .json(&json!({ "values": values })),
                auth,
            )
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn confirm_action_audit_with_errors(
        &self,
        auth: Option<&str>,
        audit_id: &str,
        body: &Value,
    ) -> Result<Value, (u16, String, Option<Value>)> {
        let url = format!(
            "{}/api/v1/commands/actions/{}/confirm",
            self.base_url, audit_id
        );
        let resp = self
            .apply_headers(
                self.http
                    .post(&url)
                    .header(CONTENT_TYPE, "application/json")
                    .json(body),
                auth,
            )
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}"), None))?;
        let code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if (200..300).contains(&code) {
            let val =
                serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "raw": text }));
            Ok(val)
        } else {
            let parsed = serde_json::from_str::<Value>(&text).ok();
            let detail = parsed
                .as_ref()
                .and_then(|v| {
                    v.get("detail")
                        .or_else(|| v.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| text.trim().chars().take(400).collect());
            let field_errors = parsed.and_then(|v| v.get("field_errors").cloned());
            Err((
                code,
                if detail.is_empty() {
                    format!("HTTP {code}")
                } else {
                    detail
                },
                field_errors,
            ))
        }
    }

    pub async fn confirm_action_audit(
        &self,
        auth: Option<&str>,
        audit_id: &str,
        body: &Value,
    ) -> Result<Value, (u16, String)> {
        let url = format!(
            "{}/api/v1/commands/actions/{}/confirm",
            self.base_url, audit_id
        );
        let resp = self
            .apply_headers(
                self.http
                    .post(&url)
                    .header(CONTENT_TYPE, "application/json")
                    .json(body),
                auth,
            )
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn get_action_audit(
        &self,
        auth: Option<&str>,
        audit_id: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/api/v1/commands/actions/{}", self.base_url, audit_id);
        let resp = self
            .apply_headers(self.http.get(&url), auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn retry_failed_action_audit(
        &self,
        auth: Option<&str>,
        audit_id: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!(
            "{}/api/v1/commands/actions/{}/retry-failed",
            self.base_url, audit_id
        );
        let resp = self
            .apply_headers(self.http.post(&url), auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn cancel_action_audit(
        &self,
        auth: Option<&str>,
        audit_id: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!(
            "{}/api/v1/commands/actions/{}/cancel",
            self.base_url, audit_id
        );
        let resp = self
            .apply_headers(self.http.post(&url), auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn list_session_audits(
        &self,
        auth: Option<&str>,
        session_id: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/api/v1/commands/actions", self.base_url);
        let resp = self
            .apply_headers(
                self.http.get(&url).query(&[
                    ("session_id", session_id.to_string()),
                    ("approval_only", "true".to_string()),
                    ("limit", "200".to_string()),
                ]),
                auth,
            )
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn analytics_meta(
        &self,
        auth: Option<&str>,
        dataset: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/api/v1/analytics/semantic/meta", self.base_url);
        let mut req = self.http.get(&url);
        if !dataset.trim().is_empty() {
            req = req.query(&[("dataset", dataset.trim().to_string())]);
        }
        let resp = self
            .apply_headers(req, auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn analytics_query(
        &self,
        auth: Option<&str>,
        body: &Value,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/api/v1/analytics/semantic/query", self.base_url);
        let resp = self
            .apply_headers(
                self.http
                    .post(&url)
                    .header(CONTENT_TYPE, "application/json")
                    .json(body),
                auth,
            )
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    pub async fn search_users(
        &self,
        auth: Option<&str>,
        keyword: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/api/v1/auth/users/search", self.base_url);
        let mut req = self.http.get(&url);
        if !keyword.trim().is_empty() {
            req = req.query(&[("keyword", keyword.trim().to_string())]);
        }
        let resp = self
            .apply_headers(req, auth)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    /// 调用 `testx-ng` 内部受控接口解析 Git 凭据（仅限 `X-TestX-Internal-Token`，不经浏览器暴露）。
    pub async fn resolve_git_credential(
        &self,
        internal_token: &str,
        repo_url: &str,
        git_credential_id: &str,
        project_id: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/internal/ai/git/resolve-credential", self.base_url);
        let resp = self
            .http
            .post(&url)
            .header("X-TestX-Internal-Token", internal_token)
            .header(CONTENT_TYPE, "application/json")
            .json(&json!({
                "repo_url": repo_url,
                "git_credential_id": git_credential_id,
                "project_id": project_id,
            }))
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    /// 调用 `testx-ng` 内部接口查询任意仓库远端分支列表（自动复用平台 Git 凭据）。
    pub async fn query_git_branches(
        &self,
        internal_token: &str,
        repo_url: &str,
        git_credential_id: &str,
        project_id: &str,
    ) -> Result<Value, (u16, String)> {
        let url = format!("{}/internal/ai/git/branches", self.base_url);
        let resp = self
            .http
            .post(&url)
            .header("X-TestX-Internal-Token", internal_token)
            .header(CONTENT_TYPE, "application/json")
            .json(&json!({
                "repo_url": repo_url,
                "git_credential_id": git_credential_id,
                "project_id": project_id,
            }))
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    /// 获取已配置代码仓库的 TestX 项目列表（供代码知识库一键导入）。
    pub async fn list_git_projects(&self, internal_token: &str) -> Result<Value, (u16, String)> {
        let url = format!("{}/internal/ai/git/projects", self.base_url);
        let resp = self
            .http
            .get(&url)
            .header("X-TestX-Internal-Token", internal_token)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }

    /// 获取平台 Git 凭据元信息列表（不含密钥，供代码知识库绑定选择）。
    pub async fn list_git_credentials(&self, internal_token: &str) -> Result<Value, (u16, String)> {
        let url = format!("{}/internal/ai/git/credentials", self.base_url);
        let resp = self
            .http
            .get(&url)
            .header("X-TestX-Internal-Token", internal_token)
            .send()
            .await
            .map_err(|e| (502, format!("连接 testx-ng 失败: {e}")))?;
        Self::decode_response(resp).await
    }
}

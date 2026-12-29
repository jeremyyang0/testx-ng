use chrono::Utc;
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::Sha256;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;
use uuid::Uuid;

use crate::domain;
use crate::hci::ensure_rustls_provider;
use crate::service::{ServiceError, ServiceResult};
use crate::store::Store;

type HmacSha256 = Hmac<Sha256>;

/// NotifierService 在任务进入终态时异步发送多通道通知（Webhook / 飞书 / 钉钉 / 企微）。
pub struct NotifierService {
    repo: Arc<dyn Store>,
    http_client: reqwest::Client,
    public_base: String,
}

impl NotifierService {
    pub fn new(repo: Arc<dyn Store>, public_base: &str) -> Self {
        ensure_rustls_provider();
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            repo,
            http_client,
            public_base: public_base.trim_end_matches('/').to_string(),
        }
    }

    pub async fn create(
        &self,
        mut hook: domain::NotificationWebhook,
    ) -> ServiceResult<domain::NotificationWebhook> {
        hook.name = hook.name.trim().to_string();
        hook.url = hook.url.trim().to_string();
        hook.channel = hook.channel.trim().to_ascii_lowercase();
        if hook.name.is_empty() || hook.url.is_empty() {
            return Err(ServiceError::InvalidInput(
                "通知名称和回调地址不能为空".to_string(),
            ));
        }
        if hook.channel.is_empty() {
            hook.channel = "webhook".to_string();
        }
        if hook.events.is_empty() {
            hook.events = vec![
                "failed".to_string(),
                "error".to_string(),
                "completed".to_string(),
            ];
        }
        hook.id = Uuid::new_v4().to_string();
        Ok(self.repo.create_webhook(hook).await?)
    }

    pub async fn update(
        &self,
        mut hook: domain::NotificationWebhook,
    ) -> ServiceResult<domain::NotificationWebhook> {
        hook.name = hook.name.trim().to_string();
        hook.url = hook.url.trim().to_string();
        if hook.name.is_empty() || hook.url.is_empty() {
            return Err(ServiceError::InvalidInput(
                "通知名称和回调地址不能为空".to_string(),
            ));
        }
        Ok(self.repo.update_webhook(hook).await?)
    }

    pub async fn list(&self) -> ServiceResult<Vec<domain::NotificationWebhook>> {
        Ok(self.repo.list_webhooks().await?)
    }

    pub async fn delete(&self, id: &str) -> ServiceResult<()> {
        Ok(self.repo.delete_webhook(id).await?)
    }

    /// 向指定 Webhook 立即发送一条测试消息并同步返回结果。
    pub async fn send_test(&self, id: &str) -> ServiceResult<()> {
        let hook = self.repo.get_webhook(id).await?;
        let sample = domain::Task {
            id: "test-ping".to_string(),
            name: "TestX NG 通知连通性测试".to_string(),
            framework_name: "system".to_string(),
            status: "completed".to_string(),
            result: "passed".to_string(),
            summary: "这是一条来自 TestX NG 的测试通知消息。".to_string(),
            ..Default::default()
        };
        self.deliver(&hook, &sample).await
    }

    /// 异步匹配并推送所有订阅该任务终态的活跃 Webhook。
    pub async fn notify_task_terminal(self: &Arc<Self>, task: domain::Task) {
        if !domain::is_terminal_task_status(&task.status) {
            return;
        }
        let Ok(hooks) = self.repo.list_webhooks().await else {
            return;
        };
        for hook in hooks {
            if !hook.is_active {
                continue;
            }
            if !hook.project_id.trim().is_empty() && hook.project_id != task.project_id {
                continue;
            }
            if !matches_webhook_event(&hook.events, &task) {
                continue;
            }
            let me = Arc::clone(self);
            let task_clone = task.clone();
            tokio::spawn(async move {
                if let Err(err) = me.deliver(&hook, &task_clone).await {
                    warn!(
                        webhook_id = %hook.id,
                        channel = %hook.channel,
                        task_id = %task_clone.id,
                        error = %err,
                        "发送任务终态通知失败"
                    );
                }
            });
        }
    }

    async fn deliver(
        &self,
        hook: &domain::NotificationWebhook,
        task: &domain::Task,
    ) -> ServiceResult<()> {
        let detail_url = if self.public_base.is_empty() {
            String::new()
        } else {
            format!("{}/test/execution/{}", self.public_base, task.id)
        };
        let pass_rate = domain::optional_case_pass_rate(
            task.total_cases,
            task.passed_cases,
            task.skipped_cases,
        );
        let title = if let Some(rate) = pass_rate {
            format!("[TestX NG] {} ({} · 通过率 {:.1}%)", task.name, task.status, rate)
        } else if task.result.is_empty() || task.result == task.status {
            format!("[TestX NG] {} ({})", task.name, task.status)
        } else {
            format!("[TestX NG] {} ({}/{})", task.name, task.status, task.result)
        };
        let case_line = if let Some(rate) = pass_rate {
            format!(
                "框架: {} | 通过率: {:.1}% | 进度: {}% | 用例: {} 通过 / {} 失败 / {} 错误 / {} 跳过 (共 {})",
                task.framework_name,
                rate,
                task.progress,
                task.passed_cases,
                task.failed_cases,
                task.error_cases,
                task.skipped_cases,
                task.total_cases
            )
        } else {
            format!(
                "框架: {} | 进度: {}% | 用例: {} 通过 / {} 失败 / {} 错误 / {} 跳过 (共 {})",
                task.framework_name,
                task.progress,
                task.passed_cases,
                task.failed_cases,
                task.error_cases,
                task.skipped_cases,
                task.total_cases
            )
        };
        let mut lines = vec![title, case_line];
        if !task.summary.is_empty() {
            lines.push(format!("摘要: {}", task.summary));
        }
        if !task.error_message.is_empty() {
            lines.push(format!("错误: {}", task.error_message));
        }
        if !task.result_url.is_empty() {
            lines.push(format!("报告: {}", task.result_url));
        }
        if !detail_url.is_empty() {
            lines.push(format!("详情: {}", detail_url));
        }
        let text_body = lines.join("\n");

        let payload = match hook.channel.to_ascii_lowercase().as_str() {
            "feishu" => json!({
                "msg_type": "text",
                "content": { "text": text_body }
            }),
            "dingtalk" => json!({
                "msgtype": "text",
                "text": { "content": text_body }
            }),
            "wecom" => json!({
                "msgtype": "markdown",
                "markdown": { "content": text_body }
            }),
            _ => json!({
                "event": "task.terminal",
                "task_id": task.id,
                "name": task.name,
                "project_id": task.project_id,
                "framework": task.framework_name,
                "status": task.status,
                "result": task.result,
                "summary": task.summary,
                "error": task.error_message,
                "result_url": task.result_url,
                "detail_url": detail_url,
                "counts": {
                    "total": task.total_cases,
                    "passed": task.passed_cases,
                    "failed": task.failed_cases,
                    "error": task.error_cases,
                    "skipped": task.skipped_cases,
                    "pass_rate": pass_rate,
                },
                "timestamp": Utc::now().to_rfc3339(),
            }),
        };

        let raw = serde_json::to_vec(&payload)
            .map_err(|e| ServiceError::Internal(format!("序列化通知报文失败: {e}")))?;
        let mut req = self
            .http_client
            .post(&hook.url)
            .header("Content-Type", "application/json")
            .body(raw.clone());
        if !hook.secret.trim().is_empty() {
            let mut mac = HmacSha256::new_from_slice(hook.secret.as_bytes())
                .map_err(|e| ServiceError::Internal(format!("HMAC 初始化失败: {e}")))?;
            mac.update(&raw);
            let sig = hex::encode(mac.finalize().into_bytes());
            req = req.header("X-TestX-Signature", format!("sha256={sig}"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| ServiceError::Internal(format!("发送 Webhook 请求失败: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let msg = resp.text().await.unwrap_or_default();
            let short: String = msg.trim().chars().take(512).collect();
            return Err(ServiceError::Internal(format!(
                "HTTP {}: {}",
                status.as_u16(),
                short
            )));
        }
        Ok(())
    }
}

fn matches_webhook_event(events: &[String], task: &domain::Task) -> bool {
    if events.is_empty() {
        return true;
    }
    for ev in events {
        let e = ev.trim().to_ascii_lowercase();
        if e == "*" || e == task.status || (!task.result.is_empty() && e == task.result) {
            return true;
        }
    }
    false
}

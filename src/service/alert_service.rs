use async_trait::async_trait;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

use crate::domain;
use crate::hci::AlertRaiser;
use crate::service::ServiceResult;
use crate::store::Store;

/// AlertService 负责站内系统告警的去重落库、查询与已处理流转。
pub struct AlertService {
    repo: Arc<dyn Store>,
}

impl AlertService {
    pub fn new(repo: Arc<dyn Store>) -> Self {
        Self { repo }
    }

    /// 触发或刷新一条同指纹 open 态告警（指纹非空时若存在未处理告警则原地更新避免刷屏）。
    pub async fn raise(
        &self,
        level: &str,
        source: &str,
        fingerprint: &str,
        title: &str,
        message: &str,
        payload: BTreeMap<String, Value>,
    ) -> ServiceResult<domain::SystemAlert> {
        let lvl = match level.trim().to_ascii_lowercase().as_str() {
            domain::ALERT_LEVEL_INFO => domain::ALERT_LEVEL_INFO,
            domain::ALERT_LEVEL_WARNING => domain::ALERT_LEVEL_WARNING,
            domain::ALERT_LEVEL_ERROR => domain::ALERT_LEVEL_ERROR,
            domain::ALERT_LEVEL_CRITICAL => domain::ALERT_LEVEL_CRITICAL,
            _ => domain::ALERT_LEVEL_WARNING,
        };
        let src = source.trim();
        let src = if src.is_empty() { "system" } else { src };
        let alert = domain::SystemAlert {
            id: Uuid::new_v4().to_string(),
            level: lvl.to_string(),
            status: domain::ALERT_STATUS_OPEN.to_string(),
            source: src.to_string(),
            fingerprint: fingerprint.trim().to_string(),
            title: title.trim().to_string(),
            message: message.trim().to_string(),
            payload,
            ..Default::default()
        };
        Ok(self.repo.upsert_system_alert(alert).await?)
    }

    pub async fn list(
        &self,
        status: &str,
        source: &str,
        limit: usize,
    ) -> ServiceResult<Vec<domain::SystemAlert>> {
        let limit = if limit == 0 || limit > 200 { 50 } else { limit };
        Ok(self
            .repo
            .list_system_alerts(&status.trim().to_ascii_lowercase(), source.trim(), limit)
            .await?)
    }

    pub async fn count_open(&self) -> ServiceResult<usize> {
        Ok(self.repo.count_open_system_alerts().await?)
    }

    pub async fn resolve(
        &self,
        id: &str,
        resolved_by: &str,
    ) -> ServiceResult<domain::SystemAlert> {
        Ok(self
            .repo
            .resolve_system_alert(id.trim(), resolved_by.trim())
            .await?)
    }

    pub async fn resolve_batch(&self, ids: &[String], resolved_by: &str) -> ServiceResult<usize> {
        Ok(self
            .repo
            .resolve_system_alerts_batch(ids, resolved_by.trim())
            .await?)
    }

    pub async fn resolve_by_fingerprint(
        &self,
        fingerprint: &str,
        resolved_by: &str,
    ) -> ServiceResult<()> {
        let fp = fingerprint.trim();
        if fp.is_empty() {
            return Ok(());
        }
        let alerts = self
            .repo
            .list_system_alerts(domain::ALERT_STATUS_OPEN, "", 200)
            .await?;
        let ids: Vec<String> = alerts
            .into_iter()
            .filter(|a| a.fingerprint == fp)
            .map(|a| a.id)
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let _ = self
            .repo
            .resolve_system_alerts_batch(&ids, resolved_by.trim())
            .await?;
        Ok(())
    }
}

#[async_trait]
impl AlertRaiser for AlertService {
    async fn raise(
        &self,
        level: &str,
        source: &str,
        fingerprint: &str,
        title: &str,
        message: &str,
        payload: BTreeMap<String, Value>,
    ) -> anyhow::Result<domain::SystemAlert> {
        AlertService::raise(self, level, source, fingerprint, title, message, payload)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    async fn resolve_by_fingerprint(
        &self,
        fingerprint: &str,
        resolved_by: &str,
    ) -> anyhow::Result<()> {
        AlertService::resolve_by_fingerprint(self, fingerprint, resolved_by)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

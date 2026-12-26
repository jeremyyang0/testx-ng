use chrono::Utc;
use std::collections::HashMap;
use uuid::Uuid;

use crate::domain::RequestIdentity;
use crate::knowledge::domain::*;

use super::{
    CreateBaseInput, CreateSpaceInput, KbError, KbResult, KnowledgeService, UpdateBaseInput,
    UpdateSpaceInput,
};

impl KnowledgeService {
    pub async fn effective_space_role(
        &self,
        id: &RequestIdentity,
        space_id: &str,
    ) -> KbResult<Option<KbRole>> {
        if id.is_superuser {
            return Ok(Some(KbRole::Admin));
        }
        let roles = self
            .store
            .list_user_space_roles(&id.user_id)
            .await
            .map_err(KbError::from_store)?;
        Ok(roles.get(space_id).copied())
    }

    pub async fn effective_kb_role(
        &self,
        id: &RequestIdentity,
        base: &KbBaseRecord,
    ) -> KbResult<Option<KbRole>> {
        if id.is_superuser {
            return Ok(Some(KbRole::Admin));
        }
        let s_roles = self
            .store
            .list_user_space_roles(&id.user_id)
            .await
            .map_err(KbError::from_store)?;
        let b_roles = self
            .store
            .list_user_base_roles(&id.user_id)
            .await
            .map_err(KbError::from_store)?;
        Ok(max_role(
            s_roles.get(&base.space_id).copied(),
            b_roles.get(&base.id).copied(),
        ))
    }

    pub async fn require_space_role(
        &self,
        id: &RequestIdentity,
        space_id: &str,
        min_role: KbRole,
    ) -> KbResult<(KbSpaceRecord, KbRole)> {
        let space = self
            .store
            .get_space(space_id)
            .await
            .map_err(KbError::from_store)?;
        let role = self
            .effective_space_role(id, space_id)
            .await?
            .ok_or_else(|| KbError::Forbidden("无权访问该知识空间".to_string()))?;
        if role < min_role {
            return Err(KbError::Forbidden("需要该知识空间的管理员权限".to_string()));
        }
        Ok((space, role))
    }

    pub async fn require_kb_role(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        min_role: KbRole,
    ) -> KbResult<(KbBaseRecord, KbRole)> {
        let base = self
            .store
            .get_base(kb_id)
            .await
            .map_err(KbError::from_store)?;
        let role = self
            .effective_kb_role(id, &base)
            .await?
            .ok_or_else(|| KbError::Forbidden("无权访问该知识库".to_string()))?;
        if role < min_role {
            return Err(KbError::Forbidden("需要该知识库的管理员权限".to_string()));
        }
        Ok((base, role))
    }

    // ---------------- Spaces CRUD ----------------

    pub async fn list_spaces(&self, id: &RequestIdentity) -> KbResult<Vec<KbSpaceView>> {
        let all_spaces = self
            .store
            .list_spaces()
            .await
            .map_err(KbError::from_store)?;
        let all_bases = self.store.list_bases().await.map_err(KbError::from_store)?;
        let doc_counts = self
            .store
            .count_docs_and_chunks_by_kb()
            .await
            .map_err(KbError::from_store)?;
        let member_counts = self
            .store
            .count_members_by_space()
            .await
            .map_err(KbError::from_store)?;

        let (s_roles, b_roles) = if id.is_superuser {
            (HashMap::new(), HashMap::new())
        } else {
            (
                self.store
                    .list_user_space_roles(&id.user_id)
                    .await
                    .map_err(KbError::from_store)?,
                self.store
                    .list_user_base_roles(&id.user_id)
                    .await
                    .map_err(KbError::from_store)?,
            )
        };

        let mut out = Vec::new();
        for space in all_spaces {
            let space_bases: Vec<&KbBaseRecord> = all_bases
                .iter()
                .filter(|b| b.space_id == space.id)
                .collect();
            let eff_role = if id.is_superuser {
                Some(KbRole::Admin)
            } else {
                let direct = s_roles.get(&space.id).copied();
                if direct.is_some() {
                    direct
                } else if space_bases.iter().any(|b| b_roles.contains_key(&b.id)) {
                    // 用户仅被授予空间内某知识库权限时，允许看到空间外壳（Viewer 视图）
                    Some(KbRole::Viewer)
                } else {
                    None
                }
            };
            let Some(role) = eff_role else {
                continue;
            };
            let visible_bases: Vec<&KbBaseRecord> =
                if id.is_superuser || s_roles.contains_key(&space.id) {
                    space_bases
                } else {
                    space_bases
                        .into_iter()
                        .filter(|b| b_roles.contains_key(&b.id))
                        .collect()
                };
            let doc_cnt: i64 = visible_bases
                .iter()
                .map(|b| doc_counts.get(&b.id).map(|(d, _)| *d).unwrap_or(0))
                .sum();
            out.push(KbSpaceView {
                base_count: visible_bases.len() as i64,
                doc_count: doc_cnt,
                member_count: member_counts.get(&space.id).copied().unwrap_or(0),
                effective_role: role,
                space,
            });
        }
        Ok(out)
    }

    pub async fn create_space(
        &self,
        id: &RequestIdentity,
        input: CreateSpaceInput,
    ) -> KbResult<KbSpaceView> {
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 150 {
            return Err(KbError::BadRequest(
                "知识空间名称不能为空且不超过 150 字".to_string(),
            ));
        }
        let now = Utc::now();
        let rec = KbSpaceRecord {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            description: input.description.trim().to_string(),
            created_by: id.user_id.clone(),
            created_by_name: id.username.clone(),
            retrieval_config: input.retrieval_config,
            created_at: now,
            updated_at: now,
        };
        let created = self
            .store
            .create_space(rec)
            .await
            .map_err(KbError::from_store)?;

        // 自动将创建者设为空间 admin
        let creator_member = KbMemberRecord {
            user_id: id.user_id.clone(),
            username: id.username.clone(),
            display_name: id.username.clone(),
            role: KbRole::Admin,
            created_at: now,
            updated_at: now,
        };
        let _ = self
            .store
            .replace_space_members(&created.id, &[creator_member])
            .await;

        Ok(KbSpaceView {
            space: created,
            effective_role: KbRole::Admin,
            base_count: 0,
            doc_count: 0,
            member_count: 1,
        })
    }

    pub async fn update_space(
        &self,
        id: &RequestIdentity,
        space_id: &str,
        input: UpdateSpaceInput,
    ) -> KbResult<KbSpaceRecord> {
        let (mut space, _) = self.require_space_role(id, space_id, KbRole::Admin).await?;
        if let Some(name) = input.name {
            let trimmed = name.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 150 {
                return Err(KbError::BadRequest(
                    "知识空间名称不能为空且不超过 150 字".to_string(),
                ));
            }
            space.name = trimmed.to_string();
        }
        if let Some(desc) = input.description {
            space.description = desc.trim().to_string();
        }
        if let Some(rc) = input.retrieval_config {
            space.retrieval_config = rc;
        }
        self.store
            .update_space(space)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn delete_space(&self, id: &RequestIdentity, space_id: &str) -> KbResult<()> {
        self.require_space_role(id, space_id, KbRole::Admin).await?;
        let bases = self
            .store
            .list_bases_by_space(space_id)
            .await
            .map_err(KbError::from_store)?;
        for b in &bases {
            if let Ok(docs) = self.store.list_documents(&b.id).await {
                for d in docs {
                    self.cancel_job(&d.id);
                    self.remove_document_files(&d);
                }
            }
        }
        self.store
            .delete_space(space_id)
            .await
            .map_err(KbError::from_store)?;
        let _ = self.bm25.delete_space(space_id);
        Ok(())
    }

    pub async fn list_space_members(
        &self,
        id: &RequestIdentity,
        space_id: &str,
    ) -> KbResult<Vec<KbMemberRecord>> {
        self.require_space_role(id, space_id, KbRole::Viewer)
            .await?;
        self.store
            .list_space_members(space_id)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn update_space_members(
        &self,
        id: &RequestIdentity,
        space_id: &str,
        inputs: Vec<KbMemberInput>,
    ) -> KbResult<Vec<KbMemberRecord>> {
        self.require_space_role(id, space_id, KbRole::Admin).await?;
        let members = normalize_members(inputs);
        self.store
            .replace_space_members(space_id, &members)
            .await
            .map_err(KbError::from_store)
    }

    // ---------------- Bases CRUD & Tree ----------------

    pub async fn list_bases(
        &self,
        id: &RequestIdentity,
        space_id: Option<&str>,
    ) -> KbResult<Vec<KbBaseView>> {
        let spaces = self
            .store
            .list_spaces()
            .await
            .map_err(KbError::from_store)?;
        let space_names: HashMap<String, String> =
            spaces.into_iter().map(|s| (s.id, s.name)).collect();
        let all_bases = if let Some(sid) = space_id.map(str::trim).filter(|s| !s.is_empty()) {
            self.store
                .list_bases_by_space(sid)
                .await
                .map_err(KbError::from_store)?
        } else {
            self.store.list_bases().await.map_err(KbError::from_store)?
        };
        let doc_counts = self
            .store
            .count_docs_and_chunks_by_kb()
            .await
            .map_err(KbError::from_store)?;
        let member_counts = self
            .store
            .count_members_by_kb()
            .await
            .map_err(KbError::from_store)?;
        let (s_roles, b_roles) = if id.is_superuser {
            (HashMap::new(), HashMap::new())
        } else {
            (
                self.store
                    .list_user_space_roles(&id.user_id)
                    .await
                    .map_err(KbError::from_store)?,
                self.store
                    .list_user_base_roles(&id.user_id)
                    .await
                    .map_err(KbError::from_store)?,
            )
        };

        let mut out = Vec::new();
        for base in all_bases {
            let role = if id.is_superuser {
                Some(KbRole::Admin)
            } else {
                max_role(
                    s_roles.get(&base.space_id).copied(),
                    b_roles.get(&base.id).copied(),
                )
            };
            let Some(eff_role) = role else {
                continue;
            };
            let (doc_count, chunk_count) = doc_counts.get(&base.id).copied().unwrap_or((0, 0));
            let member_count = member_counts.get(&base.id).copied().unwrap_or(0);
            let space_name = space_names.get(&base.space_id).cloned().unwrap_or_default();
            out.push(KbBaseView {
                base,
                space_name,
                effective_role: eff_role,
                doc_count,
                chunk_count,
                member_count,
            });
        }
        Ok(out)
    }

    pub async fn get_base_view(&self, id: &RequestIdentity, kb_id: &str) -> KbResult<KbBaseView> {
        let (base, eff_role) = self.require_kb_role(id, kb_id, KbRole::Viewer).await?;
        let space = self
            .store
            .get_space(&base.space_id)
            .await
            .map_err(KbError::from_store)?;
        let doc_counts = self
            .store
            .count_docs_and_chunks_by_kb()
            .await
            .map_err(KbError::from_store)?;
        let member_counts = self
            .store
            .count_members_by_kb()
            .await
            .map_err(KbError::from_store)?;
        let (doc_count, chunk_count) = doc_counts.get(&base.id).copied().unwrap_or((0, 0));
        let member_count = member_counts.get(&base.id).copied().unwrap_or(0);
        Ok(KbBaseView {
            base,
            space_name: space.name,
            effective_role: eff_role,
            doc_count,
            chunk_count,
            member_count,
        })
    }

    pub async fn get_tree(&self, id: &RequestIdentity) -> KbResult<Vec<KbTreeSpaceNode>> {
        let spaces = self.list_spaces(id).await?;
        let bases = self.list_bases(id, None).await?;
        let mut by_space: HashMap<String, Vec<KbTreeBaseNode>> = HashMap::new();
        for b in bases {
            by_space
                .entry(b.base.space_id.clone())
                .or_default()
                .push(KbTreeBaseNode {
                    id: b.base.id,
                    space_id: b.base.space_id,
                    name: b.base.name,
                    description: b.base.description,
                    effective_role: b.effective_role,
                    embedding_model_id: b.base.embedding_model_id,
                    embedding_dim: b.base.embedding_dim,
                    doc_count: b.doc_count,
                    chunk_count: b.chunk_count,
                });
        }
        Ok(spaces
            .into_iter()
            .map(|s| KbTreeSpaceNode {
                bases: by_space.remove(&s.space.id).unwrap_or_default(),
                id: s.space.id,
                name: s.space.name,
                description: s.space.description,
                effective_role: s.effective_role,
            })
            .collect())
    }

    pub async fn create_base(
        &self,
        id: &RequestIdentity,
        input: CreateBaseInput,
    ) -> KbResult<KbBaseView> {
        let (space, _) = self
            .require_space_role(id, &input.space_id, KbRole::Admin)
            .await?;
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > 150 {
            return Err(KbError::BadRequest(
                "知识库名称不能为空且不超过 150 字".to_string(),
            ));
        }
        let settings = self
            .store
            .get_settings()
            .await
            .map_err(KbError::from_store)?;
        let mut cfg = input
            .config
            .unwrap_or_else(|| KbBaseConfig::from_platform_default(&settings.default_config));
        cfg.sanitize();

        let embedding_model_id = match input.embedding_model_id {
            Some(v) => v.trim().to_string(),
            None => settings.embedding_model_id.clone(),
        };
        let vlm_model_id = match input.vlm_model_id {
            Some(v) => v.trim().to_string(),
            None => settings.vlm_model_id.clone(),
        };
        let summary_model_id = match input.summary_model_id {
            Some(v) => v.trim().to_string(),
            None => settings.summary_model_id.clone(),
        };

        let now = Utc::now();
        let rec = KbBaseRecord {
            id: Uuid::new_v4().to_string(),
            space_id: space.id.clone(),
            name: name.to_string(),
            description: input.description.trim().to_string(),
            embedding_model_id,
            embedding_dim: 0,
            vlm_model_id,
            summary_model_id,
            config: cfg,
            created_by: id.user_id.clone(),
            created_by_name: id.username.clone(),
            created_at: now,
            updated_at: now,
        };
        let created = self
            .store
            .create_base(rec)
            .await
            .map_err(KbError::from_store)?;

        Ok(KbBaseView {
            base: created,
            space_name: space.name,
            effective_role: KbRole::Admin,
            doc_count: 0,
            chunk_count: 0,
            member_count: 0,
        })
    }

    pub async fn update_base(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        input: UpdateBaseInput,
    ) -> KbResult<KbBaseRecord> {
        let (mut base, _) = self.require_kb_role(id, kb_id, KbRole::Admin).await?;
        if let Some(name) = input.name {
            let t = name.trim();
            if t.is_empty() || t.chars().count() > 150 {
                return Err(KbError::BadRequest(
                    "知识库名称不能为空且不超过 150 字".to_string(),
                ));
            }
            base.name = t.to_string();
        }
        if let Some(desc) = input.description {
            base.description = desc.trim().to_string();
        }
        if let Some(emb) = input.embedding_model_id {
            let trimmed = emb.trim().to_string();
            if trimmed != base.embedding_model_id && base.embedding_dim > 0 {
                let docs = self
                    .store
                    .list_documents(kb_id)
                    .await
                    .map_err(KbError::from_store)?;
                if docs.iter().any(|d| d.parse_status == "completed") {
                    return Err(KbError::Conflict(
                        "该知识库已有已完成向量化的文档；如需切换嵌入模型，请使用「重建索引」功能统一重算向量。".to_string(),
                    ));
                }
            }
            base.embedding_model_id = trimmed;
            if base.embedding_model_id.is_empty() {
                base.embedding_dim = 0;
            }
        }
        if let Some(vlm) = input.vlm_model_id {
            base.vlm_model_id = vlm.trim().to_string();
        }
        if let Some(sum) = input.summary_model_id {
            base.summary_model_id = sum.trim().to_string();
        }
        if let Some(mut cfg) = input.config {
            cfg.sanitize();
            base.config = cfg;
        }
        self.store
            .update_base(base)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn move_base(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        target_space_id: &str,
    ) -> KbResult<KbBaseRecord> {
        self.require_kb_role(id, kb_id, KbRole::Admin).await?;
        self.require_space_role(id, target_space_id, KbRole::Admin)
            .await?;
        let updated = self
            .store
            .move_base(kb_id, target_space_id)
            .await
            .map_err(KbError::from_store)?;
        // 同步 Tantivy 中该库文档的 space_id
        if let Ok(docs) = self.store.list_documents(kb_id).await {
            for d in docs {
                if let Ok(chunks) = self.store.list_document_chunks(&d.id).await {
                    let _ = self.bm25.replace_doc_chunks(&d.id, &chunks);
                }
            }
        }
        Ok(updated)
    }

    pub async fn delete_base(&self, id: &RequestIdentity, kb_id: &str) -> KbResult<()> {
        self.require_kb_role(id, kb_id, KbRole::Admin).await?;
        if let Ok(docs) = self.store.list_documents(kb_id).await {
            for d in docs {
                self.cancel_job(&d.id);
                self.remove_document_files(&d);
            }
        }
        self.store
            .delete_base(kb_id)
            .await
            .map_err(KbError::from_store)?;
        let _ = self.bm25.delete_kb(kb_id);
        Ok(())
    }

    pub async fn list_base_members(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
    ) -> KbResult<Vec<KbMemberRecord>> {
        self.require_kb_role(id, kb_id, KbRole::Viewer).await?;
        self.store
            .list_base_members(kb_id)
            .await
            .map_err(KbError::from_store)
    }

    pub async fn update_base_members(
        &self,
        id: &RequestIdentity,
        kb_id: &str,
        inputs: Vec<KbMemberInput>,
    ) -> KbResult<Vec<KbMemberRecord>> {
        self.require_kb_role(id, kb_id, KbRole::Admin).await?;
        let members = normalize_members(inputs);
        self.store
            .replace_base_members(kb_id, &members)
            .await
            .map_err(KbError::from_store)
    }
}

fn normalize_members(inputs: Vec<KbMemberInput>) -> Vec<KbMemberRecord> {
    let now = Utc::now();
    let mut dedup: HashMap<String, KbMemberRecord> = HashMap::new();
    for item in inputs {
        let uid = item.user_id.trim().to_string();
        if uid.is_empty() {
            continue;
        }
        let username = if item.username.trim().is_empty() {
            uid.clone()
        } else {
            item.username.trim().to_string()
        };
        let display_name = if item.display_name.trim().is_empty() {
            username.clone()
        } else {
            item.display_name.trim().to_string()
        };
        let role = KbRole::parse(&item.role);
        dedup
            .entry(uid.clone())
            .and_modify(|e| {
                if role > e.role {
                    e.role = role;
                }
            })
            .or_insert(KbMemberRecord {
                user_id: uid,
                username,
                display_name,
                role,
                created_at: now,
                updated_at: now,
            });
    }
    let mut list: Vec<KbMemberRecord> = dedup.into_values().collect();
    list.sort_by(|a, b| {
        b.role
            .cmp(&a.role)
            .then_with(|| a.username.cmp(&b.username))
    });
    list
}

use async_trait::async_trait;
use casbin::error::AdapterError;
use casbin::function_map::key_match3;
use casbin::{Adapter, CoreApi, DefaultModel, Enforcer, Filter, MgmtApi, Model, RbacApi};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{Duration, Instant};
use tokio::sync::RwLock as AsyncRwLock;

use crate::domain;
use crate::service::{ServiceError, ServiceResult};
use crate::store::{Store, StoreError};

const CASBIN_RBAC_MODEL_TEXT: &str = r#"
[request_definition]
r = sub, obj, act

[policy_definition]
p = sub, obj, act

[role_definition]
g = _, _

[policy_effect]
e = some(where (p.eft == allow))

[matchers]
m = g(r.sub, p.sub) && keyMatch3(r.obj, p.obj) && r.act == p.act
"#;

const MENU_POLICY_PREFIX: &str = "menu:";
const MENU_POLICY_ACTION: &str = "VIEW";

/// 对齐老版本平台 GUEST_READ_API_PATTERNS：仅放行业务查询 GET 接口，
/// 绝不放行 RBAC 管理、Git 凭据、Webhook 通知或测试机控制面敏感接口。
const GUEST_READ_PATTERNS: &[(&str, &str)] = &[
    ("GET", "/api/v1/analytics/overview"),
    ("GET", "/api/v1/analytics/timeline"),
    ("GET", "/api/v1/analytics/semantic/meta"),
    ("GET", "/api/v1/failure-analyses"),
    ("GET", "/api/v1/tasks"),
    ("GET", "/api/v1/tasks/{task_id}"),
    ("GET", "/api/v1/tasks/{task_id}/cases"),
    ("GET", "/api/v1/tasks/{task_id}/allocations"),
    ("GET", "/api/v1/tasks/{task_id}/logs"),
    ("GET", "/api/v1/tasks/{task_id}/logs/stream"),
    ("GET", "/api/v1/tasks/{task_id}/logs/download"),
    ("GET", "/api/v1/tasks/{task_id}/shards"),
    ("GET", "/api/v1/tasks/{task_id}/shards/{shard_id}/download"),
    ("GET", "/api/v1/tasks/{id}/failure-analysis"),
    ("GET", "/api/v1/templates"),
    ("GET", "/api/v1/templates/{id}"),
    ("GET", "/api/v1/templates/{id}/tasks"),
    ("GET", "/api/v1/machines"),
    ("GET", "/api/v1/machines/{machine_code}"),
    ("GET", "/api/v1/machines/{machine_code}/tasks"),
    ("GET", "/api/v1/frameworks"),
    ("GET", "/api/v1/frameworks/{name}"),
    ("GET", "/api/v1/projects"),
    ("GET", "/api/v1/projects/{id}"),
    ("GET", "/api/v1/projects/{id}/branches"),
    ("GET", "/api/v1/agent-releases"),
    ("GET", "/api/v1/agent-releases/check-updates"),
];

/// 将 Casbin Adapter 桥接到平台统一 Store（PostgreSQL / 内存双支持）。
struct StoreCasbinAdapter {
    repo: Arc<dyn Store>,
}

fn to_casbin_err<E: std::error::Error + Send + Sync + 'static>(e: E) -> casbin::Error {
    casbin::Error::AdapterError(AdapterError(Box::new(e)))
}

fn slice_to_casbin_rule(ptype: &str, rule: &[String]) -> domain::CasbinRule {
    domain::CasbinRule {
        ptype: ptype.to_string(),
        v0: rule.first().cloned().unwrap_or_default(),
        v1: rule.get(1).cloned().unwrap_or_default(),
        v2: rule.get(2).cloned().unwrap_or_default(),
        v3: rule.get(3).cloned().unwrap_or_default(),
        v4: rule.get(4).cloned().unwrap_or_default(),
        v5: rule.get(5).cloned().unwrap_or_default(),
    }
}

#[async_trait]
impl Adapter for StoreCasbinAdapter {
    async fn load_policy(&mut self, m: &mut dyn Model) -> casbin::Result<()> {
        let rules = self.repo.load_casbin_rules().await.map_err(to_casbin_err)?;
        for r in rules {
            let sec = match r.ptype.chars().next() {
                Some('p') => "p",
                Some('g') => "g",
                _ => continue,
            };
            let mut vals = Vec::new();
            for v in [r.v0, r.v1, r.v2, r.v3, r.v4, r.v5] {
                if !v.is_empty() {
                    vals.push(v);
                }
            }
            if !vals.is_empty() {
                if let Some(t1) = m.get_mut_model().get_mut(sec) {
                    if let Some(t2) = t1.get_mut(&r.ptype) {
                        t2.get_mut_policy().insert(vals);
                    }
                }
            }
        }
        Ok(())
    }

    async fn load_filtered_policy<'a>(
        &mut self,
        m: &mut dyn Model,
        _f: Filter<'a>,
    ) -> casbin::Result<()> {
        self.load_policy(m).await
    }

    async fn save_policy(&mut self, m: &mut dyn Model) -> casbin::Result<()> {
        let mut rules = Vec::new();
        for sec in ["p", "g"] {
            if let Some(ast_map) = m.get_model().get(sec) {
                for (ptype, ast) in ast_map {
                    for rule in ast.get_policy() {
                        rules.push(slice_to_casbin_rule(ptype, rule));
                    }
                }
            }
        }
        self.repo
            .save_casbin_rules(&rules)
            .await
            .map_err(to_casbin_err)
    }

    async fn clear_policy(&mut self) -> casbin::Result<()> {
        self.repo
            .save_casbin_rules(&[])
            .await
            .map_err(to_casbin_err)
    }

    fn is_filtered(&self) -> bool {
        false
    }

    async fn add_policy(
        &mut self,
        _sec: &str,
        ptype: &str,
        rule: Vec<String>,
    ) -> casbin::Result<bool> {
        self.repo
            .add_casbin_rule(slice_to_casbin_rule(ptype, &rule))
            .await
            .map_err(to_casbin_err)?;
        Ok(true)
    }

    async fn add_policies(
        &mut self,
        _sec: &str,
        ptype: &str,
        rules: Vec<Vec<String>>,
    ) -> casbin::Result<bool> {
        for rule in rules {
            self.repo
                .add_casbin_rule(slice_to_casbin_rule(ptype, &rule))
                .await
                .map_err(to_casbin_err)?;
        }
        Ok(true)
    }

    async fn remove_policy(
        &mut self,
        _sec: &str,
        ptype: &str,
        rule: Vec<String>,
    ) -> casbin::Result<bool> {
        self.repo
            .remove_casbin_rule(slice_to_casbin_rule(ptype, &rule))
            .await
            .map_err(to_casbin_err)?;
        Ok(true)
    }

    async fn remove_policies(
        &mut self,
        _sec: &str,
        ptype: &str,
        rules: Vec<Vec<String>>,
    ) -> casbin::Result<bool> {
        for rule in rules {
            self.repo
                .remove_casbin_rule(slice_to_casbin_rule(ptype, &rule))
                .await
                .map_err(to_casbin_err)?;
        }
        Ok(true)
    }

    async fn remove_filtered_policy(
        &mut self,
        _sec: &str,
        ptype: &str,
        field_index: usize,
        field_values: Vec<String>,
    ) -> casbin::Result<bool> {
        self.repo
            .remove_filtered_casbin_rules(ptype, field_index, &field_values)
            .await
            .map_err(to_casbin_err)?;
        Ok(true)
    }
}

fn user_subject(user_id: &str) -> String {
    format!("user:{user_id}")
}

fn role_subject(role_id: &str) -> String {
    format!("role:{role_id}")
}

#[derive(Debug, Clone, Default)]
pub struct CreateUserInput {
    pub username: String,
    pub display_name: String,
    pub email: String,
    pub password: String,
    pub is_active: bool,
    pub is_superuser: bool,
    pub role_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UpdateUserInput {
    pub display_name: String,
    pub email: String,
    pub is_active: bool,
    pub is_superuser: bool,
    pub role_ids: Vec<String>,
}

type ApiScannerFn = Arc<dyn Fn() -> Vec<domain::APIRoute> + Send + Sync>;

const RBAC_USER_CACHE_TTL: Duration = Duration::from_secs(30);
const RBAC_ROLE_CACHE_TTL: Duration = Duration::from_secs(60);

/// RBACService 基于 Casbin 提供完整的用户、多角色、菜单与接口级权限管理与策略校验。
pub struct RBACService {
    repo: Arc<dyn Store>,
    enforcer: AsyncRwLock<Enforcer>,
    api_scanner: StdRwLock<Option<ApiScannerFn>>,
    user_cache: StdRwLock<HashMap<String, (Instant, domain::User)>>,
    role_map_cache: StdRwLock<Option<(Instant, HashMap<String, domain::Role>)>>,
}

impl RBACService {
    pub async fn new(repo: Arc<dyn Store>) -> ServiceResult<Self> {
        let model = DefaultModel::from_str(CASBIN_RBAC_MODEL_TEXT)
            .await
            .map_err(|e| ServiceError::Internal(format!("初始化 Casbin RBAC 模型失败: {e}")))?;
        let adapter = StoreCasbinAdapter {
            repo: Arc::clone(&repo),
        };
        let mut enforcer = Enforcer::new(model, adapter)
            .await
            .map_err(|e| ServiceError::Internal(format!("初始化 Casbin Enforcer 失败: {e}")))?;
        enforcer.enable_auto_save(true);
        Ok(Self {
            repo,
            enforcer: AsyncRwLock::new(enforcer),
            api_scanner: StdRwLock::new(None),
            user_cache: StdRwLock::new(HashMap::new()),
            role_map_cache: StdRwLock::new(None),
        })
    }

    fn invalidate_user_cache(&self, user_id: &str) {
        self.user_cache.write().unwrap().remove(user_id);
    }

    fn invalidate_all_rbac_caches(&self) {
        self.user_cache.write().unwrap().clear();
        *self.role_map_cache.write().unwrap() = None;
    }

    /// 注入动态路由扫描器，用于启动初始化和手动「同步接口清单」。
    pub fn set_api_scanner<F>(&self, f: F)
    where
        F: Fn() -> Vec<domain::APIRoute> + Send + Sync + 'static,
    {
        *self.api_scanner.write().unwrap() = Some(Arc::new(f));
    }

    /// 幂等初始化接口目录、默认超管账号、内置角色及 Casbin 策略。
    pub async fn ensure_seeded(
        &self,
        admin_username: &str,
        admin_password: &str,
    ) -> ServiceResult<()> {
        let admin_username = if admin_username.trim().is_empty() {
            "admin"
        } else {
            admin_username.trim()
        };
        let admin_password = if admin_password.trim().is_empty() {
            "admin123"
        } else {
            admin_password
        };

        // 1. 同步受控 API 目录
        let _ = self.sync_apis().await?;
        let apis = self.repo.list_api_routes().await?;
        let menus = domain::builtin_menus();

        // 2. 幂等初始化内置角色（管理员 / 测试成员 / 普通用户）
        let existing_roles = self.repo.list_roles().await?;
        let roles_fresh = existing_roles.is_empty();

        let admin_role = self
            .ensure_role("admin", "管理员", "拥有全部菜单与接口管理权限", true)
            .await?;
        let tester_role = self
            .ensure_role(
                "tester",
                "测试成员",
                "可执行测试任务、维护模板/项目/失败分析与测试机调试",
                true,
            )
            .await?;
        let viewer_role = self
            .ensure_role(
                "viewer",
                "普通用户",
                "仅可查看工作台、任务执行、机池与项目数据",
                true,
            )
            .await?;

        // 3. 首次建库写入默认策略；升级已有库为管理员补齐新增菜单/接口
        if roles_fresh {
            let all_menu_keys: Vec<String> = menus.iter().map(|m| m.key.clone()).collect();
            let biz_menu_keys: Vec<String> = menus
                .iter()
                .filter(|m| m.guest_allowed)
                .map(|m| m.key.clone())
                .collect();
            let mut all_api_keys = Vec::with_capacity(apis.len());
            let mut tester_api_keys = Vec::new();
            let mut viewer_api_keys = Vec::new();
            for a in &apis {
                let k = a.api_key();
                all_api_keys.push(k.clone());
                if is_tester_default_api(a) {
                    tester_api_keys.push(k.clone());
                }
                if is_viewer_default_api(a) {
                    viewer_api_keys.push(k);
                }
            }
            let _ = self
                .set_role_permissions(&admin_role.id, &all_menu_keys, &all_api_keys)
                .await?;
            let _ = self
                .set_role_permissions(&tester_role.id, &biz_menu_keys, &tester_api_keys)
                .await?;
            let _ = self
                .set_role_permissions(&viewer_role.id, &biz_menu_keys, &viewer_api_keys)
                .await?;
        } else {
            let admin_sub = role_subject(&admin_role.id);
            let mut enf = self.enforcer.write().await;
            for m in &menus {
                let _ = enf
                    .add_policy(vec![
                        admin_sub.clone(),
                        format!("{MENU_POLICY_PREFIX}{}", m.key),
                        MENU_POLICY_ACTION.to_string(),
                    ])
                    .await;
            }
            for a in &apis {
                let _ = enf
                    .add_policy(vec![
                        admin_sub.clone(),
                        a.path.clone(),
                        a.method.to_ascii_uppercase(),
                    ])
                    .await;
            }
            // 为升级已有数据库的内置角色同步补齐项目分支与实时日志流/下载只读接口
            for builtin_role in [&tester_role, &viewer_role] {
                let rsub = role_subject(&builtin_role.id);
                if enf.has_policy(vec![
                    rsub.clone(),
                    "/api/v1/projects".to_string(),
                    "GET".to_string(),
                ]) {
                    let _ = enf
                        .add_policy(vec![
                            rsub.clone(),
                            "/api/v1/projects/{id}/branches".to_string(),
                            "GET".to_string(),
                        ])
                        .await;
                }
                if enf.has_policy(vec![
                    rsub.clone(),
                    "/api/v1/analytics/overview".to_string(),
                    "GET".to_string(),
                ]) {
                    let _ = enf
                        .add_policy(vec![
                            rsub.clone(),
                            "/api/v1/analytics/timeline".to_string(),
                            "GET".to_string(),
                        ])
                        .await;
                }
                if enf.has_policy(vec![
                    rsub.clone(),
                    "/api/v1/tasks/{task_id}/logs".to_string(),
                    "GET".to_string(),
                ]) {
                    for p in [
                        "/api/v1/tasks/{task_id}/logs/stream",
                        "/api/v1/tasks/{task_id}/logs/download",
                    ] {
                        let _ = enf
                            .add_policy(vec![rsub.clone(), p.to_string(), "GET".to_string()])
                            .await;
                    }
                }
                if enf.has_policy(vec![
                    rsub.clone(),
                    "/api/v1/machines/{machine_code}/debug/commands".to_string(),
                    "POST".to_string(),
                ]) {
                    for (method, path) in [
                        ("POST", "/api/v1/machines/{machine_code}/terminal"),
                        (
                            "DELETE",
                            "/api/v1/machines/{machine_code}/terminal/{session_id}",
                        ),
                    ] {
                        let _ = enf
                            .add_policy(vec![rsub.clone(), path.to_string(), method.to_string()])
                            .await;
                    }
                }
                if enf.has_policy(vec![
                    rsub.clone(),
                    "/api/v1/machines/{machine_code}".to_string(),
                    "DELETE".to_string(),
                ]) {
                    let _ = enf
                        .add_policy(vec![
                            rsub.clone(),
                            "/api/v1/machines/batch-delete".to_string(),
                            "POST".to_string(),
                        ])
                        .await;
                }
            }
        }

        // 4. 首次初始化超级管理员用户
        let users = self.repo.list_users().await?;
        if users.is_empty() {
            let hash = hash_password(admin_password)?;
            let created = self
                .repo
                .create_user(domain::User {
                    username: admin_username.to_string(),
                    display_name: "系统管理员".to_string(),
                    email: format!("{admin_username}@testx.local"),
                    password_hash: hash,
                    is_active: true,
                    is_superuser: true,
                    ..Default::default()
                })
                .await?;
            let mut enf = self.enforcer.write().await;
            let _ = enf
                .add_grouping_policy(vec![
                    user_subject(&created.id),
                    role_subject(&admin_role.id),
                ])
                .await;
        }
        Ok(())
    }

    async fn ensure_role(
        &self,
        code: &str,
        name: &str,
        desc: &str,
        builtin: bool,
    ) -> ServiceResult<domain::Role> {
        if let Ok(r) = self.repo.get_role_by_code(code).await {
            return Ok(r);
        }
        Ok(self
            .repo
            .create_role(domain::Role {
                code: code.to_string(),
                name: name.to_string(),
                description: desc.to_string(),
                is_builtin: builtin,
                ..Default::default()
            })
            .await?)
    }

    // --- Authentication & Enforcement ---

    pub async fn authenticate(
        &self,
        username: &str,
        password: &str,
    ) -> ServiceResult<domain::User> {
        let mut u = self
            .repo
            .get_user_by_username(username)
            .await
            .map_err(|e| match e {
                StoreError::NotFound => ServiceError::Unauthorized,
                other => ServiceError::from(other),
            })?;
        if !u.is_active {
            return Err(ServiceError::UserDisabled);
        }
        if !verify_password(password, &u.password_hash) {
            return Err(ServiceError::Unauthorized);
        }
        u.last_login_at = Some(Utc::now());
        if let Ok(updated) = self.repo.update_user(u.clone()).await {
            u = updated;
        }
        Ok(self.hydrate_user(u).await)
    }

    pub async fn get_active_user(&self, user_id: &str) -> ServiceResult<domain::User> {
        if let Some((ts, cached)) = self.user_cache.read().unwrap().get(user_id).cloned() {
            if ts.elapsed() < RBAC_USER_CACHE_TTL {
                if !cached.is_active {
                    return Err(ServiceError::UserDisabled);
                }
                return Ok(cached);
            }
        }
        let u = self.repo.get_user(user_id).await.map_err(|e| match e {
            StoreError::NotFound => ServiceError::Unauthorized,
            other => ServiceError::from(other),
        })?;
        if !u.is_active {
            self.invalidate_user_cache(user_id);
            return Err(ServiceError::UserDisabled);
        }
        let hydrated = self.hydrate_user(u).await;
        self.user_cache
            .write()
            .unwrap()
            .insert(user_id.to_string(), (Instant::now(), hydrated.clone()));
        Ok(hydrated)
    }

    /// 基于 Casbin keyMatch3 校验用户是否有权访问指定 method + path。
    pub async fn enforce_api(
        &self,
        user: &domain::User,
        method: &str,
        path: &str,
    ) -> ServiceResult<bool> {
        if !user.is_active {
            return Ok(false);
        }
        if user.is_superuser {
            return Ok(true);
        }
        let enf = self.enforcer.read().await;
        enf.enforce((
            user_subject(&user.id),
            path.to_string(),
            method.trim().to_ascii_uppercase(),
        ))
        .map_err(|e| ServiceError::Internal(format!("Casbin 鉴权执行失败: {e}")))
    }

    /// 使用 Casbin 内置 key_match3 判断未登录游客是否可只读访问该接口。
    pub fn is_guest_read_allowed(&self, method: &str, path: &str) -> bool {
        let m = method.trim().to_ascii_uppercase();
        GUEST_READ_PATTERNS
            .iter()
            .any(|(pm, pp)| m == *pm && key_match3(path, pp))
    }

    /// 返回游客只读模式下可见菜单与权限码。
    pub fn guest_access(&self) -> (Vec<String>, Vec<String>) {
        let menus: Vec<String> = domain::builtin_menus()
            .into_iter()
            .filter(|m| m.guest_allowed)
            .map(|m| m.key)
            .collect();
        let perms: Vec<String> = GUEST_READ_PATTERNS
            .iter()
            .map(|(m, p)| format!("{}{}", m.to_ascii_lowercase(), p))
            .collect();
        (menus, perms)
    }

    /// 解析登录用户的有效菜单集合与权限码列表（超管返回全量，普通用户聚合多角色 Casbin 策略）。
    pub async fn effective_user_access(
        &self,
        user: &domain::User,
    ) -> ServiceResult<(Vec<String>, Vec<String>)> {
        let all_menus = domain::builtin_menus();
        let all_apis = self.repo.list_api_routes().await?;
        if user.is_superuser {
            let menus = all_menus.into_iter().map(|m| m.key).collect();
            let perms = all_apis.into_iter().map(|a| a.permission_code()).collect();
            return Ok((menus, perms));
        }

        let enf = self.enforcer.read().await;
        let role_subs = enf.get_roles_for_user(&user_subject(&user.id), None);
        let mut menu_set = HashSet::new();
        let mut perm_set = HashSet::new();
        for rsub in role_subs {
            let policies = enf.get_filtered_policy(0, vec![rsub]);
            for p in policies {
                if p.len() < 3 {
                    continue;
                }
                let (obj, act) = (&p[1], &p[2]);
                if let Some(mk) = obj.strip_prefix(MENU_POLICY_PREFIX) {
                    if act == MENU_POLICY_ACTION {
                        menu_set.insert(mk.to_string());
                    }
                } else if obj.starts_with("/api/") {
                    perm_set.insert(format!("{}{}", act.to_ascii_lowercase(), obj));
                }
            }
        }
        drop(enf);

        let menus: Vec<String> = all_menus
            .into_iter()
            .filter(|m| menu_set.contains(&m.key))
            .map(|m| m.key)
            .collect();
        let mut perms: Vec<String> = perm_set.into_iter().collect();
        perms.sort();
        Ok((menus, perms))
    }

    // --- User CRUD & Self-Service ---

    pub async fn list_users(&self) -> ServiceResult<Vec<domain::User>> {
        let mut users = self.repo.list_users().await?;
        let role_map = self.role_lookup_map().await;
        let enf = self.enforcer.read().await;
        for u in &mut users {
            u.roles = roles_for_user_with_map(&enf, &u.id, &role_map);
        }
        Ok(users)
    }

    pub async fn create_user(&self, input: CreateUserInput) -> ServiceResult<domain::User> {
        let uname = input.username.trim();
        if uname.is_empty() {
            return Err(ServiceError::InvalidInput("用户名不能为空".to_string()));
        }
        let hash = hash_password(&input.password)?;
        let valid_role_ids = self.validate_role_ids(&input.role_ids).await?;
        let created = self
            .repo
            .create_user(domain::User {
                username: uname.to_string(),
                display_name: input.display_name.trim().to_string(),
                email: input.email.trim().to_string(),
                password_hash: hash,
                is_active: input.is_active,
                is_superuser: input.is_superuser,
                ..Default::default()
            })
            .await?;
        self.replace_user_roles(&created.id, &valid_role_ids)
            .await?;
        self.invalidate_user_cache(&created.id);
        Ok(self.hydrate_user(created).await)
    }

    pub async fn update_user(
        &self,
        id: &str,
        input: UpdateUserInput,
    ) -> ServiceResult<domain::User> {
        let mut existing = self.repo.get_user(id).await?;
        if existing.is_superuser
            && existing.is_active
            && (!input.is_superuser || !input.is_active)
            && self.count_active_superusers().await.unwrap_or(0) <= 1
        {
            return Err(ServiceError::InvalidInput(
                "系统至少保留一名启用的超级管理员".to_string(),
            ));
        }
        let valid_role_ids = self.validate_role_ids(&input.role_ids).await?;
        existing.display_name = input.display_name.trim().to_string();
        existing.email = input.email.trim().to_string();
        existing.is_active = input.is_active;
        existing.is_superuser = input.is_superuser;
        let updated = self.repo.update_user(existing).await?;
        self.replace_user_roles(&updated.id, &valid_role_ids)
            .await?;
        self.invalidate_user_cache(&updated.id);
        Ok(self.hydrate_user(updated).await)
    }

    pub async fn reset_user_password(&self, id: &str, new_password: &str) -> ServiceResult<()> {
        let mut existing = self.repo.get_user(id).await?;
        existing.password_hash = hash_password(new_password)?;
        let _ = self.repo.update_user(existing).await?;
        self.invalidate_user_cache(id);
        Ok(())
    }

    pub async fn delete_user(&self, id: &str, operator_user_id: &str) -> ServiceResult<()> {
        if !operator_user_id.is_empty() && id == operator_user_id {
            return Err(ServiceError::InvalidInput(
                "不能删除当前登录账号".to_string(),
            ));
        }
        let existing = self.repo.get_user(id).await?;
        if existing.is_superuser
            && existing.is_active
            && self.count_active_superusers().await.unwrap_or(0) <= 1
        {
            return Err(ServiceError::InvalidInput(
                "系统至少保留一名启用的超级管理员".to_string(),
            ));
        }
        self.repo.delete_user(id).await?;
        let mut enf = self.enforcer.write().await;
        let _ = enf.delete_user(&user_subject(id)).await;
        self.invalidate_user_cache(id);
        Ok(())
    }

    pub async fn update_self_profile(
        &self,
        user_id: &str,
        display_name: &str,
        email: &str,
    ) -> ServiceResult<domain::User> {
        let mut u = self.repo.get_user(user_id).await?;
        u.display_name = display_name.trim().to_string();
        u.email = email.trim().to_string();
        let updated = self.repo.update_user(u).await?;
        self.invalidate_user_cache(user_id);
        Ok(self.hydrate_user(updated).await)
    }

    pub async fn change_self_password(
        &self,
        user_id: &str,
        old_password: &str,
        new_password: &str,
    ) -> ServiceResult<()> {
        let mut u = self.repo.get_user(user_id).await?;
        if !verify_password(old_password, &u.password_hash) {
            return Err(ServiceError::InvalidInput("旧密码验证失败".to_string()));
        }
        u.password_hash = hash_password(new_password)?;
        let _ = self.repo.update_user(u).await?;
        self.invalidate_user_cache(user_id);
        Ok(())
    }

    // --- Role CRUD & Casbin Permission Grants ---

    pub async fn list_roles(&self) -> ServiceResult<Vec<domain::Role>> {
        let mut roles = self.repo.list_roles().await?;
        let enf = self.enforcer.read().await;
        for r in &mut roles {
            let rsub = role_subject(&r.id);
            r.user_count = enf.get_users_for_role(&rsub, None).len() as i32;
            let policies = enf.get_filtered_policy(0, vec![rsub]);
            let mut menu_cnt = 0;
            let mut api_cnt = 0;
            for p in policies {
                if p.len() >= 3
                    && p[1].starts_with(MENU_POLICY_PREFIX)
                    && p[2] == MENU_POLICY_ACTION
                {
                    menu_cnt += 1;
                } else if p.len() >= 3 && p[1].starts_with("/api/") {
                    api_cnt += 1;
                }
            }
            r.menu_count = menu_cnt;
            r.api_count = api_cnt;
        }
        Ok(roles)
    }

    pub async fn create_role(
        &self,
        code: &str,
        name: &str,
        description: &str,
    ) -> ServiceResult<domain::Role> {
        let code = code.trim().to_ascii_lowercase();
        let name = name.trim();
        if code.is_empty() || name.is_empty() {
            return Err(ServiceError::InvalidInput(
                "角色标识与名称不能为空".to_string(),
            ));
        }
        let created = self
            .repo
            .create_role(domain::Role {
                code,
                name: name.to_string(),
                description: description.trim().to_string(),
                is_builtin: false,
                ..Default::default()
            })
            .await?;
        self.invalidate_all_rbac_caches();
        Ok(created)
    }

    pub async fn update_role(
        &self,
        id: &str,
        name: &str,
        description: &str,
    ) -> ServiceResult<domain::Role> {
        let mut existing = self.repo.get_role(id).await?;
        let name = name.trim();
        if name.is_empty() {
            return Err(ServiceError::InvalidInput("角色名称不能为空".to_string()));
        }
        existing.name = name.to_string();
        existing.description = description.trim().to_string();
        let updated = self.repo.update_role(existing).await?;
        self.invalidate_all_rbac_caches();
        Ok(updated)
    }

    pub async fn delete_role(&self, id: &str) -> ServiceResult<()> {
        let existing = self.repo.get_role(id).await?;
        if existing.is_builtin {
            return Err(ServiceError::InvalidInput(
                "系统内置角色不可删除".to_string(),
            ));
        }
        self.repo.delete_role(id).await?;
        let mut enf = self.enforcer.write().await;
        let _ = enf.delete_role(&role_subject(id)).await;
        self.invalidate_all_rbac_caches();
        Ok(())
    }

    pub async fn get_role_permissions(
        &self,
        role_id: &str,
    ) -> ServiceResult<domain::RolePermissions> {
        let role = self.repo.get_role(role_id).await?;
        let enf = self.enforcer.read().await;
        let policies = enf.get_filtered_policy(0, vec![role_subject(&role.id)]);
        let mut menu_keys = Vec::new();
        let mut api_keys = Vec::new();
        for p in policies {
            if p.len() < 3 {
                continue;
            }
            if let Some(mk) = p[1].strip_prefix(MENU_POLICY_PREFIX) {
                if p[2] == MENU_POLICY_ACTION {
                    menu_keys.push(mk.to_string());
                }
            } else if p[1].starts_with("/api/") {
                api_keys.push(format!("{} {}", p[2].to_ascii_uppercase(), p[1]));
            }
        }
        menu_keys.sort();
        api_keys.sort();
        Ok(domain::RolePermissions {
            role_id: role.id,
            role_name: role.name,
            menu_keys,
            api_keys,
        })
    }

    /// 原子替换指定角色的菜单与接口权限并持久化至 Casbin 策略表。
    pub async fn set_role_permissions(
        &self,
        role_id: &str,
        menu_keys: &[String],
        api_keys: &[String],
    ) -> ServiceResult<domain::RolePermissions> {
        let role = self.repo.get_role(role_id).await?;
        let valid_menus: HashSet<String> =
            domain::builtin_menus().into_iter().map(|m| m.key).collect();
        let valid_apis: HashSet<String> = self
            .repo
            .list_api_routes()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.api_key())
            .collect();

        let rsub = role_subject(&role.id);
        {
            let mut enf = self.enforcer.write().await;
            let _ = enf
                .remove_filtered_policy(0, vec![rsub.clone()])
                .await
                .map_err(|e| ServiceError::Internal(format!("清理角色旧策略失败: {e}")))?;

            let mut seen_menu = HashSet::new();
            for mk in menu_keys {
                let mk = mk.trim();
                if !valid_menus.contains(mk) || !seen_menu.insert(mk.to_string()) {
                    continue;
                }
                let _ = enf
                    .add_policy(vec![
                        rsub.clone(),
                        format!("{MENU_POLICY_PREFIX}{mk}"),
                        MENU_POLICY_ACTION.to_string(),
                    ])
                    .await
                    .map_err(|e| ServiceError::Internal(format!("写入菜单策略失败: {e}")))?;
            }

            let mut seen_api = HashSet::new();
            for ak in api_keys {
                let Some((method_raw, path_raw)) = ak.trim().split_once(' ') else {
                    continue;
                };
                let method = method_raw.trim().to_ascii_uppercase();
                let path = path_raw.trim().to_string();
                let norm = format!("{method} {path}");
                if !valid_apis.is_empty() && !valid_apis.contains(&norm) {
                    continue;
                }
                if !seen_api.insert(norm) {
                    continue;
                }
                let _ = enf
                    .add_policy(vec![rsub.clone(), path, method])
                    .await
                    .map_err(|e| ServiceError::Internal(format!("写入接口策略失败: {e}")))?;
            }
        }
        self.invalidate_all_rbac_caches();
        self.get_role_permissions(&role.id).await
    }

    // --- Catalogs ---

    pub fn list_menus(&self) -> Vec<domain::MenuItem> {
        domain::builtin_menus()
    }

    pub async fn list_apis(&self) -> ServiceResult<Vec<domain::APIRoute>> {
        Ok(self.repo.list_api_routes().await?)
    }

    pub async fn sync_apis(&self) -> ServiceResult<usize> {
        let scanner = self.api_scanner.read().unwrap().clone();
        let Some(scanner) = scanner else {
            return Ok(0);
        };
        let routes = scanner();
        Ok(self.repo.sync_api_routes(&routes).await?)
    }

    // --- Internal Helpers ---

    async fn replace_user_roles(&self, user_id: &str, role_ids: &[String]) -> ServiceResult<()> {
        let usub = user_subject(user_id);
        let mut enf = self.enforcer.write().await;
        let _ = enf
            .delete_roles_for_user(&usub, None)
            .await
            .map_err(|e| ServiceError::Internal(format!("清理用户角色失败: {e}")))?;
        let mut seen = HashSet::new();
        for rid in role_ids {
            let rid = rid.trim();
            if rid.is_empty() || !seen.insert(rid.to_string()) {
                continue;
            }
            let _ = enf
                .add_grouping_policy(vec![usub.clone(), role_subject(rid)])
                .await
                .map_err(|e| ServiceError::Internal(format!("写入用户角色失败: {e}")))?;
        }
        Ok(())
    }

    async fn validate_role_ids(&self, role_ids: &[String]) -> ServiceResult<Vec<String>> {
        if role_ids.is_empty() {
            return Ok(Vec::new());
        }
        let roles = self.repo.list_roles().await?;
        let known: HashSet<String> = roles.into_iter().map(|r| r.id).collect();
        let mut out = Vec::with_capacity(role_ids.len());
        for rid in role_ids {
            let rid = rid.trim();
            if rid.is_empty() {
                continue;
            }
            if !known.contains(rid) {
                return Err(ServiceError::InvalidInput(format!("角色不存在 ({rid})")));
            }
            out.push(rid.to_string());
        }
        Ok(out)
    }

    async fn role_lookup_map(&self) -> HashMap<String, domain::Role> {
        if let Some((ts, map)) = self.role_map_cache.read().unwrap().as_ref() {
            if ts.elapsed() < RBAC_ROLE_CACHE_TTL {
                return map.clone();
            }
        }
        let map: HashMap<String, domain::Role> = self
            .repo
            .list_roles()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        *self.role_map_cache.write().unwrap() = Some((Instant::now(), map.clone()));
        map
    }

    async fn hydrate_user(&self, mut u: domain::User) -> domain::User {
        let role_map = self.role_lookup_map().await;
        let enf = self.enforcer.read().await;
        u.roles = roles_for_user_with_map(&enf, &u.id, &role_map);
        u
    }

    async fn count_active_superusers(&self) -> ServiceResult<usize> {
        let users = self.repo.list_users().await?;
        Ok(users
            .into_iter()
            .filter(|u| u.is_superuser && u.is_active)
            .count())
    }
}

fn roles_for_user_with_map(
    enf: &Enforcer,
    user_id: &str,
    role_map: &HashMap<String, domain::Role>,
) -> Vec<domain::RoleRef> {
    let subs = enf.get_roles_for_user(&user_subject(user_id), None);
    let mut refs: Vec<domain::RoleRef> = subs
        .into_iter()
        .filter_map(|sub| {
            let rid = sub.strip_prefix("role:").unwrap_or(&sub);
            role_map.get(rid).map(|r| domain::RoleRef {
                id: r.id.clone(),
                code: r.code.clone(),
                name: r.name.clone(),
            })
        })
        .collect();
    refs.sort_by(|a, b| a.code.cmp(&b.code));
    refs
}

fn is_viewer_default_api(a: &domain::APIRoute) -> bool {
    if !a.method.eq_ignore_ascii_case("GET") {
        return false;
    }
    if a.path.starts_with("/api/v1/rbac/")
        || a.path.starts_with("/api/v1/system/hci-clusters")
        || a.path.starts_with("/api/v1/git-credentials")
        || a.path.starts_with("/api/v1/webhooks")
        || a.path.contains("/files/")
    {
        return false;
    }
    true
}

fn is_tester_default_api(a: &domain::APIRoute) -> bool {
    !(a.path.starts_with("/api/v1/rbac/")
        || a.path.starts_with("/api/v1/system/hci-clusters")
        || a.path.starts_with("/api/v1/git-credentials")
        || a.path.starts_with("/api/v1/webhooks")
        || (a.path.starts_with("/api/v1/agent-releases") && !a.method.eq_ignore_ascii_case("GET"))
        || a.path.ends_with("/self-update")
        || a.path.ends_with("/upgrade")
        || a.path.ends_with("/hci-spec")
        || a.path.ends_with("/hci-clone")
        || (a.method.eq_ignore_ascii_case("DELETE") && a.path == "/api/v1/machines/{machine_code}")
        || (a.method.eq_ignore_ascii_case("POST") && a.path == "/api/v1/machines/batch-delete"))
}

pub fn hash_password(plain: &str) -> ServiceResult<String> {
    if plain.len() < 6 {
        return Err(ServiceError::InvalidInput("密码长度至少 6 位".to_string()));
    }
    bcrypt::hash(plain, bcrypt::DEFAULT_COST)
        .map_err(|e| ServiceError::Internal(format!("密码加密失败: {e}")))
}

pub fn verify_password(plain: &str, hash: &str) -> bool {
    bcrypt::verify(plain, hash).unwrap_or(false)
}

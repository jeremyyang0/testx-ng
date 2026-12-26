use chrono::Utc;
use sqlx::postgres::PgRow;
use sqlx::Row;
use std::collections::HashSet;
use uuid::Uuid;

use super::{map_pg_err, PostgresStore};
use crate::domain;
use crate::store::{StoreError, StoreResult};

fn scan_user(row: &PgRow) -> StoreResult<domain::User> {
    Ok(domain::User {
        id: row.try_get("id").map_err(map_pg_err)?,
        username: row.try_get("username").map_err(map_pg_err)?,
        display_name: row.try_get("display_name").map_err(map_pg_err)?,
        email: row.try_get("email").map_err(map_pg_err)?,
        password_hash: row.try_get("password_hash").map_err(map_pg_err)?,
        is_active: row.try_get("is_active").map_err(map_pg_err)?,
        is_superuser: row.try_get("is_superuser").map_err(map_pg_err)?,
        roles: Vec::new(),
        last_login_at: row.try_get("last_login_at").map_err(map_pg_err)?,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

fn scan_role(row: &PgRow) -> StoreResult<domain::Role> {
    Ok(domain::Role {
        id: row.try_get("id").map_err(map_pg_err)?,
        code: row.try_get("code").map_err(map_pg_err)?,
        name: row.try_get("name").map_err(map_pg_err)?,
        description: row.try_get("description").map_err(map_pg_err)?,
        is_builtin: row.try_get("is_builtin").map_err(map_pg_err)?,
        user_count: 0,
        menu_count: 0,
        api_count: 0,
        created_at: row.try_get("created_at").map_err(map_pg_err)?,
        updated_at: row.try_get("updated_at").map_err(map_pg_err)?,
    })
}

impl PostgresStore {
    pub(crate) async fn pg_create_user(&self, mut user: domain::User) -> StoreResult<domain::User> {
        if user.id.trim().is_empty() {
            user.id = Uuid::new_v4().to_string();
        }
        user.username = user.username.trim().to_string();
        let row = sqlx::query(
            r#"
            INSERT INTO rbac_users (id, username, display_name, email, password_hash, is_active, is_superuser, last_login_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&user.id)
        .bind(&user.username)
        .bind(&user.display_name)
        .bind(&user.email)
        .bind(&user.password_hash)
        .bind(user.is_active)
        .bind(user.is_superuser)
        .bind(user.last_login_at)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        user.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        user.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(user)
    }

    pub(crate) async fn pg_update_user(&self, mut user: domain::User) -> StoreResult<domain::User> {
        user.username = user.username.trim().to_string();
        let row = sqlx::query(
            r#"
            UPDATE rbac_users
            SET username = $2, display_name = $3, email = $4, password_hash = $5,
                is_active = $6, is_superuser = $7, last_login_at = $8, updated_at = NOW()
            WHERE id = $1
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&user.id)
        .bind(&user.username)
        .bind(&user.display_name)
        .bind(&user.email)
        .bind(&user.password_hash)
        .bind(user.is_active)
        .bind(user.is_superuser)
        .bind(user.last_login_at)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        user.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        user.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(user)
    }

    pub(crate) async fn pg_get_user(&self, id: &str) -> StoreResult<domain::User> {
        let row = sqlx::query(
            r#"
            SELECT id, username, display_name, email, password_hash, is_active, is_superuser, last_login_at, created_at, updated_at
            FROM rbac_users WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_user(&row)
    }

    pub(crate) async fn pg_get_user_by_username(
        &self,
        username: &str,
    ) -> StoreResult<domain::User> {
        let row = sqlx::query(
            r#"
            SELECT id, username, display_name, email, password_hash, is_active, is_superuser, last_login_at, created_at, updated_at
            FROM rbac_users WHERE LOWER(username) = LOWER($1)
            "#,
        )
        .bind(username.trim())
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_user(&row)
    }

    pub(crate) async fn pg_list_users(&self) -> StoreResult<Vec<domain::User>> {
        let rows = sqlx::query(
            r#"
            SELECT id, username, display_name, email, password_hash, is_active, is_superuser, last_login_at, created_at, updated_at
            FROM rbac_users ORDER BY is_superuser DESC, created_at ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_user).collect()
    }

    pub(crate) async fn pg_delete_user(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM rbac_users WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_create_role(&self, mut role: domain::Role) -> StoreResult<domain::Role> {
        if role.id.trim().is_empty() {
            role.id = Uuid::new_v4().to_string();
        }
        role.code = role.code.trim().to_ascii_lowercase();
        role.name = role.name.trim().to_string();
        let row = sqlx::query(
            r#"
            INSERT INTO rbac_roles (id, code, name, description, is_builtin)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&role.id)
        .bind(&role.code)
        .bind(&role.name)
        .bind(&role.description)
        .bind(role.is_builtin)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        role.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        role.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(role)
    }

    pub(crate) async fn pg_update_role(&self, mut role: domain::Role) -> StoreResult<domain::Role> {
        role.code = role.code.trim().to_ascii_lowercase();
        role.name = role.name.trim().to_string();
        let row = sqlx::query(
            r#"
            UPDATE rbac_roles
            SET code = $2, name = $3, description = $4, updated_at = NOW()
            WHERE id = $1
            RETURNING created_at, updated_at
            "#,
        )
        .bind(&role.id)
        .bind(&role.code)
        .bind(&role.name)
        .bind(&role.description)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        role.created_at = row.try_get("created_at").map_err(map_pg_err)?;
        role.updated_at = row.try_get("updated_at").map_err(map_pg_err)?;
        Ok(role)
    }

    pub(crate) async fn pg_get_role(&self, id: &str) -> StoreResult<domain::Role> {
        let row = sqlx::query(
            "SELECT id, code, name, description, is_builtin, created_at, updated_at FROM rbac_roles WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_role(&row)
    }

    pub(crate) async fn pg_get_role_by_code(&self, code: &str) -> StoreResult<domain::Role> {
        let row = sqlx::query(
            "SELECT id, code, name, description, is_builtin, created_at, updated_at FROM rbac_roles WHERE LOWER(code) = LOWER($1)",
        )
        .bind(code.trim())
        .fetch_one(&self.pool)
        .await
        .map_err(map_pg_err)?;
        scan_role(&row)
    }

    pub(crate) async fn pg_list_roles(&self) -> StoreResult<Vec<domain::Role>> {
        let rows = sqlx::query(
            "SELECT id, code, name, description, is_builtin, created_at, updated_at FROM rbac_roles ORDER BY is_builtin DESC, created_at ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        rows.iter().map(scan_role).collect()
    }

    pub(crate) async fn pg_delete_role(&self, id: &str) -> StoreResult<()> {
        let res = sqlx::query("DELETE FROM rbac_roles WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_pg_err)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn pg_sync_api_routes(
        &self,
        routes: &[domain::APIRoute],
    ) -> StoreResult<usize> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        let mut keep_keys = HashSet::with_capacity(routes.len());
        let now = Utc::now();
        for r in routes {
            let method = r.method.trim().to_ascii_uppercase();
            let path = r.path.trim();
            if method.is_empty() || path.is_empty() {
                continue;
            }
            let id = if r.id.trim().is_empty() {
                Uuid::new_v4().to_string()
            } else {
                r.id.trim().to_string()
            };
            keep_keys.insert(format!("{method} {path}"));
            sqlx::query(
                r#"
                INSERT INTO rbac_apis (id, method, path, summary, tags, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6)
                ON CONFLICT (method, path) DO UPDATE
                SET summary = EXCLUDED.summary, tags = EXCLUDED.tags, updated_at = EXCLUDED.updated_at
                "#,
            )
            .bind(&id)
            .bind(&method)
            .bind(path)
            .bind(&r.summary)
            .bind(&r.tags)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }

        let existing = sqlx::query("SELECT id, method, path FROM rbac_apis")
            .fetch_all(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        for r in &existing {
            let id: String = r.try_get("id").map_err(map_pg_err)?;
            let method: String = r.try_get("method").map_err(map_pg_err)?;
            let path: String = r.try_get("path").map_err(map_pg_err)?;
            let key = format!("{} {}", method.to_ascii_uppercase(), path);
            if !keep_keys.contains(&key) {
                sqlx::query("DELETE FROM rbac_apis WHERE id = $1")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await
                    .map_err(map_pg_err)?;
            }
        }

        tx.commit().await.map_err(map_pg_err)?;
        Ok(keep_keys.len())
    }

    pub(crate) async fn pg_list_api_routes(&self) -> StoreResult<Vec<domain::APIRoute>> {
        let rows = sqlx::query(
            "SELECT id, method, path, summary, tags, updated_at FROM rbac_apis ORDER BY tags ASC, path ASC, method ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_pg_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            out.push(domain::APIRoute {
                id: r.try_get("id").map_err(map_pg_err)?,
                method: r.try_get("method").map_err(map_pg_err)?,
                path: r.try_get("path").map_err(map_pg_err)?,
                summary: r.try_get("summary").map_err(map_pg_err)?,
                tags: r.try_get("tags").map_err(map_pg_err)?,
                updated_at: r.try_get("updated_at").map_err(map_pg_err)?,
            });
        }
        Ok(out)
    }

    pub(crate) async fn pg_load_casbin_rules(&self) -> StoreResult<Vec<domain::CasbinRule>> {
        let rows =
            sqlx::query("SELECT ptype, v0, v1, v2, v3, v4, v5 FROM casbin_rule ORDER BY id ASC")
                .fetch_all(&self.pool)
                .await
                .map_err(map_pg_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            out.push(domain::CasbinRule {
                ptype: r.try_get("ptype").map_err(map_pg_err)?,
                v0: r.try_get("v0").map_err(map_pg_err)?,
                v1: r.try_get("v1").map_err(map_pg_err)?,
                v2: r.try_get("v2").map_err(map_pg_err)?,
                v3: r.try_get("v3").map_err(map_pg_err)?,
                v4: r.try_get("v4").map_err(map_pg_err)?,
                v5: r.try_get("v5").map_err(map_pg_err)?,
            });
        }
        Ok(out)
    }

    pub(crate) async fn pg_save_casbin_rules(
        &self,
        rules: &[domain::CasbinRule],
    ) -> StoreResult<()> {
        let mut tx = self.pool.begin().await.map_err(map_pg_err)?;
        sqlx::query("DELETE FROM casbin_rule")
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        for r in rules {
            sqlx::query(
                "INSERT INTO casbin_rule (ptype, v0, v1, v2, v3, v4, v5) VALUES ($1,$2,$3,$4,$5,$6,$7)",
            )
            .bind(&r.ptype)
            .bind(&r.v0)
            .bind(&r.v1)
            .bind(&r.v2)
            .bind(&r.v3)
            .bind(&r.v4)
            .bind(&r.v5)
            .execute(&mut *tx)
            .await
            .map_err(map_pg_err)?;
        }
        tx.commit().await.map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_add_casbin_rule(&self, rule: domain::CasbinRule) -> StoreResult<()> {
        sqlx::query(
            r#"
            INSERT INTO casbin_rule (ptype, v0, v1, v2, v3, v4, v5)
            SELECT $1, $2, $3, $4, $5, $6, $7
            WHERE NOT EXISTS (
                SELECT 1 FROM casbin_rule
                WHERE ptype = $1 AND v0 = $2 AND v1 = $3 AND v2 = $4 AND v3 = $5 AND v4 = $6 AND v5 = $7
            )
            "#,
        )
        .bind(&rule.ptype)
        .bind(&rule.v0)
        .bind(&rule.v1)
        .bind(&rule.v2)
        .bind(&rule.v3)
        .bind(&rule.v4)
        .bind(&rule.v5)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_remove_casbin_rule(&self, rule: domain::CasbinRule) -> StoreResult<()> {
        sqlx::query(
            "DELETE FROM casbin_rule WHERE ptype = $1 AND v0 = $2 AND v1 = $3 AND v2 = $4 AND v3 = $5 AND v4 = $6 AND v5 = $7",
        )
        .bind(&rule.ptype)
        .bind(&rule.v0)
        .bind(&rule.v1)
        .bind(&rule.v2)
        .bind(&rule.v3)
        .bind(&rule.v4)
        .bind(&rule.v5)
        .execute(&self.pool)
        .await
        .map_err(map_pg_err)?;
        Ok(())
    }

    pub(crate) async fn pg_remove_filtered_casbin_rules(
        &self,
        ptype: &str,
        field_index: usize,
        field_values: &[String],
    ) -> StoreResult<()> {
        let mut clauses = vec!["ptype = $1".to_string()];
        let mut binds: Vec<String> = vec![ptype.to_string()];
        let mut idx = 2usize;
        for (i, fv) in field_values.iter().enumerate() {
            let col = field_index + i;
            if col > 5 || fv.is_empty() {
                continue;
            }
            clauses.push(format!("v{col} = ${idx}"));
            binds.push(fv.clone());
            idx += 1;
        }
        let sql = format!("DELETE FROM casbin_rule WHERE {}", clauses.join(" AND "));
        let mut q = sqlx::query(&sql);
        for b in binds {
            q = q.bind(b);
        }
        q.execute(&self.pool).await.map_err(map_pg_err)?;
        Ok(())
    }
}

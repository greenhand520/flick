//! 数据库 schema 与迁移。
//!
//! 使用 `PRAGMA user_version` 记录 schema 版本；每次 `migrate` 只做向前迁移。

use rusqlite::Connection;

use crate::error::DataError;

/// 当前程序支持的数据库 schema 版本。
/// 当前数据库结构版本。v2 增加步进/单位列与使用统计表；v3 增加插件命名空间 KV 表。
pub const SCHEMA_VERSION: i64 = 4;

/// 打开连接后需要统一设置的 PRAGMA（见设计文档 §7.2 / §10.1）。
pub fn apply_pragmas(conn: &Connection) -> Result<(), DataError> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;",
    )?;
    Ok(())
}

/// 建表语句（version 1）。
const MIGRATION_V1: &str = "
CREATE TABLE IF NOT EXISTS plugins (
    plugin_id          TEXT PRIMARY KEY,
    installed_version  TEXT NOT NULL DEFAULT '',
    decl_version       TEXT NOT NULL DEFAULT '',
    schema_fingerprint TEXT NOT NULL DEFAULT '',
    status             TEXT NOT NULL DEFAULT 'installed',
    uninstalled_at     TEXT,
    updated_at         TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS setting_decls (
    namespace      TEXT NOT NULL,
    key            TEXT NOT NULL,
    label          TEXT NOT NULL DEFAULT '',
    description    TEXT NOT NULL DEFAULT '',
    type_tag       TEXT NOT NULL,
    min_value      INTEGER,
    max_value      INTEGER,
    variants_json  TEXT,
    default_tag    TEXT,
    default_text   TEXT,
    secret         INTEGER NOT NULL DEFAULT 0,
    schema_version INTEGER NOT NULL DEFAULT 0,
    renamed_from   TEXT,
    state          TEXT NOT NULL DEFAULT 'active',
    PRIMARY KEY (namespace, key)
);

CREATE TABLE IF NOT EXISTS setting_values (
    namespace  TEXT NOT NULL,
    key        TEXT NOT NULL,
    type_tag   TEXT NOT NULL,
    value_text TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (namespace, key)
);

CREATE TABLE IF NOT EXISTS secret_values (
    namespace      TEXT NOT NULL,
    key            TEXT NOT NULL,
    key_id         TEXT NOT NULL,
    crypto_version INTEGER NOT NULL,
    nonce          BLOB NOT NULL,
    ciphertext     BLOB NOT NULL,
    revision       INTEGER NOT NULL,
    updated_at     TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (namespace, key)
);

CREATE TABLE IF NOT EXISTS namespaces (
    namespace      TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL DEFAULT 0,
    revision       INTEGER NOT NULL DEFAULT 0,
    updated_at     TEXT NOT NULL DEFAULT ''
);
";

/// v2 迁移：设置声明补步进与单位列，并新建使用统计表。
///
/// 用 `ALTER TABLE ADD COLUMN` 而不是重建表：SQLite 原生支持、不丢数据，
/// 重建要复制五张表，风险远高于收益。
const MIGRATION_V2: &str = "
ALTER TABLE setting_decls ADD COLUMN step_value INTEGER;
ALTER TABLE setting_decls ADD COLUMN unit_text TEXT;

CREATE TABLE IF NOT EXISTS action_usage (
    action_id      TEXT PRIMARY KEY,
    last_used_secs INTEGER NOT NULL DEFAULT 0,
    count          INTEGER NOT NULL DEFAULT 0,
    score          REAL NOT NULL DEFAULT 0
);
";

/// v3 迁移：插件命名空间键值表。
const MIGRATION_V3: &str = "
CREATE TABLE IF NOT EXISTS plugin_kv (
    plugin_id      TEXT NOT NULL,
    key            TEXT NOT NULL,
    value_json     TEXT NOT NULL,
    updated_at_secs INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (plugin_id, key)
);
";

/// v4 迁移：`action_usage` 主键改为 `(action_id, item_id)`，加句柄与展示覆盖列。
const MIGRATION_V4: &str = "
CREATE TABLE action_usage_v4 (
    action_id      TEXT NOT NULL,
    item_id        TEXT NOT NULL DEFAULT '',
    handle_json    TEXT,
    title_override TEXT,
    icon_override  TEXT,
    plugin_id_override   TEXT,
    plugin_name_override TEXT,
    last_used_secs INTEGER NOT NULL DEFAULT 0,
    count          INTEGER NOT NULL DEFAULT 0,
    score          REAL NOT NULL DEFAULT 0,
    PRIMARY KEY (action_id, item_id)
);
INSERT INTO action_usage_v4 (action_id, item_id, last_used_secs, count, score)
    SELECT action_id, '', last_used_secs, count, score FROM action_usage;
DROP TABLE action_usage;
ALTER TABLE action_usage_v4 RENAME TO action_usage;
";

/// 迁移数据库到 [`SCHEMA_VERSION`]。
pub fn migrate(conn: &Connection) -> Result<(), DataError> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current > SCHEMA_VERSION {
        return Err(DataError::UnsupportedSchema(current));
    }
    if current < 1 {
        conn.execute_batch(MIGRATION_V1)?;
    }
    if current < 2 {
        conn.execute_batch(MIGRATION_V2)?;
    }
    if current < 3 {
        conn.execute_batch(MIGRATION_V3)?;
    }
    if current < 4 {
        conn.execute_batch(MIGRATION_V4)?;
    }
    if current < SCHEMA_VERSION {
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    /// 迁移后 `setting_decls` 必须多出 `step_value` 与 `unit_text` 两列。
    #[test]
    fn migration_adds_step_and_unit_columns() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        apply_pragmas(&conn).expect("pragmas");
        migrate(&conn).expect("migrate");
        let mut stmt = conn
            .prepare("PRAGMA table_info(setting_decls)")
            .expect("table info");
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .expect("rows")
            .filter_map(Result::ok)
            .collect();
        assert!(columns.iter().any(|name| name == "step_value"), "{columns:?}");
        assert!(columns.iter().any(|name| name == "unit_text"), "{columns:?}");
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, SCHEMA_VERSION);
    }

    /// 迁移必须建出 `action_usage` 表，供使用统计持久化。
    #[test]
    fn migration_creates_action_usage_table() {
        let conn = Connection::open_in_memory().expect("in-memory database");
        apply_pragmas(&conn).expect("pragmas");
        migrate(&conn).expect("migrate");
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'action_usage'",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(count, 1);
    }
}

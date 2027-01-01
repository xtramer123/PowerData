//! SQLite connector (read-only via bundled rusqlite).

use super::{
    finalize_table_types, quote_ident, CatalogKind, CatalogObject, DbCredentials, DbEngine,
    DbLoadResult,
};
use crate::data::table::{Cardinality, Column, Relationship, Table};
use crate::data::value::{DataType, Value};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashSet;

fn open_readonly(creds: &DbCredentials) -> Result<Connection, String> {
    let path = &creds.profile.sqlite_path;
    if path.as_os_str().is_empty() {
        return Err("Selecciona un archivo de base de datos SQLite.".into());
    }
    if !path.exists() {
        return Err(format!("No existe el archivo: {}", path.display()));
    }
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("No se pudo abrir SQLite ({}): {e}", path.display()))
}

pub fn test_connection(creds: &DbCredentials) -> Result<String, String> {
    let conn = open_readonly(creds)?;
    let ver: String = conn
        .query_row("SELECT sqlite_version()", [], |r| r.get(0))
        .map_err(|e| format!("Error consultando versión de SQLite: {e}"))?;
    Ok(format!("Conexión exitosa — SQLite {ver} (solo lectura)"))
}

pub fn list_objects(creds: &DbCredentials) -> Result<Vec<CatalogObject>, String> {
    let conn = open_readonly(creds)?;
    let mut stmt = conn
        .prepare(
            "SELECT name, type FROM sqlite_master \
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
             ORDER BY type, name",
        )
        .map_err(|e| format!("Error listando objetos SQLite: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            let name: String = row.get(0)?;
            let kind_str: String = row.get(1)?;
            let kind = if kind_str.eq_ignore_ascii_case("view") {
                CatalogKind::View
            } else {
                CatalogKind::Table
            };
            Ok(CatalogObject {
                schema: String::new(),
                name,
                kind,
            })
        })
        .map_err(|e| format!("Error leyendo catálogo SQLite: {e}"))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| format!("Error leyendo fila de catálogo: {e}"))?);
    }
    Ok(out)
}

pub fn query_to_table(
    creds: &DbCredentials,
    table_name: &str,
    sql: &str,
    row_limit: Option<usize>,
) -> Result<DbLoadResult, String> {
    let conn = open_readonly(creds)?;
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("Error preparando consulta SQLite: {e}"))?;
    let col_names: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
    let col_count = col_names.len();
    let mut cols: Vec<Column> = col_names
        .into_iter()
        .map(|name| Column::new(name, DataType::Any, Vec::new()))
        .collect();

    let mut rows = stmt
        .query([])
        .map_err(|e| format!("Error ejecutando consulta SQLite: {e}"))?;
    let mut count = 0usize;
    let mut truncated = false;

    while let Some(row) = rows
        .next()
        .map_err(|e| format!("Error leyendo fila SQLite: {e}"))?
    {
        if row_limit.is_some_and(|lim| count >= lim) {
            truncated = true;
            break;
        }
        for i in 0..col_count {
            let v = match row.get_ref(i) {
                Ok(ValueRef::Null) => Value::Null,
                Ok(ValueRef::Integer(n)) => Value::Int(n),
                Ok(ValueRef::Real(f)) => Value::Float(f),
                Ok(ValueRef::Text(b)) => Value::from_raw(&String::from_utf8_lossy(b)),
                Ok(ValueRef::Blob(b)) => Value::text(format!("<{} bytes>", b.len())),
                Err(e) => Value::error(format!("Error SQLite: {e}")),
            };
            cols[i].values.push(v);
        }
        count += 1;
    }

    let mut table = Table::new(table_name, cols);
    finalize_table_types(&mut table);
    Ok(DbLoadResult { table, truncated })
}

pub fn list_foreign_keys(
    creds: &DbCredentials,
    selected: &[CatalogObject],
) -> Result<Vec<Relationship>, String> {
    let conn = open_readonly(creds)?;
    let selected_names: HashSet<&str> = selected.iter().map(|o| o.name.as_str()).collect();
    let mut rels = Vec::new();

    for obj in selected {
        if obj.kind != CatalogKind::Table {
            continue;
        }
        let sql = format!(
            "PRAGMA foreign_key_list({})",
            quote_ident(DbEngine::Sqlite, &obj.name)
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("Error leyendo FKs de {}: {e}", obj.name))?;
        let rows = stmt
            .query_map([], |row| {
                let to_table: String = row.get(2)?;
                let from_col: String = row.get(3)?;
                let to_col: Option<String> = row.get(4)?;
                Ok((to_table, from_col, to_col))
            })
            .map_err(|e| format!("Error consultando FKs de {}: {e}", obj.name))?;

        for r in rows {
            let (to_table, from_col, to_col) =
                r.map_err(|e| format!("Error leyendo FK de {}: {e}", obj.name))?;
            if selected_names.contains(to_table.as_str()) {
                if let Some(to_col) = to_col {
                    rels.push(Relationship {
                        from_table: obj.name.clone(),
                        from_col,
                        to_table,
                        to_col,
                        cardinality: Cardinality::ManyToOne,
                    });
                }
            }
        }
    }
    Ok(rels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::db::{
        list_foreign_keys as db_list_fks, list_objects as db_list_objects,
        load_object as db_load_object, run_custom_sql, DbConnectionProfile, DbQueryMode, DbSecret,
        SqlServerAuth, TlsMode,
    };
    use crate::data::import::SourceSpec;
    use crate::data::query::Query;
    use std::path::PathBuf;

    fn temp_sqlite_path(tag: &str) -> PathBuf {
        let pid = std::process::id();
        std::env::temp_dir().join(format!("powerdata_test_{pid}_{tag}.sqlite"))
    }

    #[test]
    fn sqlite_end_to_end_readonly_limit_fk_and_refresh() {
        let path = temp_sqlite_path("e2e");
        let _ = std::fs::remove_file(&path);

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "PRAGMA foreign_keys = ON;
                 CREATE TABLE clientes (id INTEGER PRIMARY KEY, nombre TEXT, activo INTEGER);
                 CREATE TABLE pedidos (
                     id INTEGER PRIMARY KEY,
                     cliente_id INTEGER NOT NULL REFERENCES clientes(id),
                     monto REAL
                 );
                 CREATE VIEW v_resumen AS SELECT id, monto FROM pedidos;
                 INSERT INTO clientes VALUES (1, 'Ana', 1), (2, 'Luis', 0);
                 INSERT INTO pedidos VALUES (10, 1, 100.5), (11, 1, 50.25), (12, 2, 75.0);",
            )
            .unwrap();
        }

        let creds = DbCredentials {
            profile: DbConnectionProfile {
                id: "t".into(),
                name: "Test SQLite".into(),
                engine: DbEngine::Sqlite,
                host: String::new(),
                port: 0,
                database: String::new(),
                username: String::new(),
                sqlite_path: path.clone(),
                tls: TlsMode::Disabled,
                mssql_auth: SqlServerAuth::EntraDeveloperTools,
            },
            secret: DbSecret::default(),
            row_limit: None,
        };

        let ver = test_connection(&creds).unwrap();
        assert!(ver.contains("SQLite"));

        let objs = db_list_objects(&creds).unwrap();
        assert_eq!(objs.len(), 3);
        assert!(objs.iter().any(|o| o.name == "clientes" && o.kind == CatalogKind::Table));
        assert!(objs.iter().any(|o| o.name == "pedidos" && o.kind == CatalogKind::Table));
        assert!(objs.iter().any(|o| o.name == "v_resumen" && o.kind == CatalogKind::View));

        let pedidos_obj = objs.iter().find(|o| o.name == "pedidos").unwrap().clone();
        let clientes_obj = objs.iter().find(|o| o.name == "clientes").unwrap().clone();

        // Row limit & truncation
        let limited = db_load_object(&creds, &pedidos_obj, Some(2)).unwrap();
        assert_eq!(limited.table.row_count(), 2);
        assert!(limited.truncated);
        assert_eq!(limited.table.columns[2].dtype, DataType::Decimal);

        let full = db_load_object(&creds, &pedidos_obj, None).unwrap();
        assert_eq!(full.table.row_count(), 3);
        assert!(!full.truncated);

        // Custom SQL SELECT & WITH
        let custom = run_custom_sql(
            &creds,
            "Totals",
            "WITH p AS (SELECT cliente_id, monto FROM pedidos) SELECT cliente_id, SUM(monto) AS total FROM p GROUP BY cliente_id ORDER BY cliente_id",
            Some(10),
        )
        .unwrap();
        assert_eq!(custom.table.row_count(), 2);
        assert!(!custom.truncated);
        assert_eq!(custom.table.columns[0].values[0], Value::Int(1));
        assert_eq!(custom.table.columns[1].values[0], Value::Float(150.75));

        // Read-only rejection
        assert!(run_custom_sql(&creds, "bad", "DELETE FROM pedidos", None).is_err());
        assert!(run_custom_sql(&creds, "bad", "DROP TABLE pedidos", None).is_err());

        // FK auto-detection
        let rels = db_list_fks(&creds, &[clientes_obj, pedidos_obj.clone()]).unwrap();
        assert_eq!(rels.len(), 1);
        assert_eq!(rels[0].from_table, "pedidos");
        assert_eq!(rels[0].from_col, "cliente_id");
        assert_eq!(rels[0].to_table, "clientes");
        assert_eq!(rels[0].to_col, "id");
        assert_eq!(rels[0].cardinality, Cardinality::ManyToOne);

        // Query::refresh()
        let mut q = Query::new(
            "pedidos",
            SourceSpec::Database {
                credentials: creds.clone(),
                query: DbQueryMode::Table {
                    schema: String::new(),
                    name: "pedidos".into(),
                },
            },
            full.table,
            Vec::new(),
        );
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute("INSERT INTO pedidos VALUES (13, 2, 200.0)", [])
                .unwrap();
        }
        q.refresh().unwrap();
        assert_eq!(q.base.row_count(), 4);

        let _ = std::fs::remove_file(&path);
    }
}

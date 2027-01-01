//! MySQL / MariaDB connector (pure-Rust TLS via rustls + mysql_async).

use super::{
    ensure_crypto_provider, finalize_table_types, CatalogKind, CatalogObject, DbCredentials,
    DbLoadResult, TlsMode, CONNECT_TIMEOUT,
};
use crate::data::table::{Cardinality, Column, Relationship, Table};
use crate::data::value::{DataType, Value};
use chrono::NaiveDate;
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, OptsBuilder, SslOpts, Value as MyValue};
use std::collections::HashMap;

async fn connect(creds: &DbCredentials) -> Result<Conn, String> {
    let p = &creds.profile;
    if p.host.trim().is_empty() {
        return Err("Ingresa el host de MySQL / MariaDB.".into());
    }
    let mut opts = OptsBuilder::default()
        .ip_or_hostname(p.host.trim())
        .tcp_port(if p.port == 0 { 3306 } else { p.port })
        .prefer_socket(false);

    if !p.database.trim().is_empty() {
        opts = opts.db_name(Some(p.database.trim()));
    }
    if !p.username.trim().is_empty() {
        opts = opts.user(Some(p.username.trim()));
    }
    if let Some(pw) = creds.secret.password() {
        opts = opts.pass(Some(pw));
    }

    match p.tls {
        TlsMode::Strict | TlsMode::Required => {
            ensure_crypto_provider();
            opts = opts.ssl_opts(Some(SslOpts::default()));
        }
        TlsMode::TrustServerCert => {
            ensure_crypto_provider();
            let ssl = SslOpts::default()
                .with_danger_accept_invalid_certs(true)
                .with_danger_skip_domain_validation(true);
            opts = opts.ssl_opts(Some(ssl));
        }
        TlsMode::Disabled => {
            opts = opts.ssl_opts(None::<SslOpts>);
        }
    }

    tokio::time::timeout(CONNECT_TIMEOUT, Conn::new(opts))
        .await
        .map_err(|_| "Tiempo de espera agotado al conectar con MySQL / MariaDB.".to_string())?
        .map_err(|e| format!("Error conectando a MySQL / MariaDB: {e}"))
}

async fn begin_readonly(conn: &mut Conn) -> Result<(), String> {
    conn.query_drop("SET SESSION TRANSACTION READ ONLY")
        .await
        .map_err(|e| format!("No se pudo fijar sesión solo lectura: {e}"))?;
    conn.query_drop("START TRANSACTION READ ONLY")
        .await
        .map_err(|e| format!("No se pudo iniciar transacción solo lectura: {e}"))
}

async fn close_readonly(mut conn: Conn) {
    let _ = conn.query_drop("ROLLBACK").await;
    let _ = conn.disconnect().await;
}

pub async fn test_connection(creds: &DbCredentials) -> Result<String, String> {
    let mut conn = connect(creds).await?;
    begin_readonly(&mut conn).await?;
    let res: Result<Option<String>, _> = conn.query_first("SELECT VERSION()").await;
    close_readonly(conn).await;
    let ver = res
        .map_err(|e| format!("Error verificando MySQL / MariaDB: {e}"))?
        .unwrap_or_else(|| "desconocida".into());
    Ok(format!(
        "Conexión exitosa — MySQL/MariaDB {ver} (solo lectura)"
    ))
}

pub async fn list_objects(creds: &DbCredentials) -> Result<Vec<CatalogObject>, String> {
    let mut conn = connect(creds).await?;
    begin_readonly(&mut conn).await?;
    let res: Result<Vec<(String, String, String)>, _> = conn
        .query(
            "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE \
             FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = DATABASE() \
             ORDER BY TABLE_TYPE, TABLE_NAME",
        )
        .await;
    close_readonly(conn).await;
    let rows = res.map_err(|e| format!("Error listando tablas de MySQL / MariaDB: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|(schema, name, kind_str)| {
            let kind = if kind_str.to_ascii_uppercase().contains("VIEW") {
                CatalogKind::View
            } else {
                CatalogKind::Table
            };
            CatalogObject { schema, name, kind }
        })
        .collect())
}

pub async fn query_to_table(
    creds: &DbCredentials,
    table_name: &str,
    sql: &str,
    row_limit: Option<usize>,
) -> Result<DbLoadResult, String> {
    let mut conn = connect(creds).await?;
    if let Err(e) = begin_readonly(&mut conn).await {
        close_readonly(conn).await;
        return Err(e);
    }

    let mut cols: Vec<Column> = Vec::new();
    let mut count = 0usize;
    let mut truncated = false;

    let query_err: Option<String> = {
        match conn.query_iter(sql).await {
            Ok(mut result) => {
                cols = result
                    .columns_ref()
                    .iter()
                    .map(|c| Column::new(c.name_str().into_owned(), DataType::Any, Vec::new()))
                    .collect();
                let mut err = None;
                loop {
                    match result.next().await {
                        Ok(Some(row)) => {
                            if row_limit.is_some_and(|lim| count >= lim) {
                                truncated = true;
                                break;
                            }
                            let values = row.unwrap();
                            for (i, mv) in values.into_iter().enumerate() {
                                if let Some(col) = cols.get_mut(i) {
                                    col.values.push(mysql_value_to_value(mv));
                                }
                            }
                            count += 1;
                        }
                        Ok(None) => break,
                        Err(e) => {
                            err = Some(format!("Error leyendo filas de MySQL / MariaDB: {e}"));
                            break;
                        }
                    }
                }
                let _ = result.drop_result().await;
                err
            }
            Err(e) => Some(format!("Error ejecutando consulta MySQL / MariaDB: {e}")),
        }
    };

    close_readonly(conn).await;
    if let Some(e) = query_err {
        return Err(e);
    }

    let mut table = Table::new(table_name, cols);
    finalize_table_types(&mut table);
    Ok(DbLoadResult { table, truncated })
}

fn mysql_value_to_value(v: MyValue) -> Value {
    match v {
        MyValue::NULL => Value::Null,
        MyValue::Int(i) => Value::Int(i),
        MyValue::UInt(u) => i64::try_from(u)
            .map(Value::Int)
            .unwrap_or_else(|_| Value::Float(u as f64)),
        MyValue::Float(f) => Value::Float(f64::from(f)),
        MyValue::Double(d) => Value::Float(d),
        MyValue::Bytes(b) => match String::from_utf8(b) {
            Ok(s) => Value::from_raw(&s),
            Err(e) => Value::text(format!("<{} bytes>", e.into_bytes().len())),
        },
        MyValue::Date(year, month, day, hour, min, sec, us) => {
            let Some(date) = NaiveDate::from_ymd_opt(i32::from(year), u32::from(month), u32::from(day))
            else {
                return Value::text(format!(
                    "{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}"
                ));
            };
            if hour == 0 && min == 0 && sec == 0 && us == 0 {
                Value::Date(date)
            } else if let Some(dt) =
                date.and_hms_micro_opt(u32::from(hour), u32::from(min), u32::from(sec), us)
            {
                Value::DateTime(dt)
            } else {
                Value::Date(date)
            }
        }
        MyValue::Time(neg, days, hours, mins, secs, _us) => {
            let sign = if neg { "-" } else { "" };
            let total_h = u64::from(days) * 24 + u64::from(hours);
            Value::text(format!("{sign}{total_h:02}:{mins:02}:{secs:02}"))
        }
    }
}

pub async fn list_foreign_keys(
    creds: &DbCredentials,
    selected: &[CatalogObject],
) -> Result<Vec<Relationship>, String> {
    let mut conn = connect(creds).await?;
    begin_readonly(&mut conn).await?;
    let res: Result<Vec<(String, String, String, String)>, _> = conn
        .query(
            "SELECT TABLE_NAME, COLUMN_NAME, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
             FROM information_schema.KEY_COLUMN_USAGE \
             WHERE TABLE_SCHEMA = DATABASE() \
               AND REFERENCED_TABLE_NAME IS NOT NULL \
               AND REFERENCED_COLUMN_NAME IS NOT NULL",
        )
        .await;
    close_readonly(conn).await;
    let rows = res.map_err(|e| format!("Error leyendo relaciones de MySQL / MariaDB: {e}"))?;

    let selected_map: HashMap<String, &str> = selected
        .iter()
        .map(|o| (o.name.to_ascii_lowercase(), o.name.as_str()))
        .collect();
    Ok(rows
        .into_iter()
        .filter_map(|(from_t, from_col, to_t, to_col)| {
            let from_match = selected_map.get(&from_t.to_ascii_lowercase()).copied();
            let to_match = selected_map.get(&to_t.to_ascii_lowercase()).copied();
            if from_match.is_none() && to_match.is_none() {
                return None;
            }
            Some(Relationship {
                from_table: from_match.unwrap_or(&from_t).to_string(),
                from_col,
                to_table: to_match.unwrap_or(&to_t).to_string(),
                to_col,
                cardinality: Cardinality::ManyToOne,
            })
        })
        .collect())
}

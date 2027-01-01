//! PostgreSQL connector (pure-Rust TLS via rustls + tokio-postgres-rustls).

use super::{
    build_root_store, ensure_crypto_provider, finalize_table_types, CatalogKind, CatalogObject,
    DbCredentials, DbLoadResult, NoCertVerification, TlsMode, CONNECT_TIMEOUT,
    STATEMENT_TIMEOUT_SECS,
};
use crate::data::table::{Cardinality, Column, Relationship, Table};
use crate::data::value::{is_midnight, DataType, Value};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use futures_util::TryStreamExt;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use std::collections::HashSet;
use std::sync::Arc;
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{Client, NoTls, Row};
use tokio_postgres_rustls::MakeRustlsConnect;

async fn connect(creds: &DbCredentials) -> Result<Client, String> {
    let p = &creds.profile;
    if p.host.trim().is_empty() {
        return Err("Ingresa el host de PostgreSQL.".into());
    }
    let mut cfg = tokio_postgres::Config::new();
    cfg.host(p.host.trim());
    cfg.port(if p.port == 0 { 5432 } else { p.port });
    if !p.database.trim().is_empty() {
        cfg.dbname(p.database.trim());
    }
    if !p.username.trim().is_empty() {
        cfg.user(p.username.trim());
    }
    if let Some(pw) = creds.secret.password() {
        cfg.password(pw);
    }
    cfg.application_name("PowerData");
    cfg.connect_timeout(CONNECT_TIMEOUT);

    match p.tls {
        TlsMode::Disabled => {
            cfg.ssl_mode(tokio_postgres::config::SslMode::Disable);
            let (client, conn) = tokio::time::timeout(CONNECT_TIMEOUT, cfg.connect(NoTls))
                .await
                .map_err(|_| "Tiempo de espera agotado al conectar con PostgreSQL.".to_string())?
                .map_err(|e| format!("Error conectando a PostgreSQL: {e}"))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(client)
        }
        TlsMode::Strict | TlsMode::Required | TlsMode::TrustServerCert => {
            ensure_crypto_provider();
            cfg.ssl_mode(tokio_postgres::config::SslMode::Require);
            let rustls_cfg = if p.tls == TlsMode::TrustServerCert {
                rustls::ClientConfig::builder()
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(NoCertVerification))
                    .with_no_client_auth()
            } else {
                rustls::ClientConfig::builder()
                    .with_root_certificates(build_root_store())
                    .with_no_client_auth()
            };
            let tls = MakeRustlsConnect::new(rustls_cfg);
            let (client, conn) = tokio::time::timeout(CONNECT_TIMEOUT, cfg.connect(tls))
                .await
                .map_err(|_| "Tiempo de espera agotado al conectar con PostgreSQL.".to_string())?
                .map_err(|e| format!("Error conectando a PostgreSQL (TLS): {e}"))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(client)
        }
    }
}

async fn begin_readonly(client: &Client) -> Result<(), String> {
    client
        .batch_execute(&format!(
            "BEGIN TRANSACTION READ ONLY; SET LOCAL statement_timeout = '{}';",
            STATEMENT_TIMEOUT_SECS * 1000
        ))
        .await
        .map_err(|e| format!("No se pudo iniciar transacción de solo lectura: {e}"))
}

async fn rollback_quiet(client: &Client) {
    let _ = client.batch_execute("ROLLBACK;").await;
}

pub async fn test_connection(creds: &DbCredentials) -> Result<String, String> {
    let client = connect(creds).await?;
    begin_readonly(&client).await?;
    let res = client
        .query_one("SELECT current_setting('server_version')", &[])
        .await;
    rollback_quiet(&client).await;
    let row = res.map_err(|e| format!("Error verificando PostgreSQL: {e}"))?;
    let ver: String = row.get(0);
    Ok(format!("Conexión exitosa — PostgreSQL {ver} (solo lectura)"))
}

pub async fn list_objects(creds: &DbCredentials) -> Result<Vec<CatalogObject>, String> {
    let client = connect(creds).await?;
    begin_readonly(&client).await?;
    let res = client
        .query(
            "SELECT table_schema, table_name, table_type \
             FROM information_schema.tables \
             WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
             ORDER BY table_schema, table_name",
            &[],
        )
        .await;
    rollback_quiet(&client).await;
    let rows = res.map_err(|e| format!("Error listando tablas de PostgreSQL: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let schema: String = r.get(0);
            let name: String = r.get(1);
            let kind_str: String = r.get(2);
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
    let client = connect(creds).await?;
    begin_readonly(&client).await?;

    let stmt = match client.prepare(sql).await {
        Ok(s) => s,
        Err(e) => {
            rollback_quiet(&client).await;
            return Err(format!("Error preparando consulta PostgreSQL: {e}"));
        }
    };

    let mut cols: Vec<Column> = stmt
        .columns()
        .iter()
        .map(|c| Column::new(c.name().to_string(), DataType::Any, Vec::new()))
        .collect();
    let col_types: Vec<Type> = stmt.columns().iter().map(|c| c.type_().clone()).collect();

    let mut count = 0usize;
    let mut truncated = false;

    let stream_res = client
        .query_raw(&stmt, std::iter::empty::<&(dyn ToSql + Sync)>())
        .await;
    match stream_res {
        Ok(stream) => {
            tokio::pin!(stream);
            loop {
                match stream.try_next().await {
                    Ok(Some(row)) => {
                        if row_limit.is_some_and(|lim| count >= lim) {
                            truncated = true;
                            break;
                        }
                        for (i, ty) in col_types.iter().enumerate() {
                            cols[i].values.push(extract_value(&row, i, ty));
                        }
                        count += 1;
                    }
                    Ok(None) => break,
                    Err(e) => {
                        drop(stream);
                        rollback_quiet(&client).await;
                        return Err(format!("Error leyendo filas de PostgreSQL: {e}"));
                    }
                }
            }
        }
        Err(e) => {
            rollback_quiet(&client).await;
            return Err(format!("Error ejecutando consulta PostgreSQL: {e}"));
        }
    }

    rollback_quiet(&client).await;
    let mut table = Table::new(table_name, cols);
    finalize_table_types(&mut table);
    Ok(DbLoadResult { table, truncated })
}

fn extract_value(row: &Row, idx: usize, ty: &Type) -> Value {
    match *ty {
        Type::BOOL => match row.try_get::<_, Option<bool>>(idx) {
            Ok(Some(b)) => Value::Bool(b),
            Ok(None) => Value::Null,
            Err(_) => Value::Null,
        },
        Type::INT2 => match row.try_get::<_, Option<i16>>(idx) {
            Ok(Some(v)) => Value::Int(i64::from(v)),
            Ok(None) => Value::Null,
            Err(_) => Value::Null,
        },
        Type::INT4 => match row.try_get::<_, Option<i32>>(idx) {
            Ok(Some(v)) => Value::Int(i64::from(v)),
            Ok(None) => Value::Null,
            Err(_) => Value::Null,
        },
        Type::INT8 => match row.try_get::<_, Option<i64>>(idx) {
            Ok(Some(v)) => Value::Int(v),
            Ok(None) => Value::Null,
            Err(_) => Value::Null,
        },
        Type::FLOAT4 => match row.try_get::<_, Option<f32>>(idx) {
            Ok(Some(v)) => Value::Float(f64::from(v)),
            Ok(None) => Value::Null,
            Err(_) => Value::Null,
        },
        Type::FLOAT8 => match row.try_get::<_, Option<f64>>(idx) {
            Ok(Some(v)) => Value::Float(v),
            Ok(None) => Value::Null,
            Err(_) => Value::Null,
        },
        Type::NUMERIC => match row.try_get::<_, Option<Decimal>>(idx) {
            Ok(Some(d)) => d
                .to_f64()
                .map(Value::Float)
                .unwrap_or_else(|| Value::text(d.to_string())),
            Ok(None) => Value::Null,
            Err(_) => fallback_text(row, idx),
        },
        Type::DATE => match row.try_get::<_, Option<NaiveDate>>(idx) {
            Ok(Some(d)) => Value::Date(d),
            Ok(None) => Value::Null,
            Err(_) => fallback_text(row, idx),
        },
        Type::TIMESTAMP => match row.try_get::<_, Option<NaiveDateTime>>(idx) {
            Ok(Some(dt)) if is_midnight(&dt) => Value::Date(dt.date()),
            Ok(Some(dt)) => Value::DateTime(dt),
            Ok(None) => Value::Null,
            Err(_) => fallback_text(row, idx),
        },
        Type::TIMESTAMPTZ => match row.try_get::<_, Option<DateTime<Utc>>>(idx) {
            Ok(Some(dt)) => Value::DateTime(dt.naive_utc()),
            Ok(None) => Value::Null,
            Err(_) => fallback_text(row, idx),
        },
        Type::JSON | Type::JSONB => match row.try_get::<_, Option<serde_json::Value>>(idx) {
            Ok(Some(v)) => Value::text(v.to_string()),
            Ok(None) => Value::Null,
            Err(_) => fallback_text(row, idx),
        },
        Type::BYTEA => match row.try_get::<_, Option<Vec<u8>>>(idx) {
            Ok(Some(b)) => Value::text(format!("<{} bytes>", b.len())),
            Ok(None) => Value::Null,
            Err(_) => Value::Null,
        },
        _ => fallback_text(row, idx),
    }
}

fn fallback_text(row: &Row, idx: usize) -> Value {
    match row.try_get::<_, Option<String>>(idx) {
        Ok(Some(s)) => Value::text(s),
        Ok(None) => Value::Null,
        Err(_) => Value::Null,
    }
}

pub async fn list_foreign_keys(
    creds: &DbCredentials,
    selected: &[CatalogObject],
) -> Result<Vec<Relationship>, String> {
    let client = connect(creds).await?;
    begin_readonly(&client).await?;
    let res = client
        .query(
            "SELECT \
                src_ns.nspname AS from_schema, \
                src_tbl.relname AS from_table, \
                src_att.attname AS from_col, \
                dst_ns.nspname AS to_schema, \
                dst_tbl.relname AS to_table, \
                dst_att.attname AS to_col \
             FROM pg_constraint con \
             JOIN pg_class src_tbl ON src_tbl.oid = con.conrelid \
             JOIN pg_namespace src_ns ON src_ns.oid = src_tbl.relnamespace \
             JOIN pg_class dst_tbl ON dst_tbl.oid = con.confrelid \
             JOIN pg_namespace dst_ns ON dst_ns.oid = dst_tbl.relnamespace \
             JOIN LATERAL unnest(con.conkey, con.confkey) AS cols(src_attnum, dst_attnum) ON true \
             JOIN pg_attribute src_att ON src_att.attrelid = src_tbl.oid AND src_att.attnum = cols.src_attnum \
             JOIN pg_attribute dst_att ON dst_att.attrelid = dst_tbl.oid AND dst_att.attnum = cols.dst_attnum \
             WHERE con.contype = 'f'",
            &[],
        )
        .await;
    rollback_quiet(&client).await;
    let rows = res.map_err(|e| format!("Error leyendo relaciones de PostgreSQL: {e}"))?;

    let selected_pairs: HashSet<(&str, &str)> = selected
        .iter()
        .map(|o| (o.schema.as_str(), o.name.as_str()))
        .collect();

    let mut out = Vec::new();
    for r in rows {
        let from_schema: String = r.get(0);
        let from_table: String = r.get(1);
        let from_col: String = r.get(2);
        let to_schema: String = r.get(3);
        let to_table: String = r.get(4);
        let to_col: String = r.get(5);
        if selected_pairs.contains(&(from_schema.as_str(), from_table.as_str()))
            && selected_pairs.contains(&(to_schema.as_str(), to_table.as_str()))
        {
            out.push(Relationship {
                from_table,
                from_col,
                to_table,
                to_col,
                cardinality: Cardinality::ManyToOne,
            });
        }
    }
    Ok(out)
}

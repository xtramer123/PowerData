//! SQL Server / Azure SQL connector (TDS 8.0 + rustls + Microsoft Entra ID via tiberius).

use super::{
    ensure_crypto_provider, finalize_table_types, CatalogKind, CatalogObject, DbCredentials,
    DbLoadResult, SqlServerAuth, TlsMode, CONNECT_TIMEOUT, STATEMENT_TIMEOUT_SECS,
};
use crate::data::table::{Cardinality, Column, Relationship, Table};
use crate::data::value::{is_midnight, DataType, Value};
use azure_core::credentials::TokenCredential;
use azure_identity::DeveloperToolsCredential;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use futures_util::TryStreamExt;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use std::collections::HashSet;
use std::time::Duration;
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, Row};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

const AZURE_SQL_SCOPE: &str = "https://database.windows.net/.default";

async fn connect(creds: &DbCredentials) -> Result<Client<Compat<TcpStream>>, String> {
    let p = &creds.profile;
    let host = p.host.trim();
    if host.is_empty() {
        return Err("Ingresa el host de SQL Server / Azure SQL.".into());
    }

    let is_azure = host.to_ascii_lowercase().ends_with(".database.windows.net");
    if is_azure && p.tls == TlsMode::Disabled {
        return Err(
            "Azure SQL Database requiere cifrado TLS. Selecciona Estricto (TDS 8.0) o Requerido."
                .into(),
        );
    }

    let mut config = Config::new();
    config.host(host);
    config.port(if p.port == 0 { 1433 } else { p.port });
    if !p.database.trim().is_empty() {
        config.database(p.database.trim());
    }
    config.application_name("PowerData");
    config.readonly(true);
    config.handshake_timeout(Some(CONNECT_TIMEOUT));
    config.command_timeout(Some(Duration::from_secs(STATEMENT_TIMEOUT_SECS)));

    match p.tls {
        TlsMode::Strict => {
            ensure_crypto_provider();
            config.encryption(EncryptionLevel::Strict);
        }
        TlsMode::Required => {
            ensure_crypto_provider();
            config.encryption(EncryptionLevel::Required);
        }
        TlsMode::TrustServerCert => {
            ensure_crypto_provider();
            config.encryption(EncryptionLevel::Required);
            config.trust_cert();
        }
        TlsMode::Disabled => {
            config.encryption(EncryptionLevel::NotSupported);
        }
    }

    match p.mssql_auth {
        SqlServerAuth::EntraDeveloperTools => {
            let cred = DeveloperToolsCredential::new(None).map_err(|e| {
                format!("No se pudo inicializar Microsoft Entra ID (Azure CLI / azd): {e}")
            })?;
            let token = tokio::time::timeout(
                CONNECT_TIMEOUT,
                cred.get_token(&[AZURE_SQL_SCOPE], None),
            )
            .await
            .map_err(|_| {
                "Tiempo de espera agotado obteniendo token de Entra ID. Verifica `az login` o `azd auth login`."
                    .to_string()
            })?
            .map_err(|e| {
                format!(
                    "Error obteniendo token de Microsoft Entra ID (ejecuta `az login` o `azd auth login`): {e}"
                )
            })?;
            config.authentication(AuthMethod::aad_token(token.token.secret()));
        }
        SqlServerAuth::EntraToken => {
            let token = creds
                .secret
                .entra_token()
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| "Ingresa un token de acceso de Microsoft Entra ID.".to_string())?;
            config.authentication(AuthMethod::aad_token(token.trim()));
        }
        SqlServerAuth::SqlLogin => {
            if p.username.trim().is_empty() {
                return Err("Ingresa el usuario de SQL Server.".into());
            }
            let pw = creds.secret.password().unwrap_or("");
            config.authentication(AuthMethod::sql_server(p.username.trim(), pw));
        }
    }

    let addr = config.get_addr();
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("Tiempo de espera agotado conectando a {addr}."))?
        .map_err(|e| format!("Error de red conectando a {addr}: {e}"))?;
    tcp.set_nodelay(true)
        .map_err(|e| format!("No se pudo configurar TCP_NODELAY: {e}"))?;

    Client::connect(config, tcp.compat_write())
        .await
        .map_err(|e| format!("Error autenticando/conectando con SQL Server: {e}"))
}

pub async fn test_connection(creds: &DbCredentials) -> Result<String, String> {
    let mut client = connect(creds).await?;
    let row = client
        .query("SELECT CAST(@@VERSION AS NVARCHAR(200))", &[])
        .await
        .map_err(|e| format!("Error verificando SQL Server: {e}"))?
        .into_row()
        .await
        .map_err(|e| format!("Error leyendo versión de SQL Server: {e}"))?;
    let ver = row
        .and_then(|r| r.get::<&str, _>(0).map(|s| s.lines().next().unwrap_or(s).to_string()))
        .unwrap_or_else(|| "SQL Server".into());
    Ok(format!("Conexión exitosa — {ver} (solo lectura)"))
}

pub async fn list_objects(creds: &DbCredentials) -> Result<Vec<CatalogObject>, String> {
    let mut client = connect(creds).await?;
    let rows = client
        .query(
            "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE \
             FROM INFORMATION_SCHEMA.TABLES \
             ORDER BY TABLE_SCHEMA, TABLE_NAME",
            &[],
        )
        .await
        .map_err(|e| format!("Error listando tablas de SQL Server: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("Error leyendo catálogo de SQL Server: {e}"))?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let schema = r.get::<&str, _>(0).unwrap_or("").to_string();
            let name = r.get::<&str, _>(1).unwrap_or("").to_string();
            let kind_str = r.get::<&str, _>(2).unwrap_or("");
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
    let mut client = connect(creds).await?;
    let mut stream = client
        .query(sql, &[])
        .await
        .map_err(|e| format!("Error ejecutando consulta SQL Server: {e}"))?;

    let mut cols: Vec<Column> = stream
        .columns()
        .await
        .map_err(|e| format!("Error leyendo columnas de SQL Server: {e}"))?
        .map(|cs| {
            cs.iter()
                .map(|c| Column::new(c.name().to_string(), DataType::Any, Vec::new()))
                .collect()
        })
        .unwrap_or_default();

    let mut count = 0usize;
    let mut truncated = false;
    let mut row_stream = stream.into_row_stream();

    while let Some(row) = row_stream
        .try_next()
        .await
        .map_err(|e| format!("Error leyendo filas de SQL Server: {e}"))?
    {
        if row_limit.is_some_and(|lim| count >= lim) {
            truncated = true;
            break;
        }
        if cols.is_empty() {
            cols = row
                .columns()
                .iter()
                .map(|c| Column::new(c.name().to_string(), DataType::Any, Vec::new()))
                .collect();
        }
        for i in 0..cols.len() {
            cols[i].values.push(extract_value(&row, i));
        }
        count += 1;
    }

    let mut table = Table::new(table_name, cols);
    finalize_table_types(&mut table);
    Ok(DbLoadResult { table, truncated })
}

fn extract_value(row: &Row, idx: usize) -> Value {
    let Ok(data) = row.get_column_data(idx) else {
        return Value::Null;
    };
    match data {
        ColumnData::U8(v) => v.map(|x| Value::Int(i64::from(x))).unwrap_or(Value::Null),
        ColumnData::I16(v) => v.map(|x| Value::Int(i64::from(x))).unwrap_or(Value::Null),
        ColumnData::I32(v) => v.map(|x| Value::Int(i64::from(x))).unwrap_or(Value::Null),
        ColumnData::I64(v) => v.map(Value::Int).unwrap_or(Value::Null),
        ColumnData::F32(v) => v.map(|x| Value::Float(f64::from(x))).unwrap_or(Value::Null),
        ColumnData::F64(v) => v.map(Value::Float).unwrap_or(Value::Null),
        ColumnData::Bit(v) => v.map(Value::Bool).unwrap_or(Value::Null),
        ColumnData::Numeric(v) => match v {
            Some(n) => Decimal::try_from_i128_with_scale(n.value(), u32::from(n.scale()))
                .ok()
                .and_then(|d| d.to_f64().map(Value::Float))
                .unwrap_or_else(|| Value::text(n.to_string())),
            None => Value::Null,
        },
        ColumnData::String(v) => v
            .as_ref()
            .map(|s| Value::text(s.as_ref()))
            .unwrap_or(Value::Null),
        ColumnData::Guid(v) => v.map(|g| Value::text(g.to_string())).unwrap_or(Value::Null),
        ColumnData::Xml(v) => v
            .as_ref()
            .map(|x| Value::text(x.as_ref().to_string()))
            .unwrap_or(Value::Null),
        ColumnData::Binary(v) => v
            .as_ref()
            .map(|b| Value::text(format!("<{} bytes>", b.len())))
            .unwrap_or(Value::Null),
        ColumnData::Date(_) => row
            .try_get::<NaiveDate, _>(idx)
            .ok()
            .flatten()
            .map(Value::Date)
            .unwrap_or(Value::Null),
        ColumnData::DateTime(_) | ColumnData::DateTime2(_) | ColumnData::SmallDateTime(_) => row
            .try_get::<NaiveDateTime, _>(idx)
            .ok()
            .flatten()
            .map(|dt| {
                if is_midnight(&dt) {
                    Value::Date(dt.date())
                } else {
                    Value::DateTime(dt)
                }
            })
            .unwrap_or(Value::Null),
        ColumnData::DateTimeOffset(_) => row
            .try_get::<DateTime<Utc>, _>(idx)
            .ok()
            .flatten()
            .map(|dt| Value::DateTime(dt.naive_utc()))
            .unwrap_or(Value::Null),
        ColumnData::Time(_) => row
            .try_get::<NaiveTime, _>(idx)
            .ok()
            .flatten()
            .map(|t| Value::text(t.format("%H:%M:%S").to_string()))
            .unwrap_or(Value::Null),
    }
}

pub async fn list_foreign_keys(
    creds: &DbCredentials,
    selected: &[CatalogObject],
) -> Result<Vec<Relationship>, String> {
    let mut client = connect(creds).await?;
    let rows = client
        .query(
            "SELECT \
                s1.name AS from_schema, \
                t1.name AS from_table, \
                c1.name AS from_col, \
                s2.name AS to_schema, \
                t2.name AS to_table, \
                c2.name AS to_col \
             FROM sys.foreign_keys fk \
             JOIN sys.foreign_key_columns fkc ON fk.object_id = fkc.constraint_object_id \
             JOIN sys.tables t1 ON fkc.parent_object_id = t1.object_id \
             JOIN sys.schemas s1 ON t1.schema_id = s1.schema_id \
             JOIN sys.columns c1 ON fkc.parent_object_id = c1.object_id AND fkc.parent_column_id = c1.column_id \
             JOIN sys.tables t2 ON fkc.referenced_object_id = t2.object_id \
             JOIN sys.schemas s2 ON t2.schema_id = s2.schema_id \
             JOIN sys.columns c2 ON fkc.referenced_object_id = c2.object_id AND fkc.referenced_column_id = c2.column_id",
            &[],
        )
        .await
        .map_err(|e| format!("Error leyendo relaciones de SQL Server: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("Error obteniendo relaciones de SQL Server: {e}"))?;

    let selected_pairs: HashSet<(&str, &str)> = selected
        .iter()
        .map(|o| (o.schema.as_str(), o.name.as_str()))
        .collect();

    let mut out = Vec::new();
    for r in rows {
        let from_schema = r.get::<&str, _>(0).unwrap_or("");
        let from_table = r.get::<&str, _>(1).unwrap_or("");
        let from_col = r.get::<&str, _>(2).unwrap_or("");
        let to_schema = r.get::<&str, _>(3).unwrap_or("");
        let to_table = r.get::<&str, _>(4).unwrap_or("");
        let to_col = r.get::<&str, _>(5).unwrap_or("");
        if selected_pairs.contains(&(from_schema, from_table))
            && selected_pairs.contains(&(to_schema, to_table))
        {
            out.push(Relationship {
                from_table: from_table.to_string(),
                from_col: from_col.to_string(),
                to_table: to_table.to_string(),
                to_col: to_col.to_string(),
                cardinality: Cardinality::ManyToOne,
            });
        }
    }
    Ok(out)
}

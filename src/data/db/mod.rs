//! Database connectors (PostgreSQL, MySQL/MariaDB, SQL Server/Azure SQL, SQLite).

mod mssql;
mod mysql;
mod postgres;
pub mod profiles;
mod sqlite;

use crate::data::table::{Relationship, Table};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Once, OnceLock};
use std::time::Duration;
use url::Url;

pub const DEFAULT_ROW_LIMIT: usize = 100_000;
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const STATEMENT_TIMEOUT_SECS: u64 = 30;

static TOKIO_RT: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
static CRYPTO_INIT: Once = Once::new();

pub fn runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    let res = TOKIO_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("powerdata-db")
            .build()
            .map_err(|e| format!("No se pudo iniciar el runtime asíncrono: {e}"))
    });
    res.as_ref().map_err(Clone::clone)
}

pub fn ensure_crypto_provider() {
    CRYPTO_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbEngine {
    Postgres,
    MySql,
    SqlServer,
    Sqlite,
}

impl DbEngine {
    pub const ALL: [DbEngine; 4] = [
        DbEngine::Postgres,
        DbEngine::MySql,
        DbEngine::SqlServer,
        DbEngine::Sqlite,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DbEngine::Postgres => "PostgreSQL",
            DbEngine::MySql => "MySQL / MariaDB",
            DbEngine::SqlServer => "SQL Server / Azure SQL",
            DbEngine::Sqlite => "SQLite",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            DbEngine::Postgres => 5432,
            DbEngine::MySql => 3306,
            DbEngine::SqlServer => 1433,
            DbEngine::Sqlite => 0,
        }
    }

    pub fn default_tls(self) -> TlsMode {
        match self {
            DbEngine::SqlServer => TlsMode::Strict,
            DbEngine::Postgres | DbEngine::MySql => TlsMode::Required,
            DbEngine::Sqlite => TlsMode::Disabled,
        }
    }

    pub fn is_file_based(self) -> bool {
        matches!(self, DbEngine::Sqlite)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TlsMode {
    Strict,
    Required,
    TrustServerCert,
    Disabled,
}

impl TlsMode {
    pub const ALL: [TlsMode; 4] = [
        TlsMode::Strict,
        TlsMode::Required,
        TlsMode::TrustServerCert,
        TlsMode::Disabled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TlsMode::Strict => "Estricto (TDS 8.0 / TLS verificado)",
            TlsMode::Required => "Requerido (TLS verificado)",
            TlsMode::TrustServerCert => "TLS sin verificar certificado (solo local)",
            TlsMode::Disabled => "Deshabilitado (sin cifrar, solo local)",
        }
    }

    pub fn is_insecure(self) -> bool {
        matches!(self, TlsMode::TrustServerCert | TlsMode::Disabled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SqlServerAuth {
    EntraDeveloperTools,
    EntraToken,
    SqlLogin,
}

impl SqlServerAuth {
    pub const ALL: [SqlServerAuth; 3] = [
        SqlServerAuth::EntraDeveloperTools,
        SqlServerAuth::EntraToken,
        SqlServerAuth::SqlLogin,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SqlServerAuth::EntraDeveloperTools => "Microsoft Entra ID (Azure CLI / azd)",
            SqlServerAuth::EntraToken => "Token Entra ID manual",
            SqlServerAuth::SqlLogin => "Usuario y contraseña (SQL Auth)",
        }
    }
}

/// Non-secret connection profile metadata. Safe to serialize to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbConnectionProfile {
    pub id: String,
    pub name: String,
    pub engine: DbEngine,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub sqlite_path: PathBuf,
    pub tls: TlsMode,
    pub mssql_auth: SqlServerAuth,
}

impl Default for DbConnectionProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            engine: DbEngine::Postgres,
            host: "localhost".into(),
            port: DbEngine::Postgres.default_port(),
            database: String::new(),
            username: String::new(),
            sqlite_path: PathBuf::new(),
            tls: DbEngine::Postgres.default_tls(),
            mssql_auth: SqlServerAuth::EntraDeveloperTools,
        }
    }
}

/// Sensitive credentials kept strictly in memory or OS keyring. Never serialized.
#[derive(Clone, Default)]
pub struct DbSecret {
    password: Option<SecretString>,
    entra_token: Option<SecretString>,
}

impl DbSecret {
    pub fn new(password: Option<String>, entra_token: Option<String>) -> Self {
        Self {
            password: password.filter(|s| !s.is_empty()).map(SecretString::from),
            entra_token: entra_token.filter(|s| !s.is_empty()).map(SecretString::from),
        }
    }

    pub fn password(&self) -> Option<&str> {
        self.password.as_ref().map(|s| s.expose_secret())
    }

    pub fn entra_token(&self) -> Option<&str> {
        self.entra_token.as_ref().map(|s| s.expose_secret())
    }

    pub fn is_empty(&self) -> bool {
        self.password.is_none() && self.entra_token.is_none()
    }
}

impl fmt::Debug for DbSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DbSecret")
            .field("password", &"[REDACTED]")
            .field("entra_token", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct DbCredentials {
    pub profile: DbConnectionProfile,
    pub secret: DbSecret,
    pub row_limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogKind {
    Table,
    View,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CatalogObject {
    pub schema: String,
    pub name: String,
    pub kind: CatalogKind,
}

impl CatalogObject {
    pub fn display_name(&self) -> String {
        if self.schema.is_empty() {
            self.name.clone()
        } else {
            format!("{}.{}", self.schema, self.name)
        }
    }

    pub fn default_table_name(&self) -> String {
        self.name.clone()
    }
}

#[derive(Debug, Clone)]
pub enum DbQueryMode {
    Table { schema: String, name: String },
    CustomSql { name: String, sql: String },
}

#[derive(Debug, Clone)]
pub struct DbLoadResult {
    pub table: Table,
    pub truncated: bool,
}

pub fn quote_ident(engine: DbEngine, ident: &str) -> String {
    match engine {
        DbEngine::Postgres | DbEngine::Sqlite => format!("\"{}\"", ident.replace('"', "\"\"")),
        DbEngine::MySql => format!("`{}`", ident.replace('`', "``")),
        DbEngine::SqlServer => format!("[{}]", ident.replace(']', "]]")),
    }
}

pub fn qualified_table(engine: DbEngine, schema: &str, name: &str) -> String {
    if schema.is_empty() {
        quote_ident(engine, name)
    } else {
        format!("{}.{}", quote_ident(engine, schema), quote_ident(engine, name))
    }
}

pub fn select_all_sql(engine: DbEngine, schema: &str, name: &str) -> String {
    format!("SELECT * FROM {}", qualified_table(engine, schema, name))
}

pub fn validate_readonly_sql(sql: &str) -> Result<(), String> {
    let tokens = tokenize_sql(sql)?;
    let Some(first) = tokens.first() else {
        return Err("La consulta SQL está vacía.".into());
    };
    let first_upper = first.to_ascii_uppercase();
    if first_upper != "SELECT" && first_upper != "WITH" {
        return Err(
            "Solo se permiten consultas de lectura que comiencen con SELECT o WITH.".into(),
        );
    }

    const FORBIDDEN: &[&str] = &[
        "INSERT", "UPDATE", "DELETE", "DROP", "ALTER", "CREATE", "TRUNCATE", "MERGE", "EXEC",
        "EXECUTE", "GRANT", "REVOKE", "CALL", "COPY", "ATTACH", "DETACH", "PRAGMA", "VACUUM",
    ];

    let mut saw_semicolon = false;
    let mut prev_upper = String::new();
    for tok in &tokens {
        if saw_semicolon {
            return Err("No se permiten múltiples sentencias SQL separadas por ';'.".into());
        }
        if tok == ";" {
            saw_semicolon = true;
            prev_upper.clear();
            continue;
        }
        let upper = tok.to_ascii_uppercase();
        if FORBIDDEN.contains(&upper.as_str()) {
            return Err(format!(
                "Palabra clave no permitida en modo solo lectura: {upper}."
            ));
        }
        if prev_upper == "INTO" && (upper == "OUTFILE" || upper == "DUMPFILE") {
            return Err(format!(
                "Operación INTO {upper} no permitida en modo solo lectura."
            ));
        }
        prev_upper = upper;
    }
    Ok(())
}

/// Extracts bare SQL keywords/identifiers and semicolons outside quotes, brackets and comments.
fn tokenize_sql(sql: &str) -> Result<Vec<String>, String> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment: -- ...
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment: /* ... */ (supports nesting)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                return Err("Comentario de bloque /* ... */ sin cerrar.".into());
            }
            continue;
        }
        // Single-quoted string literal
        if b == b'\'' {
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Double-quoted identifier
        if b == b'"' {
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Backtick-quoted identifier (MySQL)
        if b == b'`' {
            i += 1;
            while i < len {
                if bytes[i] == b'`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Bracket-quoted identifier (SQL Server)
        if b == b'[' {
            i += 1;
            while i < len {
                if bytes[i] == b']' {
                    if i + 1 < len && bytes[i + 1] == b']' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Dollar-quoted string (PostgreSQL: $$...$$ or $tag$...$tag$)
        if b == b'$' {
            if let Some(tag_end) = find_dollar_tag(bytes, i) {
                let tag = &bytes[i..=tag_end];
                i = tag_end + 1;
                let mut closed = false;
                while i + tag.len() <= len {
                    if &bytes[i..i + tag.len()] == tag {
                        i += tag.len();
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return Err("Cadena dollar-quoted sin cerrar.".into());
                }
                continue;
            }
        }
        if b == b';' {
            tokens.push(";".to_string());
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            tokens.push(sql[start..i].to_string());
            continue;
        }
        i += 1;
    }

    Ok(tokens)
}

fn find_dollar_tag(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    while j < bytes.len() {
        let b = bytes[j];
        if b == b'$' {
            return Some(j);
        }
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        j += 1;
    }
    None
}

pub fn parse_connection_string(input: &str) -> Result<(DbConnectionProfile, DbSecret), String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("La cadena de conexión está vacía.".into());
    }

    if let Some(rest) = trimmed.strip_prefix("sqlite://") {
        let profile = DbConnectionProfile {
            engine: DbEngine::Sqlite,
            host: String::new(),
            port: 0,
            sqlite_path: PathBuf::from(percent_decode(rest)),
            tls: TlsMode::Disabled,
            ..Default::default()
        };
        return Ok((profile, DbSecret::default()));
    }

    if trimmed.contains("://") {
        return parse_uri_connection(trimmed);
    }

    if trimmed.contains('=') {
        return parse_adonet_connection(trimmed);
    }

    Err("Formato de cadena de conexión no reconocido. Usa postgresql://, mysql://, sqlserver:// o formato ADO.NET (Server=...;Database=...;).".into())
}

fn parse_uri_connection(trimmed: &str) -> Result<(DbConnectionProfile, DbSecret), String> {
    let url = Url::parse(trimmed).map_err(|e| format!("URI inválida: {e}"))?;
    let engine = match url.scheme().to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => DbEngine::Postgres,
        "mysql" | "mariadb" => DbEngine::MySql,
        "sqlserver" | "mssql" => DbEngine::SqlServer,
        other => return Err(format!("Esquema no soportado: {other}")),
    };

    let mut profile = DbConnectionProfile {
        engine,
        host: url.host_str().unwrap_or("localhost").to_string(),
        port: url.port().unwrap_or_else(|| engine.default_port()),
        database: percent_decode(url.path().trim_start_matches('/')),
        username: percent_decode(url.username()),
        tls: engine.default_tls(),
        mssql_auth: if !url.username().is_empty() || url.password().is_some() {
            SqlServerAuth::SqlLogin
        } else {
            SqlServerAuth::EntraDeveloperTools
        },
        ..Default::default()
    };

    let mut password = url.password().map(percent_decode);
    let mut token = None;
    let mut trust_cert = false;
    let mut encrypt_val: Option<String> = None;

    for (k, v) in url.query_pairs() {
        let key = k.to_ascii_lowercase();
        match key.as_str() {
            "database" | "dbname" | "db" => profile.database = v.into_owned(),
            "user" | "username" | "uid" => profile.username = v.into_owned(),
            "password" | "pwd" => password = Some(v.into_owned()),
            "sslmode" | "ssl-mode" => match v.to_ascii_lowercase().as_str() {
                "disable" | "disabled" => profile.tls = TlsMode::Disabled,
                "require" | "required" | "prefer" => profile.tls = TlsMode::Required,
                "verify-ca" | "verify-full" | "verify_ca" | "verify_identity" => {
                    profile.tls = TlsMode::Strict
                }
                _ => {}
            },
            "encrypt" => encrypt_val = Some(v.to_ascii_lowercase()),
            "trustservercertificate" => {
                trust_cert = matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes");
            }
            "authentication" => {
                profile.mssql_auth = parse_mssql_auth(&v);
            }
            "accesstoken" | "access_token" => {
                token = Some(v.into_owned());
                profile.mssql_auth = SqlServerAuth::EntraToken;
            }
            _ => {}
        }
    }

    apply_mssql_tls(&mut profile, encrypt_val.as_deref(), trust_cert);
    Ok((profile, DbSecret::new(password, token)))
}

fn parse_adonet_connection(trimmed: &str) -> Result<(DbConnectionProfile, DbSecret), String> {
    let mut profile = DbConnectionProfile {
        engine: DbEngine::SqlServer,
        host: String::new(),
        port: DbEngine::SqlServer.default_port(),
        tls: TlsMode::Strict,
        mssql_auth: SqlServerAuth::EntraDeveloperTools,
        ..Default::default()
    };

    let mut password: Option<String> = None;
    let mut token: Option<String> = None;
    let mut trust_cert = false;
    let mut encrypt_val: Option<String> = None;
    let mut explicit_auth = false;

    for pair in split_adonet_pairs(trimmed) {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = unquote_adonet_value(v.trim());
        match key.as_str() {
            "server" | "data source" | "addr" | "address" => {
                let s = val
                    .strip_prefix("tcp:")
                    .or_else(|| val.strip_prefix("TCP:"))
                    .unwrap_or(&val);
                if let Some((h, p)) = s.rsplit_once(',') {
                    profile.host = h.trim().to_string();
                    if let Ok(port) = p.trim().parse::<u16>() {
                        profile.port = port;
                    }
                } else {
                    profile.host = s.trim().to_string();
                }
            }
            "database" | "initial catalog" => profile.database = val,
            "user id" | "uid" | "user" => profile.username = val,
            "password" | "pwd" => password = Some(val),
            "encrypt" => encrypt_val = Some(val.to_ascii_lowercase()),
            "trustservercertificate" | "trust server certificate" => {
                trust_cert = matches!(val.to_ascii_lowercase().as_str(), "true" | "yes" | "1");
            }
            "authentication" => {
                explicit_auth = true;
                profile.mssql_auth = parse_mssql_auth(&val);
            }
            "access token" | "accesstoken" => {
                token = Some(val);
                explicit_auth = true;
                profile.mssql_auth = SqlServerAuth::EntraToken;
            }
            _ => {}
        }
    }

    if profile.host.is_empty() {
        return Err("No se encontró el campo Server=... en la cadena de conexión.".into());
    }
    if !explicit_auth && (!profile.username.is_empty() || password.is_some()) {
        profile.mssql_auth = SqlServerAuth::SqlLogin;
    }
    apply_mssql_tls(&mut profile, encrypt_val.as_deref(), trust_cert);
    Ok((profile, DbSecret::new(password, token)))
}

fn split_adonet_pairs(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) => {
                cur.push(ch);
                if ch == q {
                    quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    cur.push(ch);
                } else if ch == ';' {
                    parts.push(std::mem::take(&mut cur));
                } else {
                    cur.push(ch);
                }
            }
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    parts
}

fn unquote_adonet_value(val: &str) -> String {
    if val.len() >= 2
        && ((val.starts_with('"') && val.ends_with('"'))
            || (val.starts_with('\'') && val.ends_with('\'')))
    {
        val[1..val.len() - 1].to_string()
    } else {
        val.to_string()
    }
}

fn parse_mssql_auth(val: &str) -> SqlServerAuth {
    let lower = val.to_ascii_lowercase();
    if lower.contains("access token") {
        SqlServerAuth::EntraToken
    } else if lower.contains("active directory") || lower.contains("entra") {
        SqlServerAuth::EntraDeveloperTools
    } else {
        SqlServerAuth::SqlLogin
    }
}

fn apply_mssql_tls(profile: &mut DbConnectionProfile, encrypt: Option<&str>, trust_cert: bool) {
    if profile.engine != DbEngine::SqlServer {
        return;
    }
    if trust_cert {
        profile.tls = TlsMode::TrustServerCert;
        return;
    }
    if let Some(enc) = encrypt {
        profile.tls = match enc {
            "strict" => TlsMode::Strict,
            "true" | "yes" | "mandatory" | "1" => TlsMode::Required,
            "false" | "no" | "optional" | "0" => TlsMode::Disabled,
            _ => profile.tls,
        };
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Power Query M-style representation containing no passwords or access tokens.
pub fn m_code_for_db(profile: &DbConnectionProfile, query: &DbQueryMode) -> String {
    let host_port = if profile.port == 0 || profile.port == profile.engine.default_port() {
        profile.host.clone()
    } else {
        format!("{}:{}", profile.host, profile.port)
    };
    let base = match profile.engine {
        DbEngine::Postgres => {
            format!(
                "PostgreSQL.Database(\"{}\", \"{}\")",
                escape_m(&host_port),
                escape_m(&profile.database)
            )
        }
        DbEngine::MySql => {
            format!(
                "MySQL.Database(\"{}\", \"{}\")",
                escape_m(&host_port),
                escape_m(&profile.database)
            )
        }
        DbEngine::SqlServer => {
            format!(
                "Sql.Database(\"{}\", \"{}\")",
                escape_m(&host_port),
                escape_m(&profile.database)
            )
        }
        DbEngine::Sqlite => {
            format!(
                "Sqlite.Database(\"{}\")",
                escape_m(&profile.sqlite_path.display().to_string())
            )
        }
    };
    match query {
        DbQueryMode::Table { schema, name } => {
            if schema.is_empty() {
                format!("= {base}{{[Name=\"{}\"]}}[Data]", escape_m(name))
            } else {
                format!(
                    "= {base}{{[Schema=\"{}\",Item=\"{}\"]}}[Data]",
                    escape_m(schema),
                    escape_m(name)
                )
            }
        }
        DbQueryMode::CustomSql { sql, .. } => {
            format!(
                "= Value.NativeQuery({base}, \"{}\")",
                escape_m(&sql.replace(['\r', '\n'], " "))
            )
        }
    }
}

fn escape_m(s: &str) -> String {
    s.replace('"', "\"\"")
}

/// Shared TLS verifier used only when the user explicitly opts into `TlsMode::TrustServerCert`.
#[derive(Debug)]
pub(super) struct NoCertVerification;

impl rustls::client::danger::ServerCertVerifier for NoCertVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub(super) fn build_root_store() -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = roots.add(cert);
    }
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

pub fn test_connection(creds: &DbCredentials) -> Result<String, String> {
    match creds.profile.engine {
        DbEngine::Sqlite => sqlite::test_connection(creds),
        DbEngine::Postgres => runtime()?.block_on(postgres::test_connection(creds)),
        DbEngine::MySql => runtime()?.block_on(mysql::test_connection(creds)),
        DbEngine::SqlServer => runtime()?.block_on(mssql::test_connection(creds)),
    }
}

pub fn list_objects(creds: &DbCredentials) -> Result<Vec<CatalogObject>, String> {
    match creds.profile.engine {
        DbEngine::Sqlite => sqlite::list_objects(creds),
        DbEngine::Postgres => runtime()?.block_on(postgres::list_objects(creds)),
        DbEngine::MySql => runtime()?.block_on(mysql::list_objects(creds)),
        DbEngine::SqlServer => runtime()?.block_on(mssql::list_objects(creds)),
    }
}

pub fn preview_object(
    creds: &DbCredentials,
    obj: &CatalogObject,
    max_rows: usize,
) -> Result<DbLoadResult, String> {
    load_object(creds, obj, Some(max_rows))
}

pub fn load_object(
    creds: &DbCredentials,
    obj: &CatalogObject,
    row_limit: Option<usize>,
) -> Result<DbLoadResult, String> {
    let sql = select_all_sql(creds.profile.engine, &obj.schema, &obj.name);
    let table_name = obj.default_table_name();
    match creds.profile.engine {
        DbEngine::Sqlite => sqlite::query_to_table(creds, &table_name, &sql, row_limit),
        DbEngine::Postgres => {
            runtime()?.block_on(postgres::query_to_table(creds, &table_name, &sql, row_limit))
        }
        DbEngine::MySql => {
            runtime()?.block_on(mysql::query_to_table(creds, &table_name, &sql, row_limit))
        }
        DbEngine::SqlServer => {
            runtime()?.block_on(mssql::query_to_table(creds, &table_name, &sql, row_limit))
        }
    }
}

pub fn run_custom_sql(
    creds: &DbCredentials,
    name: &str,
    sql: &str,
    row_limit: Option<usize>,
) -> Result<DbLoadResult, String> {
    validate_readonly_sql(sql)?;
    let trimmed = sql.trim().trim_end_matches(';').trim();
    match creds.profile.engine {
        DbEngine::Sqlite => sqlite::query_to_table(creds, name, trimmed, row_limit),
        DbEngine::Postgres => {
            runtime()?.block_on(postgres::query_to_table(creds, name, trimmed, row_limit))
        }
        DbEngine::MySql => {
            runtime()?.block_on(mysql::query_to_table(creds, name, trimmed, row_limit))
        }
        DbEngine::SqlServer => {
            runtime()?.block_on(mssql::query_to_table(creds, name, trimmed, row_limit))
        }
    }
}

pub fn list_foreign_keys(
    creds: &DbCredentials,
    selected: &[CatalogObject],
) -> Result<Vec<Relationship>, String> {
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    match creds.profile.engine {
        DbEngine::Sqlite => sqlite::list_foreign_keys(creds, selected),
        DbEngine::Postgres => runtime()?.block_on(postgres::list_foreign_keys(creds, selected)),
        DbEngine::MySql => runtime()?.block_on(mysql::list_foreign_keys(creds, selected)),
        DbEngine::SqlServer => runtime()?.block_on(mssql::list_foreign_keys(creds, selected)),
    }
}

pub fn load_source(creds: &DbCredentials, query: &DbQueryMode) -> Result<Table, String> {
    let res = match query {
        DbQueryMode::Table { schema, name } => {
            let obj = CatalogObject {
                schema: schema.clone(),
                name: name.clone(),
                kind: CatalogKind::Table,
            };
            load_object(creds, &obj, creds.row_limit)?
        }
        DbQueryMode::CustomSql { name, sql } => run_custom_sql(creds, name, sql, creds.row_limit)?,
    };
    Ok(res.table)
}

pub(super) fn finalize_table_types(table: &mut Table) {
    for col in &mut table.columns {
        col.dtype = crate::data::value::native_type(col.values.iter());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_ident_escapes_per_engine() {
        assert_eq!(quote_ident(DbEngine::Postgres, "a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_ident(DbEngine::Sqlite, "a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_ident(DbEngine::MySql, "a`b"), "`a``b`");
        assert_eq!(quote_ident(DbEngine::SqlServer, "a]b"), "[a]]b]");
    }

    #[test]
    fn validate_readonly_sql_accepts_safe_queries() {
        assert!(validate_readonly_sql("SELECT * FROM ventas").is_ok());
        assert!(validate_readonly_sql("  -- comentario\n/* bloque */ WITH cte AS (SELECT 1) SELECT * FROM cte; -- fin").is_ok());
        assert!(validate_readonly_sql("SELECT 'DROP TABLE x; DELETE FROM y' AS txt, updated_at FROM logs").is_ok());
        assert!(validate_readonly_sql("SELECT \"delete\", [update], `drop` FROM t").is_ok());
        assert!(validate_readonly_sql("SELECT $$INSERT INTO a VALUES (1)$$ AS s").is_ok());
    }

    #[test]
    fn validate_readonly_sql_rejects_unsafe_queries() {
        for bad in [
            "",
            "   -- solo comentario",
            "DROP TABLE ventas",
            "DELETE FROM ventas WHERE id = 1",
            "INSERT INTO ventas VALUES (1)",
            "UPDATE ventas SET total = 0",
            "SELECT 1; DROP TABLE ventas",
            "SELECT * FROM ventas; SELECT 2",
            "WITH x AS (SELECT 1) DELETE FROM ventas",
            "EXEC sp_who2",
            "SELECT * INTO OUTFILE '/tmp/a' FROM ventas",
            "SELECT /* sin cerrar",
        ] {
            assert!(
                validate_readonly_sql(bad).is_err(),
                "Expected rejection for SQL: {bad}"
            );
        }
    }

    #[test]
    fn parse_connection_strings_for_all_engines() {
        let (pg, pg_sec) =
            parse_connection_string("postgresql://admin:s%40cret@db.example.com:5433/sales?sslmode=verify-full")
                .unwrap();
        assert_eq!(pg.engine, DbEngine::Postgres);
        assert_eq!(pg.host, "db.example.com");
        assert_eq!(pg.port, 5433);
        assert_eq!(pg.database, "sales");
        assert_eq!(pg.username, "admin");
        assert_eq!(pg.tls, TlsMode::Strict);
        assert_eq!(pg_sec.password(), Some("s@cret"));

        let (my, my_sec) =
            parse_connection_string("mariadb://user:pw@127.0.0.1/shop?ssl-mode=REQUIRED").unwrap();
        assert_eq!(my.engine, DbEngine::MySql);
        assert_eq!(my.port, 3306);
        assert_eq!(my.database, "shop");
        assert_eq!(my.tls, TlsMode::Required);
        assert_eq!(my_sec.password(), Some("pw"));

        let (ms_uri, ms_uri_sec) =
            parse_connection_string("sqlserver://sa:p%21w@localhost:1433?database=master&encrypt=true&trustServerCertificate=true")
                .unwrap();
        assert_eq!(ms_uri.engine, DbEngine::SqlServer);
        assert_eq!(ms_uri.database, "master");
        assert_eq!(ms_uri.tls, TlsMode::TrustServerCert);
        assert_eq!(ms_uri.mssql_auth, SqlServerAuth::SqlLogin);
        assert_eq!(ms_uri_sec.password(), Some("p!w"));

        let (az, az_sec) = parse_connection_string(
            "Server=tcp:mi-srv.database.windows.net,1433;Database=bi;Authentication=Active Directory Default;Encrypt=Strict;TrustServerCertificate=False;",
        )
        .unwrap();
        assert_eq!(az.engine, DbEngine::SqlServer);
        assert_eq!(az.host, "mi-srv.database.windows.net");
        assert_eq!(az.port, 1433);
        assert_eq!(az.database, "bi");
        assert_eq!(az.tls, TlsMode::Strict);
        assert_eq!(az.mssql_auth, SqlServerAuth::EntraDeveloperTools);
        assert!(az_sec.is_empty());
    }

    #[test]
    fn secrets_never_leak_in_debug_m_code_or_profile_json() {
        let pw = "SUPER_SECRET_PASSWORD_123!";
        let tok = "eyJ_SECRET_ENTRA_TOKEN_999";
        let profile = DbConnectionProfile {
            id: "db-test".into(),
            name: "Azure Test".into(),
            engine: DbEngine::SqlServer,
            host: "srv.database.windows.net".into(),
            port: 1433,
            database: "analytics".into(),
            username: "reader".into(),
            sqlite_path: PathBuf::new(),
            tls: TlsMode::Strict,
            mssql_auth: SqlServerAuth::SqlLogin,
        };
        let secret = DbSecret::new(Some(pw.into()), Some(tok.into()));
        let creds = DbCredentials {
            profile: profile.clone(),
            secret,
            row_limit: Some(100),
        };
        let dbg = format!("{creds:?}");
        assert!(!dbg.contains(pw));
        assert!(!dbg.contains(tok));
        assert!(dbg.contains("[REDACTED]"));

        let m = m_code_for_db(
            &profile,
            &DbQueryMode::Table {
                schema: "dbo".into(),
                name: "Ventas".into(),
            },
        );
        assert!(!m.contains(pw));
        assert!(!m.contains(tok));
        assert!(m.contains("Sql.Database"));

        let json = serde_json::to_string(&profile).unwrap();
        assert!(!json.contains(pw));
        assert!(!json.contains(tok));
    }
}

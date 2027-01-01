//! Saved database connection profiles (metadata in JSON, secrets strictly in OS keyring).

use super::{DbConnectionProfile, DbSecret};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const KEYRING_SERVICE: &str = "PowerData";
static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Serialize, Deserialize, Default)]
struct KeyringSecretPayload {
    password: Option<String>,
    entra_token: Option<String>,
}

pub fn new_profile_id() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("db-{ts}-{seq}")
}

fn profiles_file_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("PowerData").join("db_profiles.json"))
}

fn keyring_account(profile_id: &str) -> String {
    format!("db-profile:{profile_id}")
}

pub fn load_profiles() -> Vec<DbConnectionProfile> {
    let Some(path) = profiles_file_path() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn write_profiles(profiles: &[DbConnectionProfile]) -> Result<(), String> {
    let path = profiles_file_path()
        .ok_or_else(|| "No se pudo determinar el directorio de configuración.".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("No se pudo crear {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(profiles)
        .map_err(|e| format!("Error al serializar perfiles: {e}"))?;
    std::fs::write(&path, json)
        .map_err(|e| format!("No se pudo guardar {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Saves profile metadata to JSON and secrets strictly to the OS keyring.
/// Returns `Ok(Some(warning))` if metadata saved but the OS keyring was unavailable.
pub fn save_profile(
    profile: &DbConnectionProfile,
    secret: &DbSecret,
) -> Result<Option<String>, String> {
    let mut profiles = load_profiles();
    if let Some(existing) = profiles.iter_mut().find(|p| p.id == profile.id) {
        *existing = profile.clone();
    } else {
        profiles.push(profile.clone());
    }
    write_profiles(&profiles)?;

    if secret.is_empty() {
        let _ = delete_keyring_entry(&profile.id);
        return Ok(None);
    }

    let entry = match keyring::Entry::new(KEYRING_SERVICE, &keyring_account(&profile.id)) {
        Ok(e) => e,
        Err(e) => {
            return Ok(Some(format!(
                "Perfil guardado sin credenciales: el llavero del sistema no está disponible ({e})."
            )));
        }
    };
    let payload = KeyringSecretPayload {
        password: secret.password().map(ToOwned::to_owned),
        entra_token: secret.entra_token().map(ToOwned::to_owned),
    };
    let encoded = serde_json::to_string(&payload)
        .map_err(|e| format!("Error al codificar secreto para el llavero: {e}"))?;

    match entry.set_password(&encoded) {
        Ok(()) => Ok(None),
        Err(e) => Ok(Some(format!(
            "Perfil guardado sin credenciales: no se pudo escribir en el llavero del sistema ({e})."
        ))),
    }
}

pub fn load_secret(profile_id: &str) -> Result<DbSecret, String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, &keyring_account(profile_id))
        .map_err(|e| format!("No se pudo acceder al llavero del sistema: {e}"))?;
    match entry.get_password() {
        Ok(raw) => {
            let payload: KeyringSecretPayload = serde_json::from_str(&raw)
                .map_err(|e| format!("Credencial corrupta en el llavero: {e}"))?;
            Ok(DbSecret::new(payload.password, payload.entra_token))
        }
        Err(keyring::Error::NoEntry) => Ok(DbSecret::default()),
        Err(e) => Err(format!("No se pudo leer la credencial del llavero: {e}")),
    }
}

pub fn delete_profile(profile_id: &str) -> Result<(), String> {
    let mut profiles = load_profiles();
    profiles.retain(|p| p.id != profile_id);
    write_profiles(&profiles)?;
    let _ = delete_keyring_entry(profile_id);
    Ok(())
}

fn delete_keyring_entry(profile_id: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, &keyring_account(profile_id))
        .map_err(|e| format!("Error al abrir el llavero: {e}"))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("Error al borrar credencial del llavero: {e}")),
    }
}

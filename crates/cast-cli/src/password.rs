use super::*;

fn validate_target(id: &str, name: &str, rows: &serde_json::Value) -> Result<(), String> {
    let allowed = rows.as_array().is_some_and(|plugins| {
        plugins.iter().any(|plugin| {
            plugin["id"] == id
                && plugin["active"] == true
                && plugin["authorized"] == true
                && plugin["password_preferences"]
                    .as_array()
                    .is_some_and(|keys| keys.iter().any(|key| key == name))
        })
    });
    if !allowed || id.starts_with("builtin.") || name.is_empty() {
        return Err("Expected a declared password preference of an active, authorized extension in an unlocked session".into());
    }
    Ok(())
}

fn check_target(id: &str, name: &str) -> Result<(), String> {
    match send_request_sync(&default_socket_path(), &IpcRequest::PluginList) {
        Ok(IpcResponse::Ok {
            data: Some(rows), ..
        }) => validate_target(id, name, &rows),
        _ => Err("Cannot check password preference; start the AeroCast daemon first".into()),
    }
}

pub(super) fn set(id: &str, name: &str) -> Result<(), String> {
    validate_plugin_id(id)?;
    check_target(id, name)?;
    if !io::stdin().is_terminal() {
        return Err("A private terminal prompt is required".into());
    }
    let value = Zeroizing::new(
        rpassword::prompt_password("Extension password: ")
            .map_err(|_| "Cannot read hidden password")?,
    );
    if value.is_empty() || value.len() > 4096 {
        return Err("Password must contain 1 to 4096 bytes".into());
    }
    let mut db = cast_storage::Store::open(&plugin_database_path()?).map_err(|e| e.to_string())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    if db.unlock_with_keychain(&cast_storage::SystemKeychain, now)
        != cast_storage::KeyStateKind::Unlocked
    {
        return Err("Cannot unlock the system keychain".into());
    }
    // A lock, reload, or revocation may have happened while prompting.
    check_target(id, name)?;
    db.put_ext_secret(
        id,
        &cast_storage::preference_key(name),
        value.as_bytes(),
        now,
    )
    .map_err(|_| "Cannot save encrypted extension password".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_preference_setup_requires_active_authorized_declaration() {
        let mut rows = serde_json::json!([{"id":"ext.demo","active":true,"authorized":true,
            "password_preferences":["color"]}]);
        assert!(validate_target("ext.demo", "color", &rows).is_ok());
        assert!(validate_target("ext.demo", "other", &rows).is_err());
        assert!(validate_target("ext.other", "color", &rows).is_err());
        rows[0]["authorized"] = false.into();
        assert!(validate_target("ext.demo", "color", &rows).is_err());
        rows[0]["authorized"] = true.into();
        rows[0]["active"] = false.into();
        assert!(validate_target("ext.demo", "color", &rows).is_err());
    }
}

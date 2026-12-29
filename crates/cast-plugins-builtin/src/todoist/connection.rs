use super::*;
use cast_storage::{Store, SystemKeychain};
use std::time::{SystemTime, UNIX_EPOCH};

const TOKEN: &str = "api-token";
const LOCKED: &str = "Unlock the system keychain to access Todoist credentials.";
const ENV: &str =
    "Todoist uses an environment token. Remove it and restart AeroCast to manage the saved token.";
const CHECK: &str = "https://api.todoist.com/api/v1/user";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn store() -> Result<Store, &'static str> {
    #[cfg(target_os = "macos")]
    let path = dirs::home_dir().map(|p| p.join("Library/Application Support/io.aerocast/store.db"));
    #[cfg(not(target_os = "macos"))]
    let path = dirs::data_local_dir().map(|p| p.join("aerocast/store.db"));
    Store::open(&path.ok_or(LOCKED)?).map_err(|_| LOCKED)
}

fn unlock(db: &mut Store) -> Result<(), &'static str> {
    if db.unlock_with_keychain(&SystemKeychain, now()) != cast_storage::KeyStateKind::Unlocked {
        return Err(LOCKED);
    }
    Ok(())
}

fn environment() -> Option<Zeroizing<String>> {
    ["AEROCAST_TODOIST_TOKEN", "TODOIST_API_TOKEN"]
        .into_iter()
        .find_map(|name| {
            std::env::var(name)
                .ok()
                .map(Zeroizing::new)
                .filter(|v| !v.is_empty())
        })
}

pub(super) fn from_env() -> bool {
    environment().is_some()
}

pub(super) fn with_token<T>(
    use_token: impl FnOnce(&str) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    if let Some(token) = environment() {
        return use_token(&token);
    }
    let mut db = store()?;
    if !db.has_ext_secret(ID, TOKEN).map_err(|_| LOCKED)? {
        return Err(SETUP);
    }
    unlock(&mut db)?;
    let token = db
        .get_ext_secret(ID, TOKEN)
        .map_err(|_| LOCKED)?
        .ok_or(SETUP)?;
    drop(db);
    use_token(std::str::from_utf8(&token).map_err(|_| SETUP)?)
}

pub(super) fn actions() -> Vec<ActionNode> {
    [
        ("open", "Connect or Replace Token"),
        ("test", "Test Connection"),
        ("disconnect", "Disconnect Todoist"),
    ]
    .into_iter()
    .map(|(id, title)| ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        destructive: id == "disconnect",
        shortcut: (id == "open").then(|| "Enter".into()),
        section: None,
    })
    .collect()
}

pub(super) fn form() -> PluginActionOutcome {
    let mut token = field(
        "token",
        "API token",
        "Todoist → Settings → Integrations → Developer",
        FormFieldKind::Password,
    );
    token.required = true;
    PluginActionOutcome::PushForm {
        title: "Connect Todoist".into(),
        submit_label: "Test & Connect".into(),
        fields: vec![token],
    }
}

fn done(message: &str) -> PluginActionOutcome {
    PluginActionOutcome::Done {
        hide_overlay: false,
        hud: None,
        toast: Some(message.into()),
    }
}

fn check(token: &str, cancelled: &dyn Fn() -> bool) -> Result<(), &'static str> {
    let bytes = request(CHECK, None, token, cancelled)?;
    if serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| v["id"].is_string()) {
        Ok(())
    } else {
        Err("Could not verify the Todoist account.")
    }
}

pub(super) fn execute(action: &str, cancelled: &dyn Fn() -> bool) -> PluginActionOutcome {
    let result = match action {
        "open" if !from_env() => {
            let mut setup = form();
            if let PluginActionOutcome::PushForm { title, .. } = &mut setup
                && store().is_ok_and(|db| db.has_ext_secret(ID, TOKEN).unwrap_or(false))
            {
                *title = "Todoist · Replace saved API token".into();
            }
            return setup;
        }
        "open" | "test" => with_token(|token| check(token, cancelled)).map(|()| {
            if from_env() {
                "Connected to Todoist via environment token"
            } else {
                "Connected to Todoist"
            }
        }),
        "disconnect" if from_env() => Err(ENV),
        "disconnect" => store().and_then(|mut db| {
            if db.has_ext_secret(ID, TOKEN).map_err(|_| LOCKED)? {
                unlock(&mut db)?;
            }
            if cancelled() {
                return Err("Cancelled");
            }
            db.ext_storage_remove(ID, TOKEN).map_err(|_| LOCKED)?;
            Ok("Todoist disconnected")
        }),
        _ => Err("Unknown Todoist action"),
    };
    match result {
        Ok(message) => done(message),
        Err(SETUP) => form(),
        Err(message) => PluginActionOutcome::Error(message.into()),
    }
}

pub(super) fn save(token: &str, cancelled: &dyn Fn() -> bool) -> PluginActionOutcome {
    let token = token.trim();
    let result = (|| {
        if from_env() {
            return Err(ENV);
        }
        check(token, cancelled)?;
        if cancelled() {
            return Err("Cancelled");
        }
        let mut db = store()?;
        unlock(&mut db)?;
        if cancelled() {
            return Err("Cancelled");
        }
        db.put_ext_secret(ID, TOKEN, token.as_bytes(), now())
            .map_err(|_| LOCKED)
    })();
    match result {
        Ok(()) => done("Todoist connected"),
        Err(message) => PluginActionOutcome::FormValidationErrors(BTreeMap::from([(
            "token".into(),
            message.into(),
        )])),
    }
}

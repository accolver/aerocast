//! Linux desktop session integrations. Run on a worker, never the UI thread.
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
    time::Duration,
};
use zbus::blocking::{Connection, Proxy};

const ENTRY: &str = "autostart/io.aerocast.AeroCast.desktop";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";

const HEADER: &str = "[Desktop Entry]\nType=Application\nName=AeroCast\nX-AeroCast-Managed=true\nTerminal=false\nExec=";

pub fn set_login(enabled: bool) -> io::Result<()> {
    if std::env::var_os("AEROCAST_CONFIG").is_some_and(|s| !s.is_empty()) {
        return Err(io::Error::other(
            "custom AEROCAST_CONFIG; login settings left untouched",
        ));
    }
    let root = dirs::config_dir().ok_or_else(|| io::Error::other("no XDG config directory"))?;
    reconcile(&root, &std::env::current_exe()?, enabled)
}

fn reconcile(root: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    if !root.is_absolute() || !exe.is_absolute() {
        return Err(io::Error::other("absolute paths required for autostart"));
    }
    let path = root.join(ENTRY);
    let service = ["graphical-session.target", "default.target"]
        .into_iter()
        .map(|target| root.join(format!("systemd/user/{target}.wants/aerocast.service")));
    let mut external = false;
    for unit in service {
        external |= unit.try_exists()?;
    }
    let current = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= 32768 => {
            let content = fs::read_to_string(&path)?;
            if !content.strip_prefix(HEADER).is_some_and(|exec| {
                exec.starts_with("\"/")
                    && exec.ends_with("\" --hidden\n")
                    && exec.lines().count() == 1
            }) {
                return Err(io::Error::other(
                    "refusing to modify unmanaged AeroCast login entry",
                ));
            }
            Some(content)
        }
        Ok(_) => {
            return Err(io::Error::other(
                "unexpected AeroCast login file type or size",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if !enabled || external {
        if current.is_some() {
            fs::remove_file(&path)?;
        }
        if external {
            return Err(io::Error::other(
                "login managed separately by enabled systemd user unit aerocast.service",
            ));
        }
        return Ok(());
    }
    let exe = exe
        .to_str()
        .filter(|s| !s.chars().any(char::is_control) && !s.contains(['"', '\\', '$', '`']))
        .ok_or_else(|| io::Error::other("unsupported executable path for XDG Exec"))?;
    let desired = format!("{HEADER}\"{}\" --hidden\n", exe.replace('%', "%%"));
    if current.as_ref() == Some(&desired) {
        return Ok(());
    }
    let dir = root.join("autostart");
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".aerocast-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        file.write_all(desired.as_bytes())?;
        file.sync_all()?;
        if current.is_some() {
            fs::rename(&tmp, &path)
        } else {
            // Do not overwrite a concurrently installed foreign entry.
            fs::hard_link(&tmp, &path)
        }
    })();
    let _ = fs::remove_file(tmp);
    result
}

struct Item(Arc<dyn Fn() + Send + Sync>);

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "io.aerocast.AeroCast"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "AeroCast"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        if cast_platform::app_icon::linux_tray_pixmaps().is_empty() {
            "io.aerocast.AeroCast"
        } else {
            ""
        }
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        cast_platform::app_icon::linux_tray_pixmaps().to_vec()
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn window_id(&self) -> u32 {
        0
    }
    fn activate(&self, _x: i32, _y: i32) {
        (self.0)();
    }
}

fn watcher(connection: &Connection) -> zbus::Result<Proxy<'_>> {
    let proxy = Proxy::new(connection, WATCHER, "/StatusNotifierWatcher", WATCHER)?;
    if !proxy.get_property::<bool>("IsStatusNotifierHostRegistered")? {
        return Err(zbus::Error::Failure("no StatusNotifier tray host".into()));
    }
    Ok(proxy)
}

fn register(connection: &Connection, activate: Arc<dyn Fn() + Send + Sync>) -> zbus::Result<()> {
    connection.object_server().at(ITEM, Item(activate))?;
    watcher(connection)?.call("RegisterStatusNotifierItem", &(ITEM,))
}

/// A dedicated bus connection owns the item. Disconnecting removes it from the host.
pub struct Tray(Connection);

impl Tray {
    pub fn new(activate: Arc<dyn Fn() + Send + Sync>) -> zbus::Result<Self> {
        let connection = zbus::blocking::connection::Builder::session()?
            .method_timeout(Duration::from_secs(3))
            .build()?;
        register(&connection, activate)?;
        Ok(Self(connection))
    }

    pub fn registered(&self) -> zbus::Result<bool> {
        let items: Vec<String> = watcher(&self.0)?.get_property("RegisteredStatusNotifierItems")?;
        Ok(self
            .0
            .unique_name()
            .is_some_and(|name| items.contains(&format!("{name}{ITEM}"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_is_hidden_escaped_and_reversible() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exe = Path::new("/opt/Some App/100%/aerocast-daemon");
        reconcile(root, exe, true).unwrap();
        let entry = root.join(ENTRY);
        assert!(
            fs::read_to_string(&entry)
                .unwrap()
                .contains("\nExec=\"/opt/Some App/100%%/aerocast-daemon\" --hidden\n")
        );
        reconcile(root, exe, true).unwrap();
        reconcile(root, exe, false).unwrap();
        assert!(!entry.exists());
        reconcile(root, exe, false).unwrap();
    }

    #[test]
    fn login_preserves_foreign_files_and_rejects_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let entry = root.join(ENTRY);
        let exe = Path::new("/bin/aerocast-daemon");
        assert!(reconcile(root, Path::new("/tmp/bad\nExec=other"), true).is_err());
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        fs::write(&entry, "user entry").unwrap();
        for enabled in [true, false] {
            assert!(reconcile(root, exe, enabled).is_err());
            assert_eq!(fs::read_to_string(&entry).unwrap(), "user entry");
        }
        fs::remove_file(&entry).unwrap();
        std::os::unix::fs::symlink(root.join("foreign"), &entry).unwrap();
        assert!(reconcile(root, exe, true).is_err());
        assert!(!root.join("foreign").exists());
    }

    #[test]
    fn login_avoids_duplicate_systemd_start() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let service = root.join("systemd/user/graphical-session.target.wants/aerocast.service");
        fs::create_dir_all(service.parent().unwrap()).unwrap();
        fs::write(service, "").unwrap();
        assert!(reconcile(root, Path::new("/bin/aerocast-daemon"), true).is_err());
        assert!(!root.join(ENTRY).exists());
    }

    struct Watcher;

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            true
        }
        fn register_status_notifier_item(&self, path: &str) -> zbus::fdo::Result<()> {
            if path != ITEM {
                return Err(zbus::fdo::Error::InvalidArgs(path.into()));
            }
            Ok(())
        }
    }

    #[test]
    #[ignore = "run under dbus-run-session with an isolated session bus"]
    fn tray_registers_and_forwards_activation() {
        let watcher = Connection::session().unwrap();
        watcher
            .object_server()
            .at("/StatusNotifierWatcher", Watcher)
            .unwrap();
        watcher.request_name(WATCHER).unwrap();
        let item = Connection::session().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        register(
            &item,
            Arc::new(move || {
                let _ = tx.send(());
            }),
        )
        .unwrap();
        let proxy = Proxy::new(
            &watcher,
            item.unique_name().unwrap(),
            ITEM,
            "org.kde.StatusNotifierItem",
        )
        .unwrap();
        assert_eq!(proxy.get_property::<String>("Title").unwrap(), "AeroCast");
        assert_eq!(proxy.get_property::<String>("IconName").unwrap(), "");
        let pixmaps = proxy
            .get_property::<Vec<(i32, i32, Vec<u8>)>>("IconPixmap")
            .unwrap();
        assert_eq!(pixmaps.len(), 2);
        proxy.call::<_, _, ()>("Activate", &(0i32, 0i32)).unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap();
    }
}

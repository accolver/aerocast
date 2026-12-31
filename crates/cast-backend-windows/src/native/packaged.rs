//! Store apps have a shell identity, not a path that can be copied or executed.
use super::*;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, BHID_EnumItems, FOLDERID_AppsFolder,
    IApplicationActivationManager, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
use windows::core::PCWSTR;

struct Apartment(bool);

impl Apartment {
    fn enter() -> Option<Self> {
        // SAFETY: reserved parameter is null; do not uninitialize a borrowed apartment.
        let status = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        (status >= 0 || status == windows::Win32::Foundation::RPC_E_CHANGED_MODE.0)
            .then_some(Self(status >= 0))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: paired with this thread's successful CoInitializeEx.
            unsafe { CoUninitialize() };
        }
    }
}

fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: on success the item returns a NUL-terminated CoTaskMem string.
    unsafe {
        let raw = item.GetDisplayName(kind).ok()?;
        if raw.is_null() {
            return None;
        }
        let name = raw.to_string().ok();
        CoTaskMemFree(raw.0.cast());
        name
    }
}

pub(super) fn append(apps: &mut Vec<InstalledApp>) {
    let Some(_apartment) = Apartment::enter() else {
        return;
    };
    // SAFETY: use the current user's shell folder. All interfaces are local
    // and are dropped before leaving the COM apartment, including on errors.
    let Ok(folder): windows::core::Result<IShellItem> =
        (unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) })
    else {
        return;
    };
    // SAFETY: the AppsFolder interface is valid for the lifetime of enumeration.
    let Ok(items): windows::core::Result<IEnumShellItems> =
        (unsafe { folder.BindToHandler(None, &BHID_EnumItems) })
    else {
        return;
    };
    let mut seen = std::collections::HashSet::new();
    for _ in 0..16_384 {
        let mut row = [None];
        // SAFETY: one output slot; the fetched count may be omitted for one item.
        if unsafe { items.Next(&mut row, None) }.is_err() {
            break;
        }
        let [Some(item)] = row else { break };
        let Some(id) = display_name(&item, SIGDN_PARENTRELATIVEPARSING) else {
            continue;
        };
        if !super::super::package_id(&id) || !seen.insert(id.clone()) {
            continue;
        }
        let Some(name) = display_name(&item, SIGDN_NORMALDISPLAY) else {
            continue;
        };
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            continue;
        }
        apps.push(InstalledApp {
            app_id: format!("uwp/{id}"),
            name,
            path: PathBuf::new(),
            keywords: vec!["Microsoft Store".into()],
        });
    }
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
}

pub(super) fn activate(id: &str) -> Result<(), PlatformError> {
    let _apartment = Apartment::enter()
        .ok_or_else(|| PlatformError::Failed("Cannot initialize Windows app activation".into()))?;
    let id: Vec<u16> = id.encode_utf16().chain([0]).collect();
    // SAFETY: the validated app identity stays terminated through activation;
    // no command line, file association or shell text is evaluated.
    unsafe {
        let manager: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
                .map_err(|e| PlatformError::Failed(e.to_string()))?;
        manager
            .ActivateApplication(PCWSTR(id.as_ptr()), PCWSTR::null(), AO_NONE)
            .map(|_| ())
            .map_err(|e| PlatformError::Failed(e.to_string()))
    }
}

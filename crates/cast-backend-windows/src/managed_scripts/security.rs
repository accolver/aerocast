use super::{File, denied, io};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, DELETE, FILE_ALL_ACCESS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn with_user<T>(run: impl FnOnce(PSID) -> io::Result<T>) -> io::Result<T> {
    let mut token = null_mut();
    let mut user = [0usize; 32];
    let mut len = 0;
    // SAFETY: OpenProcessToken creates one handle on success. TOKEN_USER and
    // its SID are copied into the aligned user buffer before closing the token.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let ok = GetTokenInformation(
            token,
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(&user) as u32,
            &mut len,
        );
        let error = (ok == 0).then(io::Error::last_os_error);
        CloseHandle(token);
        if let Some(error) = error {
            return Err(error);
        }
        if (len as usize) < size_of::<TOKEN_USER>() {
            return Err(denied("Incomplete Windows token identity"));
        }
        let me = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if me.is_null() || IsValidSid(me) == 0 {
            return Err(denied("Invalid Windows user SID"));
        }
        run(me)
    }
}

/// Elevated tokens can default to BUILTIN\Administrators as owner. Set the
/// actual user SID and a protected, user-only DACL at creation, never by
/// changing ownership or permissions on an object found at an existing name.
fn create_private<T>(
    path: &Path,
    inherit: u32,
    create: impl FnOnce(*const u16, &SECURITY_ATTRIBUTES) -> io::Result<T>,
) -> io::Result<T> {
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(denied("Invalid character in managed path"));
    }
    name.push(0);
    with_user(|me| {
        let mut buffer = [0u32; 64]; // ACL header + one allow ACE with a maximum-size SID
        let acl = buffer.as_mut_ptr().cast();
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let sd = (&raw mut descriptor).cast();
        // SAFETY: the aligned ACL, absolute descriptor and TokenUser SID all
        // remain live until the synchronous CreateDirectoryW/CreateFileW returns.
        unsafe {
            if InitializeAcl(acl, size_of_val(&buffer) as u32, ACL_REVISION) == 0
                || AddAccessAllowedAceEx(acl, ACL_REVISION, inherit, FILE_ALL_ACCESS, me) == 0
                || InitializeSecurityDescriptor(sd, 1) == 0
                || SetSecurityDescriptorOwner(sd, me, 0) == 0
                || SetSecurityDescriptorDacl(sd, 1, acl, 0) == 0
                || SetSecurityDescriptorControl(sd, SE_DACL_PROTECTED, SE_DACL_PROTECTED) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        create(
            name.as_ptr(),
            &SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            },
        )
    })
}

pub(super) fn create_dir(path: &Path) -> io::Result<()> {
    create_private(
        path,
        OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
        |name, attrs| {
            // SAFETY: create_private supplies a terminated name and a live descriptor.
            if unsafe { CreateDirectoryW(name, attrs) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        },
    )
}

pub(super) fn create_file(path: &Path) -> io::Result<File> {
    create_private(path, 0, |name, attrs| {
        // SAFETY: the name and descriptor are live. CREATE_NEW, no sharing
        // and OPEN_REPARSE_POINT retain exclusive, no-clobber staging.
        let handle = unsafe {
            CreateFileW(
                name,
                FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
                0,
                attrs,
                CREATE_NEW,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: this new synchronous file handle is now owned solely by File.
        Ok(unsafe { File::from_raw_handle(handle) })
    })
}

/// An inherited descriptor is acceptable only if it is private. Never rewrite
/// the user's ACLs. Administrators and SYSTEM may own a profile ancestor, but
/// the actual script directory and every file must belong to the token user.
pub(super) fn private(file: &File, ancestor: bool) -> io::Result<()> {
    with_user(|me| check_access(file, ancestor, me))
}

fn check_access(file: &File, ancestor: bool, me: PSID) -> io::Result<()> {
    // Bound the security descriptor; refuse oversized or unreadable ACLs.
    let mut storage = vec![0usize; 65536 / size_of::<usize>()];
    let sd = storage.as_mut_ptr().cast();
    let mut len = 0;
    let mut owner = null_mut();
    let mut dacl = null_mut();
    let (mut present, mut defaulted) = (0, 0);
    // SAFETY: the OS returns a self-relative descriptor in live, aligned
    // storage. The SID, ACL and ACE pointers below borrow those buffers only.
    unsafe {
        if GetKernelObjectSecurity(
            file.as_raw_handle(),
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            sd,
            size_of_val(storage.as_slice()) as u32,
            &mut len,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0
            || owner.is_null()
            || IsValidSid(owner) == 0
            || GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) == 0
            || present == 0
            || dacl.is_null()
            || IsValidAcl(dacl) == 0
        {
            return Err(denied("Missing or invalid owner SID or DACL"));
        }
        let system = |sid| {
            IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
        };
        if EqualSid(me, owner) == 0 && !(ancestor && system(owner)) {
            return Err(denied(
                "Owner is not the current Windows user; choose a new private scripts directory",
            ));
        }
        for index in 0..(*dacl).AceCount {
            let mut raw = null_mut();
            if GetAce(dacl, index.into(), &mut raw) == 0 || raw.is_null() {
                return Err(denied("Cannot read DACL entry"));
            }
            let header = &*raw.cast::<ACE_HEADER>();
            match header.AceType {
                1 => continue,                  // ACCESS_DENIED_ACE
                0 if header.AceSize >= 16 => {} // ACCESS_ALLOWED_ACE with SID header
                _ => return Err(denied("Unsupported DACL entry type")),
            }
            let allow = &*raw.cast::<ACCESS_ALLOWED_ACE>();
            let read_only = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | 0xa000_0000;
            if allow.Mask & !read_only == 0 {
                continue;
            }
            let sid = raw.byte_add(std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart));
            if IsValidSid(sid) == 0 || GetLengthSid(sid) + 8 > u32::from(header.AceSize) {
                return Err(denied("Invalid DACL trustee SID"));
            }
            let creator = u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0
                && IsWellKnownSid(sid, WinCreatorOwnerSid) != 0;
            if !creator && !system(sid) && EqualSid(sid, me) == 0 {
                return Err(denied("DACL grants write access to another user or group"));
            }
        }
    }
    Ok(())
}

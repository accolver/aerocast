use super::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, File, denied, io};
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// An inherited descriptor is acceptable only if it is private. Never rewrite
/// the user's ACLs. Administrators and SYSTEM may own a profile ancestor, but
/// the actual script directory and every file must belong to the token user.
pub(super) fn private(file: &File, ancestor: bool) -> io::Result<()> {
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
        CloseHandle(token);
        if ok == 0 || (len as usize) < size_of::<TOKEN_USER>() {
            return Err(denied());
        }
    }
    // Bound the security descriptor; refuse oversized or unreadable ACLs.
    let mut storage = vec![0usize; 65536 / size_of::<usize>()];
    let sd = storage.as_mut_ptr().cast();
    let mut owner = null_mut();
    let mut dacl = null_mut();
    let (mut present, mut defaulted) = (0, 0);
    // SAFETY: the OS returns a self-relative descriptor in live, aligned
    // storage. The SID, ACL and ACE pointers below borrow those buffers only.
    unsafe {
        let me = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if me.is_null()
            || IsValidSid(me) == 0
            || GetKernelObjectSecurity(
                file.as_raw_handle(),
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                sd,
                size_of_val(storage.as_slice()) as u32,
                &mut len,
            ) == 0
            || GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0
            || owner.is_null()
            || IsValidSid(owner) == 0
            || GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) == 0
            || present == 0
            || dacl.is_null()
            || IsValidAcl(dacl) == 0
        {
            return Err(denied());
        }
        let system = |sid| {
            IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
        };
        if EqualSid(me, owner) == 0 && !(ancestor && system(owner)) {
            return Err(denied());
        }
        for index in 0..(*dacl).AceCount {
            let mut raw = null_mut();
            if GetAce(dacl, index.into(), &mut raw) == 0 || raw.is_null() {
                return Err(denied());
            }
            let header = &*raw.cast::<ACE_HEADER>();
            match header.AceType {
                1 => continue,                  // ACCESS_DENIED_ACE
                0 if header.AceSize >= 16 => {} // ACCESS_ALLOWED_ACE with SID header
                _ => return Err(denied()),      // including conditional and object ACEs
            }
            let allow = &*raw.cast::<ACCESS_ALLOWED_ACE>();
            let read_only = FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0 | 0xa000_0000;
            if allow.Mask & !read_only == 0 {
                continue;
            }
            let sid = raw.byte_add(std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart));
            if IsValidSid(sid) == 0 || GetLengthSid(sid) + 8 > u32::from(header.AceSize) {
                return Err(denied());
            }
            let creator = u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0
                && IsWellKnownSid(sid, WinCreatorOwnerSid) != 0;
            if !creator && !system(sid) && EqualSid(sid, me) == 0 {
                return Err(denied());
            }
        }
    }
    Ok(())
}

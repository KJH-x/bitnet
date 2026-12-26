use crate::{error, io_error, WINDOWS_SERVICE_NAME};
use bitnet_core::{AppError, ErrorCode, Scope};
use std::{ffi::c_void, path::Path, ptr};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    System::Threading::*,
};

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub(crate) unsafe fn wide_string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while *p.add(len) != 0 && len < 32768 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

pub(crate) fn current_sid() -> Result<String, AppError> {
    process_sid(unsafe { GetCurrentProcess() })
}

pub(crate) fn process_sid(process: HANDLE) -> Result<String, AppError> {
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let mut needed = 0;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
        let mut storage = vec![0u64; (needed as usize).div_ceil(8)];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let user = &*storage.as_ptr().cast::<TOKEN_USER>();
        let mut text = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let s = wide_string(text);
        LocalFree(text.cast());
        Ok(s)
    }
}

pub(crate) fn ensure_service_identity(scope: Scope) -> Result<(), AppError> {
    if scope == Scope::User {
        return Ok(());
    }
    unsafe {
        let account = wide(&format!("NT SERVICE\\{WINDOWS_SERVICE_NAME}"));
        let (mut sidlen, mut domlen, mut use_type) = (0, 0, 0);
        LookupAccountNameW(
            ptr::null(),
            account.as_ptr(),
            ptr::null_mut(),
            &mut sidlen,
            ptr::null_mut(),
            &mut domlen,
            &mut use_type,
        );
        if sidlen == 0 {
            return Err(error(
                ErrorCode::CredentialsUnavailable,
                "Service identity is not provisioned",
            ));
        }
        let mut sid = vec![0u64; (sidlen as usize).div_ceil(8)];
        let mut domain = vec![0u16; domlen as usize];
        if LookupAccountNameW(
            ptr::null(),
            account.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut sidlen,
            domain.as_mut_ptr(),
            &mut domlen,
            &mut use_type,
        ) == 0
        {
            return Err(error(
                ErrorCode::CredentialsUnavailable,
                "Cannot resolve the service identity",
            ));
        }
        let mut service_sid = ptr::null_mut();
        if ConvertSidToStringSidW(sid.as_ptr() as *mut c_void, &mut service_sid) == 0 {
            return Err(error(
                ErrorCode::CredentialsUnavailable,
                "Cannot resolve service identity",
            ));
        }
        let expected = wide_string(service_sid);
        LocalFree(service_sid.cast());
        if current_sid()? != expected {
            return Err(error(
                ErrorCode::PermissionDenied,
                "System credentials may only be opened by the BitNet virtual service identity",
            ));
        }
    }
    Ok(())
}

pub(crate) fn restrict_acl(path: &Path, directory: bool, scope: Scope) -> Result<(), AppError> {
    ensure_service_identity(scope)?;
    let sid = current_sid()?;
    let flags = if directory { "OICI" } else { "" };
    let sddl = wide(&format!(
        "D:P(A;{flags};FA;;;SY)(A;{flags};FA;;;BA)(A;{flags};FA;;;{sid})"
    ));
    unsafe {
        let mut sd = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut sd,
            ptr::null_mut(),
        ) == 0
        {
            return Err(error(
                ErrorCode::PermissionDenied,
                "Cannot build a private credential ACL",
            ));
        }
        let (mut present, mut defaulted, mut dacl) = (0, 0, ptr::null_mut());
        let ok = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
        let path = wide(&path.to_string_lossy());
        let result = if ok == 0 || present == 0 {
            1
        } else {
            SetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null(),
            )
        };
        LocalFree(sd);
        if result != 0 {
            return Err(error(
                ErrorCode::PermissionDenied,
                "Cannot restrict credential access; refusing to save",
            ));
        }
    }
    Ok(())
}

pub(crate) fn replace_file(from: &Path, to: &Path) -> Result<(), AppError> {
    use windows_sys::Win32::Storage::FileSystem::*;
    let from = wide(&from.to_string_lossy());
    let to = wide(&to.to_string_lossy());
    if unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io_error(std::io::Error::last_os_error()));
    }
    Ok(())
}

pub(crate) fn dpapi(input: &[u8], protect: bool) -> Result<Vec<u8>, AppError> {
    use windows_sys::Win32::Security::Cryptography::*;
    if input.len() > u32::MAX as usize {
        return Err(error(
            ErrorCode::InvalidInput,
            "Credential data exceeds DPAPI limit",
        ));
    }
    let data = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr() as *mut u8,
    };
    let entropy_bytes = b"BitNet/accounts/v1/current-identity";
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_ptr() as *mut u8,
    };
    unsafe {
        let mut output: CRYPT_INTEGER_BLOB = std::mem::zeroed();
        let ok = if protect {
            CryptProtectData(
                &data,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &data,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(error(
                ErrorCode::CredentialsUnavailable,
                "DPAPI could not protect or unlock credentials for this identity",
            ));
        }
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        // DPAPI owns this buffer; erase plaintext before returning it to the local allocator.
        if !protect {
            zeroize::Zeroize::zeroize(std::slice::from_raw_parts_mut(
                output.pbData,
                output.cbData as usize,
            ));
        }
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;

    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

    struct LocalAllocation(*mut c_void);

    impl Drop for LocalAllocation {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
    }

    fn assert_private_credential_acl(descriptor: &LocalAllocation, user_sid: &str) {
        // Both the descriptor and its ACL were constructed by Windows. Inspect the actual
        // trustees because an SDDL string may abbreviate some SIDs, including LocalSystem.
        unsafe {
            let mut user = LocalAllocation(ptr::null_mut());
            let sid = wide(user_sid);
            assert_ne!(ConvertStringSidToSidW(sid.as_ptr(), &mut user.0), 0);

            let (mut control, mut revision) = (0, 0);
            assert_ne!(
                GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision),
                0
            );
            assert_ne!(control & SE_DACL_PROTECTED, 0);

            let (mut present, mut defaulted, mut acl) = (0, 0, ptr::null_mut());
            assert_ne!(
                GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut acl, &mut defaulted),
                0
            );
            assert_ne!(present, 0);
            assert!(!acl.is_null());

            let (mut has_user, mut has_system, mut has_admins) = (false, false, false);
            for index in 0..u32::from((*acl).AceCount) {
                let mut entry = ptr::null_mut();
                assert_ne!(GetAce(acl, index, &mut entry), 0);
                let header = &*entry.cast::<ACE_HEADER>();
                assert_eq!(header.AceType, ACCESS_ALLOWED_ACE_TYPE);
                assert_eq!(
                    u32::from(header.AceFlags),
                    OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
                );

                let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
                assert_eq!((*entry).Mask, FILE_ALL_ACCESS);
                let sid = (&raw mut (*entry).SidStart).cast();
                let is_user = EqualSid(sid, user.0) != 0;
                let is_system = IsWellKnownSid(sid, WinLocalSystemSid) != 0;
                let is_admins = IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0;
                assert!(is_user || is_system || is_admins, "unexpected trustee");
                has_user |= is_user;
                has_system |= is_system;
                has_admins |= is_admins;
            }
            assert!(has_user, "missing current user");
            assert!(has_system, "missing LocalSystem");
            assert!(has_admins, "missing Administrators");
        }
    }

    #[test]
    fn credential_acl_is_protected_and_has_no_general_users() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        restrict_acl(temp.path(), true, Scope::User).unwrap();
        let mut descriptor = LocalAllocation(ptr::null_mut());
        unsafe {
            let path = wide(&temp.path().to_string_lossy());
            assert_eq!(
                GetNamedSecurityInfoW(
                    path.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut descriptor.0,
                ),
                0
            );
        }
        assert_private_credential_acl(&descriptor, &current_sid().unwrap());
    }

    #[test]
    fn credential_acl_accepts_an_aliased_user_sid() {
        let mut descriptor = LocalAllocation(ptr::null_mut());
        let sddl = wide("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        unsafe {
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut descriptor.0,
                    ptr::null_mut(),
                ),
                0
            );
        }
        assert_private_credential_acl(&descriptor, "S-1-5-18");
    }
}

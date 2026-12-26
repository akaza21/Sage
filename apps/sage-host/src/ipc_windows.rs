//! Windows named-pipe DACL setup and server-process SID verification.

use std::mem::size_of;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    ACL, ACL_REVISION, AddAccessAllowedAce, EqualSid, GetLengthSid, GetTokenInformation,
    InitializeAcl, InitializeSecurityDescriptor, IsValidSid, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR, SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::IpcError;

const GENERIC_READ_WRITE: u32 = 0xc000_0000;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

pub(super) fn current_user_sid() -> Result<Vec<u8>, IpcError> {
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that does not need to be closed.
    process_user_sid(unsafe { GetCurrentProcess() })
}

pub(super) fn verify_pipe_server_current_user(pipe: HANDLE) -> Result<(), IpcError> {
    let mut server_pid: u32 = 0;
    // SAFETY: `pipe` is a live named-pipe client handle owned by the caller.
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut server_pid) } == 0 || server_pid == 0 {
        return Err(IpcError::Security(
            "GetNamedPipeServerProcessId failed".into(),
        ));
    }
    // SAFETY: opens the pipe server process with limited query rights only; closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, server_pid) };
    if process.is_null() {
        return Err(IpcError::Security(
            "OpenProcess on pipe server failed".into(),
        ));
    }
    let server_sid = process_user_sid(process);
    // SAFETY: `process` is a valid non-null handle returned by `OpenProcess`.
    unsafe { CloseHandle(process) };
    let server_sid = server_sid?;
    let expected_sid = current_user_sid()?;
    // SAFETY: both buffers hold validated SIDs returned by `process_user_sid`.
    let equal = unsafe {
        EqualSid(
            server_sid.as_ptr().cast_mut().cast(),
            expected_sid.as_ptr().cast_mut().cast(),
        )
    };
    if equal == 0 {
        return Err(IpcError::Security(
            "named pipe server SID does not match current user".into(),
        ));
    }
    Ok(())
}

fn process_user_sid(process: HANDLE) -> Result<Vec<u8>, IpcError> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `process` is a valid process handle; `token` is closed below on success.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(IpcError::Security("OpenProcessToken failed".into()));
    }
    let res = (|| {
        let mut needed = 0_u32;
        // SAFETY: querying buffer size with null output pointer.
        unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
        if needed == 0 || needed > 64 * 1024 {
            return Err(IpcError::Security("TokenUser size invalid".into()));
        }
        let mut words = vec![0_u64; (needed as usize).div_ceil(size_of::<u64>())];
        let mut returned = 0_u32;
        // SAFETY: `words` is 8-byte aligned with at least `needed` writable bytes.
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                words.as_mut_ptr().cast(),
                needed,
                &mut returned,
            )
        } == 0
            || returned > needed
        {
            return Err(IpcError::Security("GetTokenInformation failed".into()));
        }
        // SAFETY: `words` begins with an initialized `TOKEN_USER`.
        let sid = unsafe { (*(words.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        // SAFETY: `sid` points inside `words`.
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
            return Err(IpcError::Security("invalid user SID".into()));
        }
        // SAFETY: `IsValidSid(sid)` succeeded above.
        let len = unsafe { GetLengthSid(sid) } as usize;
        if len == 0 || len > 68 {
            return Err(IpcError::Security("invalid SID length".into()));
        }
        // SAFETY: `sid` is a valid initialized SID of `len` bytes inside `words`.
        Ok(unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), len) }.to_vec())
    })();
    // SAFETY: `token` was opened by `OpenProcessToken`.
    unsafe { CloseHandle(token) };
    res
}

pub(super) struct PipeSecurity {
    _descriptor: Box<SECURITY_DESCRIPTOR>,
    _acl: Vec<u64>,
    pub(super) attributes: SECURITY_ATTRIBUTES,
}

impl PipeSecurity {
    pub(super) fn new(user_sid: &[u8]) -> Result<Self, IpcError> {
        let acl_bytes = (size_of::<ACL>() + 8 + user_sid.len() + 3) & !3;
        let mut descriptor = Box::new(SECURITY_DESCRIPTOR::default());
        let mut acl = vec![0_u64; acl_bytes.div_ceil(size_of::<u64>())];
        let descriptor_ptr = std::ptr::from_mut(descriptor.as_mut()).cast();
        let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
        // SAFETY: `descriptor_ptr` and `acl_ptr` point to owned aligned buffers kept alive by `Self`.
        let ok = unsafe {
            InitializeSecurityDescriptor(descriptor_ptr, SECURITY_DESCRIPTOR_REVISION) != 0
                && InitializeAcl(acl_ptr, acl_bytes as u32, ACL_REVISION) != 0
                && AddAccessAllowedAce(
                    acl_ptr,
                    ACL_REVISION,
                    GENERIC_READ_WRITE,
                    user_sid.as_ptr().cast_mut().cast(),
                ) != 0
                && SetSecurityDescriptorDacl(descriptor_ptr, 1, acl_ptr, 0) != 0
        };
        if !ok {
            return Err(IpcError::Security("failed to initialize pipe DACL".into()));
        }
        Ok(Self {
            attributes: SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor_ptr,
                bInheritHandle: 0,
            },
            _descriptor: descriptor,
            _acl: acl,
        })
    }
}

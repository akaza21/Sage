use super::super::BrowserMcpError;
use std::mem::size_of;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    ACL, ACL_REVISION, AddAccessAllowedAce, GetLengthSid, GetTokenInformation, InitializeAcl,
    InitializeSecurityDescriptor, IsValidSid, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
    SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const GENERIC_READ_WRITE: u32 = 0xc000_0000;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

pub(super) fn current_user_sid() -> Result<Vec<u8>, BrowserMcpError> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle; `&mut token` is closed before returning.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(BrowserMcpError::Unauthorized);
    }
    let result = (|| {
        let mut needed = 0_u32;
        // SAFETY: `token` is live; null buffer with length 0 queries the required `TOKEN_USER` byte size.
        unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
        if needed == 0 || needed > 64 * 1024 {
            return Err(BrowserMcpError::Unauthorized);
        }
        let mut words = vec![0_u64; (needed as usize).div_ceil(size_of::<u64>())];
        let mut returned = 0_u32;
        // SAFETY: `token` is live and `words` is 8-byte aligned with at least `needed` writable bytes.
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
            return Err(BrowserMcpError::Unauthorized);
        }
        // SAFETY: `GetTokenInformation(TokenUser)` initialized a `TOKEN_USER` at the aligned start of `words`.
        let sid = unsafe { (*(words.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        // SAFETY: `sid` points inside live `words` while `IsValidSid` validates it.
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
            return Err(BrowserMcpError::Unauthorized);
        }
        // SAFETY: `IsValidSid(sid)` succeeded above, so `GetLengthSid` reads a valid SID.
        let length = unsafe { GetLengthSid(sid) } as usize;
        if length == 0 || length > 68 {
            return Err(BrowserMcpError::Unauthorized);
        }
        // SAFETY: `sid` is a valid initialized SID of `length` bytes inside `words`, which outlives the slice.
        Ok(unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), length) }.to_vec())
    })();
    // SAFETY: `token` was opened by `OpenProcessToken` above and is closed once here.
    unsafe { CloseHandle(token) };
    result
}

pub(super) struct PipeSecurity {
    _descriptor: Box<SECURITY_DESCRIPTOR>,
    _acl: Vec<u64>,
    pub(super) attributes: SECURITY_ATTRIBUTES,
}

impl PipeSecurity {
    pub(super) fn new(user_sid: &[u8]) -> Result<Self, BrowserMcpError> {
        if user_sid.is_empty() || user_sid.len() > 68 {
            return Err(BrowserMcpError::Unauthorized);
        }
        let acl_bytes = (size_of::<ACL>() + 8 + user_sid.len() + 3) & !3;
        let mut descriptor = Box::new(SECURITY_DESCRIPTOR::default());
        let mut acl = vec![0_u64; acl_bytes.div_ceil(size_of::<u64>())];
        let descriptor_ptr = std::ptr::from_mut(descriptor.as_mut()).cast();
        let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
        // SAFETY: `descriptor_ptr` and `acl_ptr` point to owned aligned buffers sized for one ACE
        // plus validated `user_sid`, and both stay alive inside `Self`.
        let initialized = unsafe {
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
        if !initialized {
            return Err(BrowserMcpError::Unauthorized);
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

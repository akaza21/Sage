#[cfg(windows)]
pub fn runs_on_the_desktop() -> bool {
    session_id() != Some(0)
}

#[cfg(not(windows))]
pub fn runs_on_the_desktop() -> bool {
    true
}

#[cfg(windows)]
fn session_id() -> Option<u32> {
    use windows_sys::Win32::{
        Security::{GetTokenInformation, TOKEN_QUERY, TokenSessionId},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    let mut raw = std::ptr::null_mut();
    // SAFETY: the pseudo handle of this process is always valid and `raw` is writable.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut raw) } == 0 {
        return None;
    }
    // SAFETY: OpenProcessToken succeeded, so `raw` is an owned handle that nothing else closes.
    let token = unsafe { crate::handle::NativeHandle::new(raw) }.ok()?;
    let mut session = 0_u32;
    let mut written = 0;
    // SAFETY: the token is open for queries, and the buffer is `session` with its exact size.
    let read = unsafe {
        GetTokenInformation(
            token.raw(),
            TokenSessionId,
            (&raw mut session).cast(),
            size_of::<u32>() as u32,
            &raw mut written,
        )
    };
    (read != 0).then_some(session)
}

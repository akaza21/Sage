use crate::passwords::{VaultError, VaultResult};

#[cfg(windows)]
pub fn confirm_user_for_hwnd(raw_hwnd: isize, message: &str) -> VaultResult<()> {
    use windows::{
        Security::Credentials::UI::{
            UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
        },
        Win32::{Foundation::HWND, System::WinRT::IUserConsentVerifierInterop},
        core::{HSTRING, factory},
    };
    use windows_future::IAsyncOperation;

    if raw_hwnd == 0 {
        return Err(VaultError::ConfirmationUnavailable);
    }
    let owner = HWND(raw_hwnd as *mut core::ffi::c_void);
    let unavailable = |_| VaultError::ConfirmationUnavailable;
    let availability = UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|operation| operation.get())
        .map_err(unavailable)?;
    if availability != UserConsentVerifierAvailability::Available {
        return Err(VaultError::ConfirmationUnavailable);
    }
    let interop =
        factory::<UserConsentVerifier, IUserConsentVerifierInterop>().map_err(unavailable)?;
    // SAFETY: `owner` is a non-null HWND for Sage's live window for the whole prompt.
    let operation: IAsyncOperation<UserConsentVerificationResult> =
        unsafe { interop.RequestVerificationForWindowAsync(owner, &HSTRING::from(message)) }
            .map_err(unavailable)?;
    match operation.get() {
        Ok(UserConsentVerificationResult::Verified) => Ok(()),
        _ => Err(VaultError::NotConfirmed),
    }
}

#[cfg(not(windows))]
pub fn confirm_user_for_hwnd(_raw_hwnd: isize, _message: &str) -> VaultResult<()> {
    Err(VaultError::Unsupported)
}

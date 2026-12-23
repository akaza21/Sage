use std::sync::{Arc, Mutex};

use windows::{
    Win32::{
        Foundation::E_FAIL,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
        UI::Shell::{
            FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
            FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation,
            IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
            IShellItem, SHCreateItemFromIDList, SHParseDisplayName, SICHINT_CANONICAL,
            TSF_DELETE_RECYCLE_IF_POSSIBLE,
        },
    },
    core::{HRESULT, PCWSTR, Ref, implement},
};

use sage_core::error::{AppError, AppResult};

use super::{ResourceTrashAuthority, verify_visible_source};

#[derive(Default)]
struct ProgressState {
    pre_delete_count: u8,
    post_delete_count: u8,
    post_delete_result: Option<HRESULT>,
    validation_error: Option<String>,
}

impl ProgressState {
    fn reject(&mut self, message: &str) -> windows::core::Result<()> {
        self.validation_error.get_or_insert_with(|| message.into());
        Err(E_FAIL.into())
    }

    fn record_pre(
        &mut self,
        item_matches: bool,
        visible_identity_valid: bool,
        transfer_flags: u32,
    ) -> windows::core::Result<()> {
        if !item_matches {
            return self
                .reject("Recycle Bin pre-delete callback item did not match the queued item");
        }
        if self.pre_delete_count != 0 || self.post_delete_count != 0 {
            return self.reject("Recycle Bin pre-delete callback was duplicated or out of order");
        }
        if !visible_identity_valid {
            return self.reject("Recycle Bin source identity changed before mutation");
        }
        if transfer_flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return self.reject("it cannot go to the Recycle Bin here, so it was not deleted");
        }
        self.pre_delete_count = 1;
        Ok(())
    }

    fn record_post(&mut self, item_matches: bool, result: HRESULT) -> windows::core::Result<()> {
        if !item_matches {
            return self
                .reject("Recycle Bin post-delete callback item did not match the queued item");
        }
        if self.pre_delete_count != 1 || self.post_delete_count != 0 {
            return self.reject("Recycle Bin post-delete callback was duplicated or out of order");
        }
        self.post_delete_count = 1;
        self.post_delete_result = Some(result);
        Ok(())
    }
}

#[implement(IFileOperationProgressSink)]
struct TrashProgressSink {
    authority: Arc<ResourceTrashAuthority>,
    queued_item: IShellItem,
    state: Arc<Mutex<ProgressState>>,
}

impl TrashProgressSink {
    fn item_matches(&self, item: &Ref<'_, IShellItem>) -> bool {
        same_shell_item_identity(&self.queued_item, item)
    }
}

fn same_shell_item_identity(queued_item: &IShellItem, item: &Ref<'_, IShellItem>) -> bool {
    item.as_ref()
        // SAFETY: both interfaces are live COM references borrowed for the duration of the call.
        .and_then(|item| unsafe { queued_item.Compare(item, SICHINT_CANONICAL.0 as u32).ok() })
        .is_some_and(|comparison| comparison == 0)
}

impl IFileOperationProgressSink_Impl for TrashProgressSink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn FinishOperations(&self, _hrresult: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreDeleteItem(
        &self,
        transfer_flags: u32,
        psiitem: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        let item_matches = self.item_matches(&psiitem);
        let visible_identity_valid = verify_visible_source(&self.authority).is_ok();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.record_pre(item_matches, visible_identity_valid, transfer_flags)
    }

    fn PostDeleteItem(
        &self,
        _dwflags: u32,
        psiitem: Ref<'_, IShellItem>,
        hrdelete: HRESULT,
        _psinewlycreated: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        let item_matches = self.item_matches(&psiitem);
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_post(item_matches, hrdelete)
    }

    fn PreRenameItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

fn operation_flags() -> FILEOPERATION_FLAGS {
    FILEOPERATION_FLAGS(
        FOFX_RECYCLEONDELETE.0
            | FOFX_EARLYFAILURE.0
            | FOFX_ADDUNDORECORD.0
            | FOF_ALLOWUNDO.0
            | FOF_NOCONFIRMATION.0
            | FOF_NOERRORUI.0
            | FOF_SILENT.0,
    )
}

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: this guard is constructed only after this thread initialized COM.
        unsafe { CoUninitialize() };
    }
}

fn run_shell_operation<C>(
    authority: Arc<ResourceTrashAuthority>,
    mutation_started: C,
) -> AppResult<()>
where
    C: FnOnce(Arc<ResourceTrashAuthority>),
{
    // SAFETY: the dedicated thread owns this STA for the lifetime of all COM values below.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|error| {
                AppError::InvalidRequest(format!("Recycle Bin COM initialization failed: {error}"))
            })?;
    }
    let _apartment = ComApartment;
    let canonical = std::fs::canonicalize(&authority.source_path).map_err(AppError::Io)?;
    let shell_path = canonical
        .to_string_lossy()
        .strip_prefix(r"\\?\")
        .map_or_else(|| canonical.to_string_lossy().into_owned(), str::to_owned);
    let path = shell_path
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut pidl = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated UTF-16 and `pidl` a valid out-pointer.
    unsafe { SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut pidl, 0, None) }.map_err(
        |error| {
            AppError::InvalidRequest(format!("Recycle Bin Shell PIDL creation failed: {error}"))
        },
    )?;
    // SAFETY: `pidl` was produced by the successful SHParseDisplayName call above.
    let item: IShellItem = unsafe { SHCreateItemFromIDList(pidl) }.map_err(|error| {
        AppError::InvalidRequest(format!("Recycle Bin Shell item creation failed: {error}"))
    })?;
    // SAFETY: COM is initialized on this thread and the CLSID reference is valid for the call.
    let operation: IFileOperation =
        unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER) }.map_err(
            |error| {
                AppError::InvalidRequest(format!("Recycle Bin operation creation failed: {error}"))
            },
        )?;
    // SAFETY: `operation` is a live IFileOperation created on this thread's apartment.
    unsafe { operation.SetOperationFlags(operation_flags()) }.map_err(|error| {
        AppError::InvalidRequest(format!("Recycle Bin flags were rejected: {error}"))
    })?;
    let state = Arc::new(Mutex::new(ProgressState::default()));
    let sink: IFileOperationProgressSink = TrashProgressSink {
        authority: Arc::clone(&authority),
        queued_item: item.clone(),
        state: Arc::clone(&state),
    }
    .into();
    // SAFETY: `operation`, `item` and `sink` are live COM objects owned by this frame.
    unsafe { operation.DeleteItem(&item, &sink) }.map_err(|error| {
        AppError::InvalidRequest(format!("Recycle Bin item queue failed: {error}"))
    })?;
    mutation_started(authority);
    // SAFETY: `operation` is a live IFileOperation with its item and sink queued above.
    let performed = unsafe { operation.PerformOperations() };
    // SAFETY: `operation` is a live IFileOperation whose queued operations have run.
    let aborted = unsafe { operation.GetAnyOperationsAborted() }.map_err(|error| {
        AppError::InvalidRequest(format!("Recycle Bin abort status failed: {error}"))
    })?;
    let state = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(error) = &state.validation_error {
        return Err(AppError::InvalidRequest(error.clone()));
    }
    performed.map_err(|error| {
        AppError::InvalidRequest(format!("Recycle Bin operation failed: {error}"))
    })?;
    validate_completion(aborted.as_bool(), &state)
}

fn validate_completion(aborted: bool, state: &ProgressState) -> AppResult<()> {
    if aborted {
        return Err(AppError::InvalidRequest(
            "Recycle Bin operation was aborted before completion".into(),
        ));
    }
    if state.pre_delete_count != 1 {
        return Err(AppError::InvalidRequest(
            "Recycle Bin pre-delete identity callback was not observed".into(),
        ));
    }
    let post = state.post_delete_result.ok_or_else(|| {
        AppError::InvalidRequest("Recycle Bin post-delete result was not observed".into())
    })?;
    if state.post_delete_count != 1 {
        return Err(AppError::InvalidRequest(
            "Recycle Bin post-delete callback count was not exact".into(),
        ));
    }
    post.ok().map_err(|error| {
        AppError::InvalidRequest(format!("Recycle Bin item deletion failed: {error}"))
    })
}

pub(super) fn recycle_on_sta<C>(
    authority: Arc<ResourceTrashAuthority>,
    mutation_started: C,
) -> AppResult<()>
where
    C: FnOnce(Arc<ResourceTrashAuthority>) + Send + 'static,
{
    std::thread::Builder::new()
        .name("sage-recycle-bin".into())
        .spawn(move || run_shell_operation(authority, mutation_started))
        .map_err(AppError::Io)?
        .join()
        .map_err(|_| AppError::InvalidRequest("Recycle Bin STA thread panicked".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_that_cannot_be_recycled_is_refused_before_it_is_deleted() {
        let mut state = ProgressState::default();
        assert!(state.record_pre(true, true, 0).is_err());
        assert_eq!(state.pre_delete_count, 0);
        assert!(state.validation_error.is_some());

        let recycles = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
        let mut state = ProgressState::default();
        assert!(state.record_pre(true, true, recycles).is_ok());
    }
}

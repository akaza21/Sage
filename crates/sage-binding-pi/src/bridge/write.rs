use super::{
    Refusal,
    files::{Edit, read},
};
use sage_workspace::{
    Workspace,
    checked_write::{Existing, write_checked},
};

pub(crate) fn commit(workspace: &Workspace, edit: &Edit) -> Result<(), Refusal> {
    super::path::admit_resolved(workspace, &edit.relative)?;
    if !unchanged(workspace, edit) {
        return Err(Refusal::Changed);
    }
    write_checked(
        workspace,
        &edit.relative,
        edit.new.as_bytes(),
        if edit.created {
            Existing::Refuse
        } else {
            Existing::Replace
        },
        || unchanged(workspace, edit),
    )
    .or_else(|_| settle_failed(workspace, edit))
}

fn settle_failed(workspace: &Workspace, edit: &Edit) -> Result<(), Refusal> {
    match read(workspace, &edit.relative) {
        Ok(Some(current)) if current == edit.new => Ok(()),
        _ if unchanged(workspace, edit) => Err(Refusal::WriteFailed),
        _ => Err(Refusal::Changed),
    }
}

fn unchanged(workspace: &Workspace, edit: &Edit) -> bool {
    read(workspace, &edit.relative)
        .is_ok_and(|current| current.as_deref() == (!edit.created).then_some(edit.old.as_str()))
}

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub(super) use native::attach;
#[cfg(windows)]
pub(crate) use native::detach;

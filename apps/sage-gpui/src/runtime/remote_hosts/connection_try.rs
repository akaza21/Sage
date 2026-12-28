//! One running try to connect to a saved computer. Dropping it stops the try.

use tokio::sync::oneshot;
use uuid::Uuid;

pub(crate) struct ConnectionTry {
    pub(super) id: Uuid,
    pub(super) may_ask: bool,
    pub(super) _stop: oneshot::Sender<()>,
}

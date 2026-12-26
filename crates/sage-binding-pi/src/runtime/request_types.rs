use crate::Request;

pub(in crate::runtime) struct Reservation {
    pub(in crate::runtime) command_id: String,
    pub(in crate::runtime) request: Request,
    pub(in crate::runtime) queued: bool,
}

pub(in crate::runtime) struct ThinkingRequest {
    pub(in crate::runtime) command_id: String,
    pub(in crate::runtime) session: Option<sage_acp_protocol::intent::ExternalId>,
}

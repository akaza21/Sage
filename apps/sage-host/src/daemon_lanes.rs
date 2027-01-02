//! Byte-bounded outbound wire lanes and pre-queue frame encoding (`#1411`, `#1418`).

use sage_host_protocol::codec::{CodecError, encode_frame};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{RpcLane, WireFrame, too_large_to_send};
use sage_host_protocol::rpc::HostRpcError;

use crate::byte_queue::{ByteBoundedReceiver, ByteBoundedSender, byte_bounded_channel};

pub(crate) const CONTROL_CHANNEL_CAP: usize = 64;
pub(crate) const REPLY_CHANNEL_CAP: usize = 64;
pub(crate) const RPC_DATA_CHANNEL_CAP: usize = 128;
pub(crate) const TERM_DATA_CHANNEL_CAP: usize = 128;
pub(crate) const TUNNEL_DATA_CHANNEL_CAP: usize = 128;

pub const CONTROL_MAX_QUEUED_BYTES: usize = 2 * 1024 * 1024;
pub const REPLY_MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;
pub const DATA_MAX_QUEUED_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const RPC_DATA_MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const TERM_DATA_MAX_QUEUED_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const TUNNEL_DATA_MAX_QUEUED_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct OutboundLanes {
    pub(crate) control: ByteBoundedSender<String>,
    pub(crate) reply: ByteBoundedSender<String>,
    pub(crate) rpc_data: ByteBoundedSender<String>,
    pub(crate) term_data: ByteBoundedSender<String>,
    pub(crate) tunnel_data: ByteBoundedSender<String>,
}

impl OutboundLanes {
    pub(crate) fn for_rpc_lane(&self, lane: RpcLane) -> &ByteBoundedSender<String> {
        match lane {
            RpcLane::Control => &self.control,
            RpcLane::Reply => &self.reply,
            RpcLane::Data => &self.rpc_data,
        }
    }

    pub(crate) fn for_reject_lane(&self, lane: RpcLane) -> &ByteBoundedSender<String> {
        match lane {
            RpcLane::Control => &self.control,
            RpcLane::Reply | RpcLane::Data => &self.reply,
        }
    }
}

pub(crate) struct OutboundReceivers {
    pub(crate) control: ByteBoundedReceiver<String>,
    pub(crate) reply: ByteBoundedReceiver<String>,
    pub(crate) rpc_data: ByteBoundedReceiver<String>,
    pub(crate) term_data: ByteBoundedReceiver<String>,
    pub(crate) tunnel_data: ByteBoundedReceiver<String>,
}

pub(crate) fn outbound_lanes() -> (OutboundLanes, OutboundReceivers) {
    let (control_tx, control_rx) =
        byte_bounded_channel(CONTROL_CHANNEL_CAP, CONTROL_MAX_QUEUED_BYTES);
    let (reply_tx, reply_rx) = byte_bounded_channel(REPLY_CHANNEL_CAP, REPLY_MAX_QUEUED_BYTES);
    let (rpc_data_tx, rpc_data_rx) =
        byte_bounded_channel(RPC_DATA_CHANNEL_CAP, RPC_DATA_MAX_QUEUED_BYTES);
    let (term_data_tx, term_data_rx) =
        byte_bounded_channel(TERM_DATA_CHANNEL_CAP, TERM_DATA_MAX_QUEUED_BYTES);
    let (tunnel_data_tx, tunnel_data_rx) =
        byte_bounded_channel(TUNNEL_DATA_CHANNEL_CAP, TUNNEL_DATA_MAX_QUEUED_BYTES);
    (
        OutboundLanes {
            control: control_tx,
            reply: reply_tx,
            rpc_data: rpc_data_tx,
            term_data: term_data_tx,
            tunnel_data: tunnel_data_tx,
        },
        OutboundReceivers {
            control: control_rx,
            reply: reply_rx,
            rpc_data: rpc_data_rx,
            term_data: term_data_rx,
            tunnel_data: tunnel_data_rx,
        },
    )
}

pub(crate) fn encode_outbound_frame(frame: WireFrame) -> Option<String> {
    match encode_frame(&frame) {
        Ok(json) => Some(json),
        Err(CodecError::FrameTooLarge { len, max_bytes }) => {
            tracing::warn!(
                len,
                max_bytes,
                kind = frame.kind_name(),
                "dropping oversized outbound wire frame"
            );
            let fallback = match frame {
                WireFrame::RpcResponse { req_id, .. } => Some(WireFrame::rpc_response(
                    req_id,
                    Err(HostRpcError::InvalidRequest {
                        message: too_large_to_send(max_bytes),
                    }),
                )),
                WireFrame::Event {
                    event_log_id, seq, ..
                } => Some(WireFrame::Event {
                    event_log_id,
                    seq,
                    event: HostEvent::Resync,
                }),
                _ => None,
            };
            fallback.and_then(|f| encode_frame(&f).ok())
        }
        Err(_) => None,
    }
}

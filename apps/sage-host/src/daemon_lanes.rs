//! Byte-bounded outbound wire lanes and pre-queue frame encoding (`#1411`, `#1418`).

use sage_host_protocol::codec::{CodecError, encode_frame};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{RpcLane, WireFrame, too_large_to_send};
use sage_host_protocol::rpc::HostRpcError;
use sage_host_protocol::wire_turbo::{
    BIN_TAG_TERMINAL_DATA, encode_binary_stream_frame, is_compressible_frame,
};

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

pub(crate) enum OutboundFrame {
    Json { text: String, compressible: bool },
    Binary(Vec<u8>),
}

impl OutboundFrame {
    pub(crate) fn byte_len(&self) -> usize {
        match self {
            Self::Json { text, .. } => text.len(),
            Self::Binary(bytes) => bytes.len(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct OutboundLanes {
    pub(crate) control: ByteBoundedSender<OutboundFrame>,
    pub(crate) reply: ByteBoundedSender<OutboundFrame>,
    pub(crate) rpc_data: ByteBoundedSender<OutboundFrame>,
    pub(crate) term_data: ByteBoundedSender<OutboundFrame>,
    pub(crate) tunnel_data: ByteBoundedSender<OutboundFrame>,
    pub(crate) allow_binary_streams: bool,
}

impl OutboundLanes {
    pub(crate) fn for_rpc_lane(&self, lane: RpcLane) -> &ByteBoundedSender<OutboundFrame> {
        match lane {
            RpcLane::Control => &self.control,
            RpcLane::Reply => &self.reply,
            RpcLane::Data => &self.rpc_data,
        }
    }

    pub(crate) fn for_reject_lane(&self, lane: RpcLane) -> &ByteBoundedSender<OutboundFrame> {
        match lane {
            RpcLane::Control => &self.control,
            RpcLane::Reply | RpcLane::Data => &self.reply,
        }
    }
}

pub(crate) struct OutboundReceivers {
    pub(crate) control: ByteBoundedReceiver<OutboundFrame>,
    pub(crate) reply: ByteBoundedReceiver<OutboundFrame>,
    pub(crate) rpc_data: ByteBoundedReceiver<OutboundFrame>,
    pub(crate) term_data: ByteBoundedReceiver<OutboundFrame>,
    pub(crate) tunnel_data: ByteBoundedReceiver<OutboundFrame>,
}

pub(crate) fn outbound_lanes(allow_binary_streams: bool) -> (OutboundLanes, OutboundReceivers) {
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
            allow_binary_streams,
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

pub(crate) fn encode_outbound_frame(frame: WireFrame) -> Option<OutboundFrame> {
    let compressible = is_compressible_frame(&frame);
    match encode_frame(&frame) {
        Ok(text) => Some(OutboundFrame::Json { text, compressible }),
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
            fallback.and_then(|f| {
                let compressible = is_compressible_frame(&f);
                encode_frame(&f)
                    .ok()
                    .map(|text| OutboundFrame::Json { text, compressible })
            })
        }
        Err(_) => None,
    }
}

pub(crate) fn encode_stream_outbound_frame(
    tag: u8,
    id: u64,
    stream_seq: u64,
    chunk: Vec<u8>,
    allow_binary_streams: bool,
) -> Option<OutboundFrame> {
    if allow_binary_streams {
        return match encode_binary_stream_frame(tag, id, stream_seq, &chunk) {
            Ok(bytes) => Some(OutboundFrame::Binary(bytes)),
            Err(CodecError::FrameTooLarge { len, max_bytes }) => {
                tracing::warn!(
                    len,
                    max_bytes,
                    tag,
                    "dropping oversized binary stream frame"
                );
                None
            }
            Err(_) => None,
        };
    }
    let frame = match tag {
        BIN_TAG_TERMINAL_DATA => WireFrame::TerminalData {
            handle: id,
            stream_seq,
            chunk,
        },
        _ => WireFrame::TunnelData {
            tunnel_id: id,
            stream_seq,
            chunk,
        },
    };
    encode_outbound_frame(frame)
}

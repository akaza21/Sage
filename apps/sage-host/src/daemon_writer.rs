//! Priority + fair round-robin outbound writer loop for connected daemon clients (`#1411`, `#1414`, `#1418`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use sage_host_protocol::event::SequencedHostEvent;
use sage_host_protocol::frame::WireFrame;
use sage_host_protocol::wire_turbo::WireCodecConfig;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, mpsc::error::TryRecvError, watch};

use crate::byte_queue::QueuedItem;
use crate::daemon_lanes::{OutboundFrame, OutboundReceivers, encode_outbound_frame};
use crate::daemon_queue::ClientEventQueue;
use crate::daemon_wire::ClientWriter;

enum OutboundNext {
    Queued(QueuedItem<OutboundFrame>),
    Event(Box<SequencedHostEvent>),
}

fn pop_next_event(
    replay_pending: &mut VecDeque<SequencedHostEvent>,
    writer_queue: &Arc<Mutex<ClientEventQueue>>,
) -> Option<SequencedHostEvent> {
    if let Some(ev) = replay_pending.pop_front() {
        return Some(ev);
    }
    writer_queue
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .pop()
}

fn try_pop_fair(
    receivers: &mut OutboundReceivers,
    replay_pending: &mut VecDeque<SequencedHostEvent>,
    writer_queue: &Arc<Mutex<ClientEventQueue>>,
    rr_turn: &mut usize,
) -> Option<OutboundNext> {
    for offset in 0..4 {
        let slot = (*rr_turn + offset) % 4;
        let picked = match slot {
            0 => receivers.rpc_data.try_recv().ok().map(OutboundNext::Queued),
            1 => receivers
                .term_data
                .try_recv()
                .ok()
                .map(OutboundNext::Queued),
            2 => receivers
                .tunnel_data
                .try_recv()
                .ok()
                .map(OutboundNext::Queued),
            _ => pop_next_event(replay_pending, writer_queue)
                .map(|ev| OutboundNext::Event(Box::new(ev))),
        };
        if picked.is_some() {
            *rr_turn = (slot + 1) % 4;
            return picked;
        }
    }
    None
}

pub(crate) async fn run_client_writer<S>(
    mut writer: ClientWriter<S>,
    wire_cfg: WireCodecConfig,
    mut receivers: OutboundReceivers,
    mut replay_pending: VecDeque<SequencedHostEvent>,
    writer_queue: Arc<Mutex<ClientEventQueue>>,
    writer_notify: Arc<Notify>,
    writer_closed_tx: watch::Sender<bool>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut rr_turn = 0_usize;
    loop {
        let immediate = match receivers.control.try_recv() {
            Ok(item) => Some(OutboundNext::Queued(item)),
            Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => match receivers.reply.try_recv() {
                Ok(item) => Some(OutboundNext::Queued(item)),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => try_pop_fair(
                    &mut receivers,
                    &mut replay_pending,
                    &writer_queue,
                    &mut rr_turn,
                ),
            },
        };
        let next = if let Some(ready) = immediate {
            Some(ready)
        } else {
            tokio::select! {
                biased;
                res = receivers.control.recv() => match res {
                    Some(item) => Some(OutboundNext::Queued(item)),
                    None => break,
                },
                Some(item) = receivers.reply.recv() => Some(OutboundNext::Queued(item)),
                Some(item) = receivers.rpc_data.recv() => {
                    rr_turn = 1;
                    Some(OutboundNext::Queued(item))
                }
                Some(item) = receivers.term_data.recv() => {
                    rr_turn = 2;
                    Some(OutboundNext::Queued(item))
                }
                Some(item) = receivers.tunnel_data.recv() => {
                    rr_turn = 3;
                    Some(OutboundNext::Queued(item))
                }
                () = writer_notify.notified() => {
                    rr_turn = 0;
                    pop_next_event(&mut replay_pending, &writer_queue)
                        .map(|ev| OutboundNext::Event(Box::new(ev)))
                }
            }
        };
        let Some(outbound) = next else {
            continue;
        };
        match outbound {
            OutboundNext::Queued(item) => {
                let (frame, _byte_guard) = item.into_value_and_guard();
                if writer.write_outbound(frame, wire_cfg).await.is_err() {
                    break;
                }
            }
            OutboundNext::Event(seq_ev) => {
                let frame = WireFrame::Event {
                    event_log_id: seq_ev.event_log_id,
                    seq: seq_ev.seq,
                    event: seq_ev.event,
                };
                if let Some(frame) = encode_outbound_frame(frame)
                    && writer.write_outbound(frame, wire_cfg).await.is_err()
                {
                    break;
                }
            }
        }
    }
    let _ = writer_closed_tx.send(true);
}

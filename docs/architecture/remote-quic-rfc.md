# RFC: Direct QUIC Transport for Remote Sage Hosts

- **Status:** Deferred (design-only RFC; no `quinn` dependency or dead `RouteKind::DirectQuic` variant added)
- **Scope:** Evaluate QUIC/HTTP3 as a future transport alongside `TailscaleServeWss`, `TailscaleSsh`, and `DirectSsh`

## 1. Summary & Decision

Do **not** ship QUIC in `sage-host` or `sage-remote-transport` yet.

With WSS raw-DEFLATE compression (`frame_compression`), binary stream framing for `TerminalData`/`TunnelData` (`binary_stream_frames`), 0.5-RTT pushed chat streaming deltas (`chat_stream_delta`), optional Mosh-style remote terminal local echo, 48 KiB multipart framing, and 5-lane fair scheduling already active on `PROTOCOL_VERSION = 3`, the remaining practical gain of QUIC is narrow: avoiding TCP packet-loss head-of-line (HoL) blocking on lossy WAN/mobile links and enabling connection migration across network handoffs.

At the same time, QUIC introduces real deployment and footprint costs that outweigh that gain today:

1. **Tailscale Serve cannot proxy UDP/QUIC.** `tailscale serve --https=<port> http://127.0.0.1:<port>` terminates TLS and proxies TCP/HTTP/HTTPS/WSS only. It cannot forward UDP datagrams or HTTP/3. QUIC therefore cannot replace `TailscaleServeWss` for zero-config tailnet sharing.
2. **Double encryption & MTU shrinkage on Tailscale.** Running QUIC over a direct Tailscale WireGuard peer IP wraps TLS 1.3 + QUIC inside WireGuard UDP, paying double AEAD overhead and reducing effective path MTU (typically ~1280 B minus inner headers), risking fragmentation or PMTUD stalls without providing better security than Tailscale Serve WSS or SSH.
3. **Firewall/NAT traversal fallback is still mandatory.** Corporate, hotel, and restrictive NAT networks routinely drop or rate-limit UDP/443 or high UDP ports. Any direct QUIC route still requires a Happy Eyeballs race against WSS/SSH.
4. **Binary size and operational surface in `sage-host`.** Although `quinn` appears transitively in `Cargo.lock` via `gpui-pre-reqwest` for the desktop app, `sage-host` and `sage-remote-transport` do **not** link `quinn`, `quinn-proto`, or `quinn-udp`. Pulling them into `sage-host` adds ~600 KB–1 MB stripped to the SSH-bootstrapped remote daemon binary, plus UDP socket binding, self-signed certificate rotation/pinning, and QUIC Retry anti-amplification defenses.

Per `AGENTS.md`, we intentionally omit any dead `RouteKind::DirectQuic` enum variant or unused `quinn` edge until a concrete lossy-WAN workload justifies shipping the full vertical slice.

## 2. Existing Plug-In Seam (No Protocol Rewrite Needed)

The remote transport layer is already structured so a future QUIC transport plugs in cleanly without changing `RemoteHostSession`, RPC dispatch, or GPUI callers:

- **Transport abstraction (`crates/sage-remote-transport/src/session_wire.rs`):**
  - `TransportConnector::connect` and `TransportConnector::connect_better` return `WireTransportStream { reader: Box<dyn FrameReader>, writer: Box<dyn FrameWriter>, route: RouteKind, guard, sign_in }`.
  - `FrameReader` / `FrameWriter` operate strictly on `WireFrame` + `FramePartAssembler` + `WireCodecConfig`, so `session_driver.rs`, `session_handshake.rs`, `session_rpc.rs`, `session_terminals.rs`, and `session_tunnel.rs` stay transport-agnostic.
- **Route ordering & racing (`crates/sage-remote-transport/src/route_manager.rs`):**
  - `RouteSelector::order_routes` validates routes via `validate_remote_route` (enforcing strict non-loopback rejection) and orders by `RouteKind::priority_rank()` with last-working-route promotion.
  - `RouteSelector::race_connect` drives up to `MAX_PARALLEL_ROUTE_RACES` (4) concurrent `RouteDialer::dial_route` attempts, aborting losers on first authenticated `HostInstanceId` match and failing fast on `HostIdentityMismatch` or `AuthExpired`.

## 3. Target Design When Admitted (`RouteKind::DirectQuic`)

When real-world telemetry shows TCP HoL stalls on lossy WAN links or frequent Wi-Fi/cellular roaming:

1. **Route & Pairing Bootstrap:**
   - Add `RouteKind::DirectQuic { host: String, port: u16, spki_sha256: String }` validated strictly through `validate_remote_route` (refusing loopback/link-local targets unless explicitly permitted by test harness).
   - Exchange the host's pinned Ed25519/ECDSA SPKI digest (`spki_sha256`) over the existing authenticated HTTPS pairing or SSH bootstrap flow — never trust unauthenticated UDP certs on first use.
2. **Happy Eyeballs Dialing:**
   - Race `DirectQuic` via `RouteSelector::race_connect` with a 250 ms head-start before falling back to `TailscaleServeWss` / `TailscaleSsh` / `DirectSsh`, and reuse `TransportConnector::connect_better` for background upgrade when UDP becomes reachable.
3. **Native Multi-Stream Lane Mapping:**
   - Replace single-stream 48 KiB multipart interleaving with independent QUIC bidirectional streams mapped directly to existing logical lanes:
     - Stream 0: Control / `Hello` / `HelloAck` / heartbeats / events
     - Stream 1: High-priority interactive RPCs & `ChatStreamDelta`
     - Stream 2: Bulk data RPCs (uploads, workspace/git transfers)
     - Dedicated bidi streams per active terminal PTY handle and per loopback tunnel ID, eliminating cross-stream HoL blocking natively while preserving existing credit-based flow control.
4. **Hardening & Resource Bounds:**
   - Enable QUIC Retry tokens on the `sage-host` UDP listener to prevent unauthenticated UDP amplification.
   - Cap concurrent unauthenticated handshakes, idle timeouts, per-stream receive windows, and connection-level flow control to match `sage-host`'s existing bounded queue invariants.
   - Gate `sage-host` QUIC support behind a Cargo feature or slim `quinn-proto` config only after measuring stripped binary size impact on Linux/macOS/Windows targets.

## 4. Re-Evaluation Criteria

Reopen this RFC and implement `DirectQuic` when at least one of the following holds:
- P95 terminal keystroke or streaming delta jitter on >1% packet-loss links remains visibly degraded despite Tracks 1–4.
- Mobile/roaming clients require seamless IP migration without re-handshaking TCP/WSS sessions.
- Tailscale adds native UDP/HTTP3 proxy support to `tailscale serve`.

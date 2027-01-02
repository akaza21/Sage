//! The MCP servers of an agent, as its running chat reports them.

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Task,
    Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{IconName, h_flex, v_flex};
use sage_acp_core::{McpActions, McpAuth, McpConnection, McpInventory, McpServer, NativeRpcReply};
use sage_acp_protocol::{contract::RequiredText, session_control::SessionControl};

use super::rows::drawer_title;
use super::rows::muted_text;
use super::ui::{action_button, divider};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::words;

pub(super) struct McpServers {
    state: Entity<WorkbenchState>,
    harness_id: String,
    listed: McpInventory,
    note: Option<String>,
    asking: Option<Task<()>>,
    asked_at_rev: u64,
    _state_changed: Subscription,
}

impl McpServers {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        harness_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let state_changed = cx.observe(&state, |this, _, cx| this.follow_changes(cx));
        let mut servers = Self {
            state,
            harness_id,
            listed: McpInventory::default(),
            note: None,
            asking: None,
            asked_at_rev: 0,
            _state_changed: state_changed,
        };
        servers.ask(SessionControl::ReadMcpServers, cx);
        servers
    }

    fn follow_changes(&mut self, cx: &mut Context<Self>) {
        if self.asking.is_none() && self.asked_at_rev != self.state.read(cx).mcp_servers_rev() {
            self.ask(SessionControl::ReadMcpServers, cx);
        }
    }

    fn ask(&mut self, control: SessionControl, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        self.asked_at_rev = state.mcp_servers_rev();
        let runtime = state.runtime.clone();
        let harness_id = self.harness_id.clone();
        let reconnects = matches!(control, SessionControl::ReconnectMcpServer { .. });
        let answer = cx.background_executor().spawn(async move {
            let answer = runtime
                .control_mcp_servers(&harness_id, control)
                .map_err(|err| err.public_message());
            if !reconnects {
                return (None, answer);
            }
            let listed = runtime
                .control_mcp_servers(&harness_id, SessionControl::ReadMcpServers)
                .map_err(|err| err.public_message());
            (answer.err(), listed)
        });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let (failed, answer) = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match answer {
                    Ok(NativeRpcReply::McpServers(listed)) => {
                        let servers = &listed.servers;
                        let none = || "This agent has no MCP servers.".into();
                        this.note = failed
                            .filter(|why| {
                                !servers.iter().any(|one| one.error.as_ref() == Some(why))
                            })
                            .or_else(|| servers.is_empty().then(none));
                        this.listed = listed;
                    }
                    Ok(NativeRpcReply::McpSignIn(url)) => {
                        this.note = Some("Finish signing in in your browser, then refresh.".into());
                        cx.open_url(url.as_str());
                    }
                    Ok(_) => {}
                    Err(problem) => this.note = Some(failed.unwrap_or(problem)),
                }
                this.follow_changes(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn row(&self, server: &McpServer, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let (status, color) = status(server, palette);
        let action = action(server, self.listed.actions);
        let detail = server.error.clone().unwrap_or_else(|| {
            let tools = match server.tools {
                1 => "1 tool".to_owned(),
                tools => format!("{tools} tools"),
            };
            match &server.origin {
                Some(origin) => format!("{tools} · {origin}"),
                None => tools,
            }
        });
        h_flex()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_px(12.0))
                    .child(
                        div()
                            .truncate()
                            .text_color(palette.text_primary)
                            .child(server.name.clone()),
                    )
                    .child(
                        div()
                            .line_clamp(3)
                            .text_color(palette.text_muted)
                            .child(detail),
                    ),
            )
            .child(words(12.0, color, status))
            .when_some(action, |row, (label, icon, control)| {
                row.child(action_button(
                    format!("mcp-{}", server.name),
                    label,
                    icon,
                    self.asking.is_some(),
                    palette,
                    cx.listener(move |this, _, _, cx| this.ask(control.clone(), cx)),
                ))
            })
            .into_any_element()
    }
}

fn needs_sign_in(server: &McpServer) -> bool {
    server.connection == McpConnection::SignInRequired || server.auth == McpAuth::SignedOut
}

fn status(server: &McpServer, palette: SagePalette) -> (&'static str, gpui::Hsla) {
    if needs_sign_in(server) {
        return ("Needs sign-in", palette.warning);
    }
    match server.connection {
        McpConnection::Connected => ("Connected", palette.success),
        McpConnection::Failed => ("Failed", palette.danger),
        McpConnection::Starting => ("Starting", palette.text_muted),
        McpConnection::NotStarted => ("Not started", palette.text_muted),
        McpConnection::Cancelled => ("Cancelled", palette.text_muted),
        McpConnection::Disabled => ("Off", palette.text_muted),
        McpConnection::Unknown | McpConnection::SignInRequired => ("Unknown", palette.text_muted),
    }
}

fn action(
    server: &McpServer,
    actions: McpActions,
) -> Option<(&'static str, IconName, SessionControl)> {
    let name = RequiredText::new("name", server.name.clone()).ok()?;
    if needs_sign_in(server) && actions.sign_in {
        let control = SessionControl::SignInMcpServer { name };
        return Some(("Sign in", IconName::ExternalLink, control));
    }
    let lost = matches!(
        server.connection,
        McpConnection::Failed | McpConnection::Cancelled | McpConnection::SignInRequired
    );
    (lost && actions.reconnect).then_some((
        "Reconnect",
        IconName::RefreshCw,
        SessionControl::ReconnectMcpServer { name },
    ))
}

impl Render for McpServers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let asking = self.asking.is_some();
        let rows = self.listed.servers.clone();
        let refresh = if asking {
            busy_button("mcp-refresh", "Checking…", palette)
        } else {
            action_button(
                "mcp-refresh",
                "Refresh",
                IconName::RefreshCw,
                asking,
                palette,
                cx.listener(|this, _, _, cx| this.ask(SessionControl::ReadMcpServers, cx)),
            )
        };
        v_flex()
            .gap(px(8.0))
            .child(divider(palette))
            .child(
                h_flex()
                    .justify_between()
                    .child(drawer_title("MCP Servers", palette))
                    .child(refresh),
            )
            .children(rows.iter().map(|server| self.row(server, palette, cx)))
            .when(self.listed.truncated, |col| {
                col.child(muted_text(
                    px(12.0),
                    "More servers than Sage can list.",
                    palette,
                ))
            })
            .when_some(self.note.clone(), |col, text| {
                col.child(muted_text(px(12.0), text, palette))
            })
    }
}

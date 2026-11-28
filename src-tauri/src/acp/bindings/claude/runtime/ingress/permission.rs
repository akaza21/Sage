use super::super::*;

impl ClaudeRuntime {
    pub(in crate::acp::bindings::claude::runtime) fn permission_request(
        &mut self,
        value: Value,
        request_digest: [u8; 32],
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let (request_id, translator_id, wire_id) = permission_identity(value.get("id"))?;
        let mut published = self.drained_deferred()?;
        if let Some(record) = self.denials.get(request_id.as_str()) {
            if record.state == DenialState::Written && record.reply == PermissionReply::Deny {
                let egress = vec![denial(&request_id, &record.wire_id, true, None)?];
                published.push(SharedEvent::IgnoredDuplicate);
                return AdapterBatch::new(published, egress)
                    .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown);
            }
            published.push(SharedEvent::IgnoredDuplicate);
            return AdapterBatch::new(published, Vec::new());
        }
        let user_input = self.next_user_input.take();
        let allow_once_option_id = permission_allow_option(&value, "allow_once")?;
        let always = permission_always_options(&value)?;
        let events = self
            .active
            .as_mut()
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?
            .translator
            .translate_permission_request_value(value)
            .map_err(map_translation)?;
        let active = self
            .active
            .as_ref()
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        let mut request_event = None;
        for event in events {
            if let AdapterEvent::Item {
                external_key,
                lifecycle,
                tool_state,
                payload,
            } = event
            {
                let mut payload = payload;
                if let (
                    sage_acp_protocol::intent::NormalizedPayload::PermissionRequest {
                        offered_option_kinds,
                        user_input: asked,
                        ..
                    },
                    Some(questions),
                ) = (&mut payload, &user_input)
                {
                    *asked = Some(questions.clone());
                    *offered_option_kinds = Some(
                        sage_acp_protocol::contract::BoundedVec::new(
                            "permissionOptionKinds",
                            vec![sage_acp_protocol::intent::PermissionOptionKind::RejectOnce],
                        )
                        .map_err(|_| AdapterRuntimeError::Frame)?,
                    );
                } else if let sage_acp_protocol::intent::NormalizedPayload::PermissionRequest {
                    offered_option_kinds,
                    always_allow_scopes,
                    accepts_deny_reason,
                    ..
                } = &mut payload
                {
                    *accepts_deny_reason = self.refusal_reason;
                    *offered_option_kinds = offered_kinds(
                        offered_option_kinds.take(),
                        allow_once_option_id.is_some(),
                        !always.is_empty(),
                    )?;
                    *always_allow_scopes = always_allow_scopes_of(&always);
                }
                if matches!(
                    payload,
                    sage_acp_protocol::intent::NormalizedPayload::PermissionRequest { .. }
                ) {
                    request_event = Some(SharedEvent::PermissionRequest {
                        turn_id: self.turn_identity(active)?,
                        item_id: self.item_identity(active, request_id.clone())?,
                        external_request_id: request_id.clone(),
                        payload,
                        request_payload_digest: request_digest,
                    });
                } else {
                    published.push(SharedEvent::Item {
                        id: self.item_identity(active, external_key)?,
                        lifecycle,
                        tool_state,
                        payload,
                    });
                }
            }
        }
        let request_event = request_event.ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        published.push(request_event);
        self.reserve_denial(
            request_id.as_str(),
            translator_id,
            wire_id,
            allow_once_option_id,
            always.into_iter().map(|(id, _)| id).collect(),
        )?;
        AdapterBatch::new(published, Vec::new())
    }

    /// The next permission request asks these questions instead of an
    /// approval; it must offer `answer` as its allow-once option, which the
    /// answers are sent back on.
    pub(crate) fn offer_user_input(
        &mut self,
        request: sage_acp_protocol::intent::user_input::UserInputRequest,
    ) {
        self.next_user_input = Some(Box::new(request));
    }

    pub(crate) fn withdraw_permission(
        &mut self,
        wire: &Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let (request_id, _, _) = permission_identity(Some(wire))?;
        let turn_open = self
            .active
            .as_ref()
            .is_some_and(|active| active.turn.is_some());
        let Some(record) = self
            .denials
            .get_mut(request_id.as_str())
            .filter(|record| turn_open && record.state == DenialState::Pending)
        else {
            return AdapterBatch::new(vec![SharedEvent::Absorbed], Vec::new());
        };
        let active = self.active.as_mut().ok_or(AdapterRuntimeError::Frame)?;
        let event = active
            .translator
            .permission_cancel_committed(&record.translator_id)
            .map_err(map_translation)?;
        record.reply = PermissionReply::Cancelled;
        record.state = DenialState::Written;
        if matches!(event, AdapterEvent::Item { .. }) {
            self.deferred.push(event);
        }
        let mut published = self.drained_deferred()?;
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
        published.push(SharedEvent::PermissionResolved {
            turn_id: self.turn_identity(active)?,
            external_request_id: request_id,
            state: sage_acp_protocol::lifecycle::ServerRequestState::Cancelled,
        });
        AdapterBatch::new(published, Vec::new())
    }

    fn drained_deferred(&mut self) -> Result<Vec<SharedEvent>, AdapterRuntimeError> {
        let deferred = std::mem::take(&mut self.deferred);
        let mut published = Vec::with_capacity(deferred.len().saturating_add(2));
        for event in deferred {
            let AdapterEvent::Item {
                external_key,
                lifecycle,
                tool_state,
                payload,
            } = event
            else {
                continue;
            };
            let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
            published.push(SharedEvent::Item {
                id: self.item_identity(active, external_key)?,
                lifecycle,
                tool_state,
                payload,
            });
        }
        Ok(published)
    }

    pub(in crate::acp::bindings::claude::runtime) fn reserve_denial(
        &mut self,
        request_id: &str,
        translator_id: String,
        wire_id: Value,
        allow_once_option_id: Option<String>,
        allow_always_option_ids: Vec<String>,
    ) -> Result<(), AdapterRuntimeError> {
        let limit = LIMITS.queues.server_requests_per_session as usize;
        if self.denials.len() >= limit {
            let oldest = self
                .denials
                .iter()
                .filter(|(_, record)| record.state == DenialState::Written)
                .min_by_key(|(_, record)| record.sequence)
                .map(|(id, _)| id.clone())
                .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
            self.denials.remove(&oldest);
        }
        let sequence = self
            .next_denial_sequence
            .checked_add(1)
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        self.denials.insert(
            request_id.to_owned(),
            DenialRecord {
                state: DenialState::Pending,
                sequence,
                translator_id,
                wire_id,
                allow_once_option_id,
                allow_always_option_ids,
                reply: PermissionReply::Deny,
            },
        );
        self.next_denial_sequence = sequence;
        Ok(())
    }
}

/// Only admitted permission options are offered; plan exits to auto or bypass are excluded.
fn offered_kinds(
    reported: Option<
        sage_acp_protocol::contract::BoundedVec<sage_acp_protocol::intent::PermissionOptionKind, 8>,
    >,
    allow_once: bool,
    allow_always: bool,
) -> Result<
    Option<
        sage_acp_protocol::contract::BoundedVec<sage_acp_protocol::intent::PermissionOptionKind, 8>,
    >,
    AdapterRuntimeError,
> {
    use sage_acp_protocol::intent::PermissionOptionKind::{AllowAlways, AllowOnce};
    let original = reported.as_ref().map(|kinds| kinds.as_slice().len());
    let mut kinds = reported.map_or_else(Vec::new, |kinds| kinds.as_slice().to_vec());
    kinds.retain(|kind| match kind {
        AllowAlways => allow_always,
        AllowOnce => allow_once,
        _ => true,
    });
    if allow_once && !kinds.contains(&AllowOnce) && kinds.len() < 8 {
        kinds.push(AllowOnce);
    }
    if original.is_none() && kinds.is_empty() {
        return Ok(None);
    }
    sage_acp_protocol::contract::BoundedVec::new("permissionOptionKinds", kinds)
        .map(Some)
        .map_err(|_| AdapterRuntimeError::Frame)
}

/// The harness's admitted allow-always options, as (option id, name), in its
/// order and at most `ALWAYS_ALLOW_SCOPES_MAX`. The first is the one
/// `permission_allow_option` admits; later ones must say `allow_always`.
fn permission_always_options(value: &Value) -> Result<Vec<(String, String)>, AdapterRuntimeError> {
    let Some(first) = permission_allow_option(value, "allow_always")? else {
        return Ok(Vec::new());
    };
    let params = value.get("params").ok_or(AdapterRuntimeError::Frame)?;
    let switches_mode = params
        .get("toolCall")
        .and_then(|tool| tool.get("kind"))
        .and_then(Value::as_str)
        == Some("switch_mode");
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .ok_or(AdapterRuntimeError::Frame)?;
    let mut always: Vec<(String, String)> = Vec::new();
    for option in options.iter().take(8) {
        let Some(id) = option.get("optionId").and_then(Value::as_str) else {
            continue;
        };
        let admitted = id == first
            || (option.get("kind").and_then(Value::as_str) == Some("allow_always")
                && !id.is_empty()
                && id.len() <= 64
                && crate::acp::bindings::claude::option_admitted(
                    id,
                    "allow_always",
                    switches_mode,
                ));
        if admitted
            && always.len() < sage_acp_protocol::intent::ALWAYS_ALLOW_SCOPES_MAX
            && !always.iter().any(|(seen, _)| seen == id)
        {
            let name = option
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            always.push((id.to_owned(), name.to_owned()));
        }
    }
    Ok(always)
}

/// The scope labels the card shows for the harness's allow-always options.
/// If any option lacks a name that fits, none is labelled and the card
/// offers the harness's default always-allow alone.
fn always_allow_scopes_of(
    always: &[(String, String)],
) -> sage_acp_protocol::contract::BoundedVec<
    sage_acp_protocol::intent::AlwaysAllowScope,
    { sage_acp_protocol::intent::ALWAYS_ALLOW_SCOPES_MAX },
> {
    use sage_acp_protocol::contract::SafeText;
    let scopes: Option<Vec<_>> = always
        .iter()
        .map(|(id, name)| {
            Some(sage_acp_protocol::intent::AlwaysAllowScope {
                id: SafeText::new("alwaysScopeId", id.as_str()).ok()?,
                label: SafeText::new("alwaysScopeLabel", name.trim())
                    .ok()
                    .filter(|label| !label.as_str().is_empty())?,
            })
        })
        .collect();
    scopes
        .and_then(|scopes| {
            sage_acp_protocol::contract::BoundedVec::new("alwaysAllowScopes", scopes).ok()
        })
        .unwrap_or_default()
}

pub(super) fn permission_allow_option(
    value: &Value,
    wanted: &str,
) -> Result<Option<String>, AdapterRuntimeError> {
    let params = value
        .get("params")
        .and_then(Value::as_object)
        .ok_or(AdapterRuntimeError::Frame)?;
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .ok_or(AdapterRuntimeError::Frame)?;
    let switches_mode = params
        .get("toolCall")
        .and_then(|tool| tool.get("kind"))
        .and_then(Value::as_str)
        == Some("switch_mode");
    Ok(options.iter().take(8).find_map(|option| {
        let option_id = option.get("optionId")?.as_str().map(str::to_owned)?;
        let kind = option
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        // Exclude unadmitted mode switches (including auto and bypass) and options that clear the
        // conversation.
        if option_id.is_empty()
            || option_id.len() > 64
            || !crate::acp::bindings::claude::option_admitted(&option_id, &kind, switches_mode)
        {
            return None;
        }
        if kind == wanted {
            return Some(option_id);
        }
        let name = option
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name.len() > 64 {
            return None;
        }
        (kind.is_empty()
            && match wanted {
                "allow_once" => {
                    matches!(name.to_ascii_lowercase().as_str(), "allow" | "allow once")
                }
                "allow_always" => name.eq_ignore_ascii_case("allow always"),
                _ => false,
            })
        .then_some(option_id)
    }))
}

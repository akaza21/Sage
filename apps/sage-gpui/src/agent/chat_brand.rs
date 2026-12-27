use std::collections::HashMap;

use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_domain::project::AgentRailChat;
use sage_ui_model::HarnessMark;

use crate::state::{WorkbenchState, resolve_harness_id_for_binding};

pub(crate) fn chat_brands(state: &WorkbenchState) -> HashMap<String, HarnessBrand> {
    let brand_for_harness = |hid: &str| {
        resolve_harness_id_for_binding(&state.harnesses, hid)
            .and_then(|resolved| state.harnesses.iter().find(|h| h.id == resolved))
            .and_then(|h| h.brand)
    };
    let mut chat_brands: HashMap<String, HarnessBrand> = state
        .chat_pages
        .iter()
        .filter_map(|(cid, loaded)| {
            let session = loaded.page.current_or_last_session()?;
            let bid = session.binding_id.as_str();
            Some((cid.clone(), brand_for_harness(bid)?))
        })
        .collect();
    for (cid, sel) in &state.chat_selections {
        if let Some(hid) = sel.harness_id.as_deref()
            && let Some(brand) = brand_for_harness(hid)
        {
            chat_brands.insert(cid.clone(), brand);
        }
    }
    chat_brands
}

/// Resolves a chat's true harness brand from loaded sessions or SQLite `last_binding_id`,
/// returning `None` (generic icon) when unknown — never inheriting the composer's selected harness.
pub(crate) fn resolve_chat_brand(
    chat: &AgentRailChat,
    chat_brands: &HashMap<String, HarnessBrand>,
    harnesses: &[HarnessDefinition],
) -> Option<HarnessBrand> {
    if let Some(brand) = chat_brands.get(&chat.id).copied() {
        return Some(brand);
    }
    binding_brand(chat.last_binding_id.as_deref()?, harnesses)
}

pub(crate) fn binding_brand(bid: &str, harnesses: &[HarnessDefinition]) -> Option<HarnessBrand> {
    let canonical = sage_acp_service::canonical_access_binding_key(bid);
    harnesses
        .iter()
        .find(|h| {
            h.binding_id
                .as_deref()
                .is_some_and(|hb| crate::runtime::same_binding(hb, bid))
                || h.id == bid
        })
        .and_then(|h| h.brand)
        .or_else(|| {
            let curated_id = sage_acp_core::known_harness_id_for_binding(canonical).unwrap_or(bid);
            sage_acp_core::known_harness_spec(curated_id).and_then(|spec| spec.brand)
        })
}

pub(crate) fn harness_of_binding<'a>(
    binding: &str,
    harnesses: &'a [HarnessDefinition],
) -> Option<&'a HarnessDefinition> {
    let id = resolve_harness_id_for_binding(harnesses, binding)?;
    harnesses.iter().find(|harness| harness.id == id)
}

pub(crate) fn binding_mark(binding: &str, harnesses: &[HarnessDefinition]) -> HarnessMark {
    let harness = harness_of_binding(binding, harnesses);
    let name = harness.map_or(binding, |harness| &harness.name);
    HarnessMark::from_harness(binding_brand(binding, harnesses), name, Some(binding))
}

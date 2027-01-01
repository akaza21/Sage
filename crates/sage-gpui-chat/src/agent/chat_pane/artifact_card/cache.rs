use std::collections::{HashMap, VecDeque};

use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ItemProjection};

use super::model::{
    ArtifactCardMeta, ArtifactCardModel, extract_artifact_card_model, is_artifact_card_item,
    is_hoisted_artifact_card_item,
};
use crate::agent::artifact_surface::hash_artifact_text;

pub const MAX_CACHED_CARD_MODELS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CardCallKey {
    input_len: usize,
    input_hash: u64,
    output_len: usize,
    output_hash: u64,
    tool_state: Option<ToolState>,
}

impl CardCallKey {
    fn from_item(item: &ItemProjection) -> Option<Self> {
        let ItemContent::ToolCall {
            input_summary,
            output_summary,
            ..
        } = &item.content
        else {
            return None;
        };
        let hash_opt = |text: Option<&str>| match text {
            Some(s) => (s.len(), hash_artifact_text(s)),
            None => (0, 0),
        };
        let (input_len, input_hash) = hash_opt(input_summary.as_ref().map(|s| s.as_str()));
        let (output_len, output_hash) = hash_opt(output_summary.as_ref().map(|s| s.as_str()));
        Some(Self {
            input_len,
            input_hash,
            output_len,
            output_hash,
            tool_state: item.tool_state,
        })
    }
}

#[derive(Default)]
pub struct ArtifactCardCache {
    entries: HashMap<String, (CardCallKey, Option<ArtifactCardModel>)>,
    order: VecDeque<String>,
}

impl ArtifactCardCache {
    pub fn get_or_extract(
        &mut self,
        item: &ItemProjection,
        catalog: &HashMap<String, ArtifactCardMeta>,
    ) -> Option<ArtifactCardModel> {
        if !is_artifact_card_item(item) {
            return None;
        }
        let key = CardCallKey::from_item(item)?;
        let id = item.id.as_str();
        if let Some((cached_key, cached_model)) = self.entries.get(id)
            && *cached_key == key
        {
            return cached_model.clone();
        }
        let model = extract_artifact_card_model(item, catalog);
        let id_owned = id.to_owned();
        if !self.entries.contains_key(&id_owned) {
            while self.order.len() >= MAX_CACHED_CARD_MODELS {
                if let Some(evicted) = self.order.pop_front() {
                    self.entries.remove(&evicted);
                }
            }
            self.order.push_back(id_owned.clone());
        }
        self.entries.insert(id_owned, (key, model.clone()));
        model
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub(super) fn collect_turn_cards_with<'a>(
    items: &[&'a ItemProjection],
    mut extract: impl FnMut(&ItemProjection) -> Option<ArtifactCardModel>,
) -> Vec<(&'a ItemProjection, ArtifactCardModel)> {
    let mut cards: Vec<(&'a ItemProjection, ArtifactCardModel)> = Vec::new();
    for &item in items {
        if !is_hoisted_artifact_card_item(item) {
            continue;
        }
        let Some(model) = extract(item) else {
            continue;
        };
        let id = model.artifact_id.as_ref();
        let known = cards
            .iter_mut()
            .find(|(_, card)| card.artifact_id.as_ref() == id);
        match known.filter(|_| id.is_some()) {
            Some(card) => *card = (item, model),
            None => cards.push((item, model)),
        }
    }
    cards
}

pub fn collect_turn_artifact_cards_cached<'a>(
    items: &[&'a ItemProjection],
    catalog: &HashMap<String, ArtifactCardMeta>,
    cache: &mut ArtifactCardCache,
) -> Vec<(&'a ItemProjection, ArtifactCardModel)> {
    collect_turn_cards_with(items, |item| cache.get_or_extract(item, catalog))
}

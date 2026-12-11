use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::BrowserFailure;

use super::{CdpPort, CdpTransport};

const WORLD_NAME: &str = "sage-agent";
const TARGET_INFO_BYTES: usize = 3 * 1_048_576;
const FRAME_TREE_BYTES: usize = 16 * 1_048_576;
const MAX_CHILD_FRAMES: usize = 16;

#[derive(Clone, Default)]
pub(crate) struct AgentWorld(Arc<Mutex<WorldCache>>);

#[derive(Default)]
struct WorldCache {
    frame_id: Option<String>,
    target_info_refused: bool,
    reread_navigation: Option<u64>,
    context: Option<(u64, u64)>,
}

pub(crate) fn left(deadline: Instant) -> Result<Duration, BrowserFailure> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(BrowserFailure::Unavailable);
    }
    Ok(left)
}

impl<T: CdpTransport> CdpPort<T> {
    pub(crate) fn in_agent_world<R>(
        &self,
        navigation: Option<u64>,
        read_only: bool,
        deadline: Instant,
        script: impl Fn(u64, Duration) -> Result<R, BrowserFailure>,
    ) -> Result<R, BrowserFailure> {
        let read_only = read_only || navigation.is_none();
        let cached = self.cache()?.context;
        if navigation.is_none()
            && let Some((_, context)) = cached
            && self.context_alive(context, true, deadline)?
        {
            return Err(BrowserFailure::StaleHandle);
        }
        if let Some((cached_navigation, context)) = cached
            && navigation == Some(cached_navigation)
        {
            match script(context, left(deadline)?) {
                Err(BrowserFailure::Unavailable) => {
                    if self.context_alive(context, read_only, deadline)? {
                        return Err(BrowserFailure::Unavailable);
                    }
                }
                result => return result,
            }
        }
        let context = self.make_agent_world(navigation, read_only, deadline)?;
        script(context, left(deadline)?)
    }

    pub(crate) fn evaluate_in_agent_world(
        &self,
        navigation: Option<u64>,
        expression: &str,
        max_result_bytes: usize,
        deadline: Instant,
    ) -> Result<Value, BrowserFailure> {
        let response = self.in_agent_world(navigation, true, deadline, |context, left| {
            let params =
                json!({"expression": expression, "contextId": context, "returnByValue": true});
            self.send(
                true,
                "Runtime.evaluate",
                &params.to_string(),
                max_result_bytes,
                left,
            )
        })?;
        let response: Value =
            serde_json::from_str(&response).map_err(|_| BrowserFailure::Unavailable)?;
        if response.get("exceptionDetails").is_some() {
            return Err(BrowserFailure::Unavailable);
        }
        Ok(response["result"]["value"].clone())
    }

    fn cache(&self) -> Result<std::sync::MutexGuard<'_, WorldCache>, BrowserFailure> {
        self.world.0.lock().map_err(|_| BrowserFailure::Unavailable)
    }

    fn send(
        &self,
        read_only: bool,
        method: &str,
        params: &str,
        max_result_bytes: usize,
        timeout: Duration,
    ) -> Result<String, BrowserFailure> {
        if read_only {
            self.transport
                .observe(method, params, max_result_bytes, timeout)
        } else {
            self.call(method, params, max_result_bytes, timeout)
        }
    }

    fn context_alive(
        &self,
        context: u64,
        read_only: bool,
        deadline: Instant,
    ) -> Result<bool, BrowserFailure> {
        let params = json!({"expression": "0", "contextId": context});
        match self.send(
            read_only,
            "Runtime.evaluate",
            &params.to_string(),
            4096,
            left(deadline)?,
        ) {
            Ok(_) => Ok(true),
            Err(BrowserFailure::Unavailable) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn main_frame_id(
        &self,
        read_only: bool,
        deadline: Instant,
    ) -> Result<(String, bool), BrowserFailure> {
        if let Some(frame_id) = self.cache()?.frame_id.clone() {
            return Ok((frame_id, true));
        }
        let frame_id = self.read_frame_id(read_only, deadline)?;
        self.cache()?.frame_id = Some(frame_id.clone());
        Ok((frame_id, false))
    }

    fn read_frame_id(&self, read_only: bool, deadline: Instant) -> Result<String, BrowserFailure> {
        if !self.cache()?.target_info_refused {
            match self.send(
                read_only,
                "Target.getTargetInfo",
                "{}",
                TARGET_INFO_BYTES,
                left(deadline)?,
            ) {
                Ok(info) => {
                    return parse::<TargetInfoResult>(&info).map(|info| info.target_info.target_id);
                }
                Err(BrowserFailure::Unavailable) => self.cache()?.target_info_refused = true,
                Err(error) => return Err(error),
            }
        }
        let tree = self.send(
            read_only,
            "Page.getFrameTree",
            "{}",
            FRAME_TREE_BYTES,
            left(deadline)?,
        )?;
        parse::<FrameTreeResult>(&tree).map(|tree| tree.frame_tree.frame.id)
    }

    pub(crate) fn child_frame_ids(&self, deadline: Instant) -> Result<Vec<String>, BrowserFailure> {
        let tree = self.send(
            true,
            "Page.getFrameTree",
            "{}",
            FRAME_TREE_BYTES,
            left(deadline)?,
        )?;
        let tree = parse::<FrameTreeResult>(&tree)?;
        let mut ids = Vec::new();
        collect_child_frame_ids(&tree.frame_tree.child_frames, &mut ids);
        Ok(ids)
    }

    pub(crate) fn create_isolated_world_for_frame(
        &self,
        frame_id: &str,
        deadline: Instant,
    ) -> Result<u64, BrowserFailure> {
        self.create_world(frame_id, true, deadline)
    }

    fn create_world(
        &self,
        frame_id: &str,
        read_only: bool,
        deadline: Instant,
    ) -> Result<u64, BrowserFailure> {
        let params = json!({"frameId": frame_id, "worldName": WORLD_NAME});
        let created = self.send(
            read_only,
            "Page.createIsolatedWorld",
            &params.to_string(),
            4096,
            left(deadline)?,
        )?;
        parse::<CreatedWorld>(&created).map(|created| created.execution_context_id)
    }

    fn make_agent_world(
        &self,
        navigation: Option<u64>,
        read_only: bool,
        deadline: Instant,
    ) -> Result<u64, BrowserFailure> {
        let (frame_id, cached) = self.main_frame_id(read_only, deadline)?;
        let context = match self.create_world(&frame_id, read_only, deadline) {
            Err(BrowserFailure::Unavailable)
                if cached && navigation.is_some() && self.claim_reread(navigation)? =>
            {
                let (frame_id, _) = self.main_frame_id(read_only, deadline)?;
                self.create_world(&frame_id, read_only, deadline)?
            }
            result => result?,
        };
        if let Some(navigation) = navigation {
            if self.stamp()?.navigation_id != navigation {
                return Err(BrowserFailure::StaleHandle);
            }
            self.cache()?.context = Some((navigation, context));
        }
        Ok(context)
    }

    fn claim_reread(&self, navigation: Option<u64>) -> Result<bool, BrowserFailure> {
        let mut cache = self.cache()?;
        if cache.reread_navigation == navigation {
            return Ok(false);
        }
        cache.reread_navigation = navigation;
        cache.frame_id = None;
        Ok(true)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetInfoResult {
    target_info: TargetInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetInfo {
    target_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FrameTreeResult {
    frame_tree: FrameTree,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FrameTree {
    frame: Frame,
    #[serde(default)]
    child_frames: Vec<FrameTree>,
}

fn collect_child_frame_ids(children: &[FrameTree], out: &mut Vec<String>) {
    for child in children {
        if out.len() >= MAX_CHILD_FRAMES {
            return;
        }
        if !child.frame.id.is_empty() {
            out.push(child.frame.id.clone());
        }
        collect_child_frame_ids(&child.child_frames, out);
    }
}

#[derive(Deserialize)]
struct Frame {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreatedWorld {
    execution_context_id: u64,
}

fn parse<R: serde::de::DeserializeOwned>(result: &str) -> Result<R, BrowserFailure> {
    serde_json::from_str(result).map_err(|_| BrowserFailure::Unavailable)
}

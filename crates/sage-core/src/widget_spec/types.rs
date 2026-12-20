//! Strict pure-Rust declarative AST for Tier 1 native GPUI widget artifacts (`kind: "widget"`).
//!
//! All types use `#[serde(deny_unknown_fields)]` and fail closed via
//! [`parse_and_validate_widget`] so untrusted JSON cannot exceed resource caps,
//! smuggle `file://`/UNC paths, or execute scripts.

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_WIDGET_JSON_BYTES: usize = 128 * 1024;
pub const MAX_WIDGET_DEPTH: usize = 6;
pub const MAX_WIDGET_NODES: usize = 128;
pub const MAX_CHART_SERIES: usize = 8;
pub const MAX_CHART_POINTS: usize = 200;
pub const MAX_TABLE_ROWS: usize = 200;
pub const MAX_TABLE_COLS: usize = 16;
pub const MAX_CHECKLIST_ITEMS: usize = 64;
pub const MAX_TABS: usize = 12;
pub const MAX_ACTION_PROMPT_CHARS: usize = 1_000;
pub const MAX_ACTION_LABEL_CHARS: usize = 80;
pub const MAX_SHORT_TEXT_CHARS: usize = 200;
pub const MAX_BODY_TEXT_CHARS: usize = 2_000;
pub const MIN_CHART_HEIGHT_PX: u16 = 120;
pub const MAX_CHART_HEIGHT_PX: u16 = 480;
pub const DEFAULT_CHART_HEIGHT_PX: u16 = 220;

/// Minimal valid `kind: "widget"` JSON example verified by contract tests.
pub const WIDGET_JSON_EXAMPLE: &str = r#"{"title":"Build","root":{"type":"stack","children":[{"type":"kpi","label":"Pass","value":"99%","tone":"positive"},{"type":"chart","chart_type":"bar","series":[{"name":"ms","data":[{"label":"Core","value":12},{"label":"UI","value":18}]}]}]}}"#;

/// Compact canonical grammar for `kind: "widget"` shared across all harness tool schemas.
pub const WIDGET_SCHEMA_SUMMARY: &str = r#"For kind='widget', pass strict JSON (<=128 KiB, deny_unknown_fields): {"title"?,"subtitle"?,"root":Node}. Nodes by "type": stack{direction?:"vertical"|"horizontal",gap?,children:[Node]}; grid{columns?:1..4,gap?,children:[Node]}; card{title?,subtitle?,children:[Node]}; tabs{default_tab?:0,tabs:[{id?,label,children:[Node]}]}; divider{}; kpi{label,value,delta?,tone?:"neutral"|"positive"|"negative"|"warning"|"accent"}; progress{label,value:0..1,tone?,detail?}; badge{label,tone?}; text{content,style?:"heading"|"body"|"muted"|"mono"}; table{columns:[str],rows:[[str]],sortable?,caption?}; chart{chart_type:"bar"|"line"|"area"|"pie",title?,height?:120..480,show_legend?,series:[{name,tone?,data:[{label,value:num}]}]} (pie<=1 series); checklist{title?,items:[{id,label,checked?,note?}]}; action_button{label,variant?:"primary"|"secondary"|"ghost",prompt}. Example: {"title":"Build","root":{"type":"stack","children":[{"type":"kpi","label":"Pass","value":"99%","tone":"positive"},{"type":"chart","chart_type":"bar","series":[{"name":"ms","data":[{"label":"Core","value":12},{"label":"UI","value":18}]}]}]}}"#;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WidgetSpecError {
    #[error("widget JSON exceeds {limit} bytes (got {actual} bytes)")]
    PayloadTooLarge { actual: usize, limit: usize },
    #[error("invalid widget JSON: {0}")]
    InvalidJson(String),
    #[error("widget tree depth exceeds maximum of {limit}")]
    DepthExceeded { limit: usize },
    #[error("widget total node count exceeds maximum of {limit}")]
    NodeLimitExceeded { limit: usize },
    #[error("widget validation error at {field}: {message}")]
    BoundsViolation {
        field: &'static str,
        message: String,
    },
    #[error("widget rejected unsafe content at {field}: {reason}")]
    UnsafeContent {
        field: &'static str,
        reason: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    pub root: WidgetNode,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackDirection {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetTone {
    #[default]
    Neutral,
    Positive,
    Negative,
    Warning,
    Accent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextStyle {
    Heading,
    #[default]
    Body,
    Muted,
    Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    Bar,
    Line,
    Area,
    Pie,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionVariant {
    Primary,
    #[default]
    Secondary,
    Ghost,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetTab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub label: String,
    pub children: Vec<WidgetNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartPoint {
    pub label: String,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartSeries {
    pub name: String,
    pub data: Vec<ChartPoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<WidgetTone>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChecklistItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

const fn default_grid_cols() -> u8 {
    2
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WidgetNode {
    Stack {
        #[serde(default)]
        direction: StackDirection,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<u8>,
        children: Vec<WidgetNode>,
    },
    Grid {
        #[serde(default = "default_grid_cols")]
        columns: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<u8>,
        children: Vec<WidgetNode>,
    },
    Card {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        children: Vec<WidgetNode>,
    },
    Tabs {
        tabs: Vec<WidgetTab>,
        #[serde(default)]
        default_tab: usize,
    },
    Divider,
    Kpi {
        label: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delta: Option<String>,
        #[serde(default)]
        tone: WidgetTone,
    },
    Progress {
        label: String,
        value: f32,
        #[serde(default)]
        tone: WidgetTone,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Badge {
        label: String,
        #[serde(default)]
        tone: WidgetTone,
    },
    Text {
        content: String,
        #[serde(default)]
        style: TextStyle,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sortable: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    Chart {
        chart_type: ChartKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u16>,
        series: Vec<ChartSeries>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        show_legend: Option<bool>,
    },
    Checklist {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        items: Vec<ChecklistItem>,
    },
    ActionButton {
        label: String,
        #[serde(default)]
        variant: ActionVariant,
        prompt: String,
    },
}

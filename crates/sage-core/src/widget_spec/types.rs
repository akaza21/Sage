//! Strict pure-Rust declarative AST for Tier 1 native GPUI widget artifacts (`kind: "widget"`).
//!
//! All types use `#[serde(deny_unknown_fields)]` and fail closed via
//! [`parse_and_validate_widget`] so untrusted JSON cannot exceed resource caps,
//! smuggle `file://`/UNC paths, or execute scripts.

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_WIDGET_JSON_BYTES: usize = 256 * 1024;
pub const MAX_WIDGET_DEPTH: usize = 6;
pub const MAX_WIDGET_NODES: usize = 128;
pub const MAX_CHART_SERIES: usize = 8;
pub const MAX_CHART_POINTS: usize = 200;
pub const MAX_TABLE_ROWS: usize = 2_000;
pub const MAX_TABLE_COLS: usize = 16;
pub const MAX_TABLE_FILTERS: usize = 8;
pub const MAX_CHECKLIST_ITEMS: usize = 64;
pub const MAX_TABS: usize = 12;
pub const MAX_CONTROL_OPTIONS: usize = 32;
pub const MAX_KPI_VALUES: usize = 128;
pub const MAX_BIND_KEY_CHARS: usize = 64;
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
pub const WIDGET_SCHEMA_SUMMARY: &str = r#"For kind='widget', pass strict JSON (<=256 KiB, deny_unknown_fields): {"title"?,"subtitle"?,"root":Node}. Nodes by "type": stack{direction?:"vertical"|"horizontal",gap?,children:[Node]}; grid{columns?:1..4,gap?,children:[Node]}; card{title?,subtitle?,children:[Node]}; tabs{default_tab?:0,tabs:[{id?,label,children:[Node]}]}; divider{}; kpi{label,value?,delta?,tone?:"neutral"|"positive"|"negative"|"warning"|"accent",compute?:{op:"sum"|"avg"|"count"|"min"|"max",values:[{value,group?,optional?}],filter_key?,toggle_key?,scale_key?,min_value_key?,prefix?,suffix?,decimals?,compact?}}; progress{label,value:0..1,tone?,detail?}; badge{label,tone?}; text{content,style?:"heading"|"body"|"muted"|"mono"}; select{bind_key,label?,options:[str],default?}; slider{bind_key,label,min,max,step?,default?,unit?}; toggle{bind_key,label,default?}; search{bind_key,placeholder?}; table{columns:[str],rows:[[str]] (<=2000),sortable?,caption?,filter_by?:[{column,bind_key,mode?:"equals"|"contains"|"min"|"max"|"bool_true"}],search_key?}; chart{chart_type:"bar"|"line"|"area"|"pie"|"radar"|"candlestick"|"sankey",bar_mode?:"grouped"|"stacked",inner_radius?:0..0.85,center_label?,title?,height?:120..480,show_legend?,filter_key?,toggle_series_key?,scale_key?,min_value_key?,series:[{name,tone?,group?,optional?,data:[{label,value?,open?,high?,low?,close?,target?,group?,optional?,tone?}]}]} (pie/candlestick/sankey<=1 series; sankey uses label->target with value>0; candlestick uses open/high/low/close); checklist{title?,items:[{id,label,checked?,note?}]}; action_button{label,variant?:"primary"|"secondary"|"ghost",prompt}. Example: {"title":"Build","root":{"type":"stack","children":[{"type":"kpi","label":"Pass","value":"99%","tone":"positive"},{"type":"chart","chart_type":"bar","series":[{"name":"ms","data":[{"label":"Core","value":12},{"label":"UI","value":18}]}]}]}}"#;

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
    Radar,
    Candlestick,
    Sankey,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarMode {
    #[default]
    Grouped,
    Stacked,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionVariant {
    Primary,
    #[default]
    Secondary,
    Ghost,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterMode {
    #[default]
    Equals,
    Contains,
    Min,
    Max,
    BoolTrue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KpiAggregate {
    Sum,
    Avg,
    Count,
    Min,
    Max,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KpiDatum {
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KpiCompute {
    pub op: KpiAggregate,
    pub values: Vec<KpiDatum>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_value_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableFilterBinding {
    pub column: String,
    pub bind_key: String,
    #[serde(default)]
    pub mode: FilterMode,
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
    #[serde(default)]
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<WidgetTone>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartSeries {
    pub name: String,
    pub data: Vec<ChartPoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<WidgetTone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional: Option<bool>,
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
        #[serde(default)]
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delta: Option<String>,
        #[serde(default)]
        tone: WidgetTone,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compute: Option<KpiCompute>,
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
    Select {
        bind_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    Slider {
        bind_key: String,
        label: String,
        min: f64,
        max: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    Toggle {
        bind_key: String,
        label: String,
        #[serde(default)]
        default: bool,
    },
    Search {
        bind_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sortable: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        filter_by: Vec<TableFilterBinding>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        search_key: Option<String>,
    },
    Chart {
        chart_type: ChartKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bar_mode: Option<BarMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inner_radius: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u16>,
        series: Vec<ChartSeries>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        show_legend: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        toggle_series_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_value_key: Option<String>,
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

//! ComfyUI workflows a person brings (KT-2729): the graph as ComfyUI runs it, what a
//! launch fills in, and what it makes.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::MediaModality;

/// What names a saved workflow where a model is expected: `workflow:<id>`.
pub const GRAPH_MODEL_PREFIX: &str = "workflow:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GraphInputKind {
    Text,
    /// A picture of the discussion, given by its id.
    Image,
    Integer,
    Number,
    Boolean,
    Choice,
    /// Drawn when none is given, and kept so that the run can be made again.
    Seed,
}

impl GraphInputKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Choice => "choice",
            Self::Seed => "seed",
        }
    }
}

/// One field of one node that an input fills.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct GraphTarget {
    pub node: String,
    /// The key as the graph writes it, dots included.
    pub field: String,
    /// Added to a seed: several samplers of one graph keep the gap between theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub offset: Option<u32>,
    /// This node's own limits: a number outside is brought back to the nearest one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct GraphInput {
    /// What a launch calls it: a-z, 0-9 and _.
    pub name: String,
    /// What a person reads.
    #[serde(default)]
    pub label: String,
    pub kind: GraphInputKind,
    /// Absent: the launch must give it (a seed is drawn).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "string | number | boolean")]
    pub default: Option<serde_json::Value>,
    /// A number outside is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub choices: Vec<String>,
    pub targets: Vec<GraphTarget>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct GraphOutput {
    pub name: String,
    /// The node that saves the file.
    pub node: String,
    pub kind: MediaModality,
    /// Made when the launch names no output.
    #[serde(default)]
    pub default: bool,
}

/// Everything that decides what runs. A person approves it whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct GraphDefinition {
    /// Its own ComfyUI. Absent: the one of the settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub endpoint: Option<String>,
    #[ts(type = "Record<string, unknown>")]
    pub graph: serde_json::Value,
    #[serde(default)]
    pub inputs: Vec<GraphInput>,
    pub outputs: Vec<GraphOutput>,
    /// How long it may work, the wait in ComfyUI's queue not counted.
    pub timeout_secs: u32,
}

/// One version of a saved workflow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct SavedGraph {
    pub name: String,
    /// What it makes and when to use it.
    #[serde(default)]
    pub description: String,
    /// What it needs that no check sees: a module, a memory size, a machine.
    #[serde(default)]
    pub needs: String,
    pub definition: GraphDefinition,
}

/// What a server lacks to run a graph. No field: the node itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GraphMissing {
    pub node: String,
    pub class_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub value: Option<String>,
}

/// What a job of a saved workflow runs with, fixed when it is accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GraphRun {
    /// The approved version: another one approved meanwhile does not run in its place.
    pub digest: String,
    /// Where it runs, for as long as it runs.
    pub address: String,
    pub timeout_secs: u32,
    #[ts(type = "Record<string, string | number | boolean>")]
    pub inputs: std::collections::BTreeMap<String, serde_json::Value>,
    /// In the declared order.
    pub outputs: Vec<GraphOutput>,
}

/// The last success of the version that runs, where it runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct GraphSuccess {
    pub at: String,
    /// How long the source worked. Absent: it did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub took_ms: Option<u64>,
}

/// One file a job made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaJobOutput {
    pub name: String,
    pub kind: MediaModality,
    pub context_file_id: String,
}

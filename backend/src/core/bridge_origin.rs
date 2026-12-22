//! What a bridge token's launch is to the trust levels. Apart from
//! `core::bridge_token`, which never reads a trust level.
use crate::core::bridge_token::BridgeCaller;
use crate::db::trust::TrustOrigin;

impl BridgeCaller {
    /// The launch behind this token, as a trust level is looked up for it.
    pub fn trust_origin(&self) -> TrustOrigin {
        TrustOrigin {
            discussion_ids: self.own_discussions.clone(),
            workflow_run_id: self.own_run.clone(),
            workflow_id: None,
            project_id: self.project.clone(),
        }
    }
}

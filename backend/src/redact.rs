//! The redaction of secrets, below every layer of the Kronn backend: a crate of
//! its own that needs no other Kronn crate in production. The model crate
//! re-exports these modules at the same paths (docs/architecture/backend-crates.md).
#![cfg_attr(
    all(test, not(feature = "full-tests")),
    allow(dead_code, unused_imports)
)]

pub mod core {
    pub mod baseline;
    pub mod export_keep;
    pub mod export_literals;
    pub mod export_secrets;
    pub mod redact;
    pub(crate) mod script_code;
}

/// The models the tests build their inputs from, read from the layer above
/// (a dev-dependency); the library names none of them.
#[cfg(test)]
pub(crate) use kronn_models::models;

#[cfg(test)]
mod test_resources {
    use crate::core::export_secrets::{kind, Resource};
    use crate::models::{QuickApi, QuickExec, QuickPrompt, Workflow};

    macro_rules! resource {
        ($ty:ty, $kind:ty) => {
            impl Resource<$kind> for $ty {
                fn id(&self) -> &str {
                    &self.id
                }
                fn name(&self) -> &str {
                    &self.name
                }
            }
        };
    }
    resource!(Workflow, kind::Workflow);
    resource!(QuickPrompt, kind::QuickPrompt);
    resource!(QuickApi, kind::QuickApi);
    resource!(QuickExec, kind::QuickExec);
}

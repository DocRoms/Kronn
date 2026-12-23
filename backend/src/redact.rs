//! The redaction of secrets, below every layer of the Kronn backend: a crate of
//! its own that uses nothing else of Kronn, so that kronn-l0 stays under the
//! size limit. Modules keep their `crate::core::<name>` paths, and kronn-l0
//! re-exports them (docs/architecture/backend-crates.md).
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
}

/// The models the tests build their inputs from, read from the layer above
/// (a dev-dependency); the library names none of them.
#[cfg(test)]
pub(crate) use kronn_l0::models;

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

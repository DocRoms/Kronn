//! Dispatch tags shared by agent launch and process cleanup.
/// The dispatch job a process was started under.
pub const DISPATCH_ENV: &str = "KRONN_TASK_DISPATCH_ID";

/// KT-1324 — the tag of the agents an audit run starts, in [`DISPATCH_ENV`]
/// like a worker's: a run's agent can outlive the backend (an ACP-adapter agent
/// has no pid recorded on the run), and boot stops whatever still carries the
/// tag of a run before settling its steps.
///
/// The tag also names the instance (its data directory): a second backend on a
/// copy of this database — a bench, a lane — knows the same run ids, and must
/// not stop the agents of the instance that really runs them.
pub fn audit_run_tag(audit_run_id: &str) -> String {
    audit_run_tag_in(instance_id(), audit_run_id)
}

/// [`audit_run_tag`] of the instance `instance`.
pub fn audit_run_tag_in(instance: &str, audit_run_id: &str) -> String {
    format!("audit-run:{instance}:{audit_run_id}")
}

/// The tag agents carried before it named an instance. An agent started by the
/// previous version and still alive after the upgrade carries this one: it is
/// looked for too, so the upgrade does not let it write past a settlement.
pub fn legacy_audit_run_tag(audit_run_id: &str) -> String {
    format!("audit-run:{audit_run_id}")
}

/// A short, stable name for this backend's data directory. Fixed for the life
/// of the process, so the tag an agent is launched with is the one boot looks
/// for after a restart on the same directory.
pub fn instance_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| match crate::core::data_dir::config_dir() {
        Ok(dir) => instance_id_of(&dir.canonicalize().unwrap_or(dir)),
        // No directory to tell instances apart by: a tag nothing else shares.
        Err(_) => format!("pid{}", std::process::id()),
    })
}

fn instance_id_of(data_dir: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(data_dir.as_os_str().as_encoded_bytes());
    digest
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KT-1324 — a second backend on a copy of this database (a bench, a lane)
    /// knows the same run ids: the tag must tell the two instances apart, or its
    /// boot would stop the agents of the one that really runs them.
    #[test]
    fn the_audit_tag_names_the_instance_and_the_run() {
        let live = instance_id_of(std::path::Path::new("/srv/kronn/live"));
        let bench = instance_id_of(std::path::Path::new("/srv/kronn/bench-copy"));
        assert_ne!(live, bench, "two data directories are two instances");
        assert_eq!(
            live,
            instance_id_of(std::path::Path::new("/srv/kronn/live")),
            "the same directory keeps its name across restarts"
        );
        assert_ne!(
            audit_run_tag_in(&live, "run-1"),
            audit_run_tag_in(&bench, "run-1"),
            "the same run id, in two instances, is two tags"
        );
        assert_ne!(
            audit_run_tag_in(&live, "run-1"),
            audit_run_tag_in(&live, "run-2")
        );
        assert!(audit_run_tag("run-1").contains(instance_id()));
        assert!(audit_run_tag("run-1").ends_with(":run-1"));
    }
}

//! KT-2225 — which task executions an integration of THIS process is driving.
//!
//! An execution in `Integrating`, `Validating` or `Applying` is only progressing
//! while a task of this backend runs its integration saga. A saga whose future is
//! dropped (a request cancelled by its client, a panic) leaves the row in that
//! status with nothing behind it; before this registry only a restart noticed.
//!
//! Every integration driver holds an [`IntegrationDriver`] for the whole saga,
//! taken before its first transition into one of those statuses and released
//! when the future ends or is dropped. A row in one of them that no guard covers
//! is therefore stranded, and can be interrupted and resumed without a restart.
//!
//! Process-wide on purpose: the drivers only receive a `Database`, and a backend
//! drives only the executions of its own database (boot interrupts every
//! in-flight row a previous process left, KT-317).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

fn drivers() -> &'static Mutex<HashMap<String, usize>> {
    static DRIVERS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    DRIVERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One running integration of an execution, released on drop. Re-entrant: a
/// driver that calls another (an apply hold that rebuilds) holds two.
#[must_use = "the execution counts as driven only while the guard lives"]
pub struct IntegrationDriver {
    execution_id: String,
}

impl IntegrationDriver {
    pub fn execution_id(&self) -> &str {
        &self.execution_id
    }
}

/// Mark `execution_id` as driven by the caller until the guard drops.
pub fn drive(execution_id: &str) -> IntegrationDriver {
    *drivers()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(execution_id.to_string())
        .or_insert(0) += 1;
    IntegrationDriver {
        execution_id: execution_id.to_string(),
    }
}

/// Whether a task of this process is running the integration of `execution_id`.
pub fn is_driven(execution_id: &str) -> bool {
    drivers()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(execution_id)
}

impl Drop for IntegrationDriver {
    fn drop(&mut self) {
        let mut held = drivers().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = held.get_mut(&self.execution_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                held.remove(&self.execution_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_execution_is_driven_while_one_of_its_guards_lives() {
        let id = format!("kt-2225-{}", uuid::Uuid::new_v4());
        assert!(!is_driven(&id));
        let outer = drive(&id);
        let inner = drive(&id);
        assert_eq!(inner.execution_id(), id);
        drop(inner);
        assert!(is_driven(&id), "the outer driver still runs");
        drop(outer);
        assert!(!is_driven(&id));
    }

    #[tokio::test]
    async fn a_dropped_future_releases_its_guard() {
        let id = format!("kt-2225-{}", uuid::Uuid::new_v4());
        let driven = {
            let id = id.clone();
            async move {
                let _driver = drive(&id);
                std::future::pending::<()>().await;
            }
        };
        let polled = tokio::time::timeout(std::time::Duration::from_millis(20), driven).await;
        assert!(polled.is_err(), "the saga never ends on its own");
        assert!(!is_driven(&id), "the cancelled saga no longer drives it");
    }
}

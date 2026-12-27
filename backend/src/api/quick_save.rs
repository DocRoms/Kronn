//! Validation shared by the Quick Prompt, Quick Exec and API quick action editors and imports.
use crate::models::{ApiErrorCode, ApiResponse};

pub(super) struct Refusal {
    pub(super) code: ApiErrorCode,
    pub detail: String,
    max: Option<usize>,
}

impl Refusal {
    pub fn new(code: ApiErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            max: None,
        }
    }

    pub(crate) fn with_max(mut self, max: usize) -> Self {
        self.max = Some(max);
        self
    }

    pub fn response<T: serde::Serialize>(self) -> ApiResponse<T> {
        let response = ApiResponse::err_coded(self.code, self.detail);
        match self.max {
            Some(max) => response.with_error_params([("max".into(), max.to_string())].into()),
            None => response,
        }
    }
}

pub(super) fn validate_name(name: &str) -> Result<(), Refusal> {
    const MAX: usize = 200;
    if name.trim().is_empty() || name.chars().count() > MAX {
        return Err(Refusal::new(
            ApiErrorCode::QuickNameInvalid,
            format!("Name must be 1-{MAX} characters"),
        )
        .with_max(MAX));
    }
    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn quick_names_count_code_points_and_report_the_limit() {
        let name = "é漢😀a".repeat(50);
        assert!(validate_name(&name).is_ok());
        for invalid in ["", "  ", &format!("{name}!")] {
            let Err(error) = validate_name(invalid) else {
                panic!("accepted {invalid}")
            };
            let response = error.response::<()>();
            assert_eq!(response.error_code.as_deref(), Some("quick_name_invalid"));
            assert_eq!(response.error_params["max"], "200");
        }
    }
}

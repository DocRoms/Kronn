//! Save failures shared by the profile, directive and skill editors (KT-2377).
//! Keep the original detail for imports, version restores and older clients.
use crate::models::{ApiErrorCode, ApiResponse};

pub const MAX_DESCRIPTION_CHARS: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub enum InstructionSaveError {
    #[error("{0}")]
    Missing(String),
    #[error("Skill name is required")]
    NameRequired,
    #[error("Skill name must contain at least one alphanumeric character")]
    NameInvalid,
    #[error("Description must be at most {MAX_DESCRIPTION_CHARS} characters")]
    DescriptionTooLong,
    #[error("{0}")]
    Storage(String),
}

impl From<String> for InstructionSaveError {
    fn from(detail: String) -> Self {
        Self::Storage(detail)
    }
}

impl From<&str> for InstructionSaveError {
    fn from(detail: &str) -> Self {
        Self::Storage(detail.into())
    }
}

impl From<InstructionSaveError> for String {
    fn from(error: InstructionSaveError) -> Self {
        error.to_string()
    }
}

impl InstructionSaveError {
    pub fn response<T: serde::Serialize>(self) -> ApiResponse<T> {
        let code = match self {
            Self::Missing(_) => ApiErrorCode::InstructionMissing,
            Self::NameRequired => ApiErrorCode::InstructionSkillNameRequired,
            Self::NameInvalid => ApiErrorCode::InstructionSkillNameInvalid,
            Self::DescriptionTooLong => ApiErrorCode::InstructionSkillDescriptionTooLong,
            Self::Storage(_) => ApiErrorCode::InstructionSaveFailed,
        };
        let response = ApiResponse::err_coded(code, self.to_string());
        if matches!(self, Self::DescriptionTooLong) {
            response.with_error_params([("max".into(), MAX_DESCRIPTION_CHARS.to_string())].into())
        } else {
            response
        }
    }
}

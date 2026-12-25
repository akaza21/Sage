use crate::adapter::AdapterModel;
use sage_core::limits::LIMITS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticIngressError {
    Limit,
}

pub fn validate_models(values: &[AdapterModel]) -> Result<(), SemanticIngressError> {
    if values.len() > LIMITS.wire.models_or_config_entries as usize {
        return Err(SemanticIngressError::Limit);
    }
    let bytes = values.iter().try_fold(0_usize, |total, model| {
        total
            .checked_add(model.actual_bytes().ok_or(SemanticIngressError::Limit)?)
            .ok_or(SemanticIngressError::Limit)
    })?;
    if bytes > LIMITS.wire.models_or_config_bytes as usize {
        return Err(SemanticIngressError::Limit);
    }
    Ok(())
}

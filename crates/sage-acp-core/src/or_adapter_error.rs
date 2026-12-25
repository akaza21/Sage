use crate::AdapterRuntimeError;

pub trait OrAdapterError<T>: Sized {
    fn or_adapter_error(self, error: AdapterRuntimeError) -> Result<T, AdapterRuntimeError>;

    fn or_frame(self) -> Result<T, AdapterRuntimeError> {
        self.or_adapter_error(AdapterRuntimeError::Frame)
    }

    fn or_operation(self) -> Result<T, AdapterRuntimeError> {
        self.or_adapter_error(AdapterRuntimeError::Operation)
    }

    fn or_launch_unavailable(self) -> Result<T, AdapterRuntimeError> {
        self.or_adapter_error(AdapterRuntimeError::LaunchUnavailable)
    }

    fn or_teardown(self) -> Result<T, AdapterRuntimeError> {
        self.or_adapter_error(AdapterRuntimeError::MandatoryDenyTeardown)
    }

    fn or_egress_intent(self) -> Result<T, AdapterRuntimeError> {
        self.or_adapter_error(AdapterRuntimeError::EgressIntent)
    }

    fn or_later_permission_miss(self) -> Result<T, AdapterRuntimeError> {
        self.or_adapter_error(AdapterRuntimeError::LaterPermissionMiss)
    }

    fn or_batch_bytes(self) -> Result<T, AdapterRuntimeError> {
        self.or_adapter_error(AdapterRuntimeError::BatchBytes)
    }
}

impl<T, E> OrAdapterError<T> for Result<T, E> {
    fn or_adapter_error(self, error: AdapterRuntimeError) -> Result<T, AdapterRuntimeError> {
        self.map_err(|_| error)
    }
}

impl<T> OrAdapterError<T> for Option<T> {
    fn or_adapter_error(self, error: AdapterRuntimeError) -> Result<T, AdapterRuntimeError> {
        self.ok_or(error)
    }
}

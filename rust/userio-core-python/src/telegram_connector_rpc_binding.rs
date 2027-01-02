use pyo3::{
    exceptions::{PyBufferError, PyRuntimeError},
    prelude::*,
};
use userio_core::TelegramConnectorRpc;

#[pyclass]
pub(super) struct NativeTelegramConnectorRpc {
    state: TelegramConnectorRpc,
}
#[pymethods]
impl NativeTelegramConnectorRpc {
    fn begin_rpc(&mut self) -> PyResult<String> {
        self.state.begin_rpc().map_err(|why| {
            if why == "connector RPC queue exceeded" {
                PyBufferError::new_err(why)
            } else {
                PyRuntimeError::new_err(why)
            }
        })
    }
    fn accept_rpc(&mut self, key: &str) -> bool {
        self.state.accept_rpc(key)
    }
    fn end_rpc(&mut self, key: &str) {
        self.state.end_rpc(key);
    }
    fn begin_update(&mut self) -> Option<u64> {
        self.state.begin_update()
    }
    fn end_update(&mut self, token: u64) {
        self.state.end_update(token);
    }
}
#[pyfunction]
pub(super) fn telegram_connector_rpc() -> NativeTelegramConnectorRpc {
    NativeTelegramConnectorRpc {
        state: TelegramConnectorRpc::default(),
    }
}

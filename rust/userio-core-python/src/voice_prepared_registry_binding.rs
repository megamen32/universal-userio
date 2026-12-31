//! Private per-process prepared registry for the existing voice producers.
use pyo3::prelude::*;
use userio_core::{
    PreparedCallMetadata, PreparedCallRegistry, PreparedEntry, PreparedPeer, PreparedRoute,
};

type Peer = (String, String, String);
type Route = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    bool,
    String,
);
type Record = (f64, Peer, Route, Py<PyAny>);

#[pyclass]
pub(super) struct NativeVoicePreparedRegistry {
    state: PreparedCallRegistry<Py<PyAny>>,
}

fn invalid() -> PyErr {
    pyo3::exceptions::PyValueError::new_err("invalid prepared call registry binding")
}

fn metadata(created_at: f64, peer: Peer, route: Route) -> PreparedCallMetadata {
    PreparedCallMetadata {
        created_at,
        peer: PreparedPeer {
            account_ref: peer.0,
            peer_ref: peer.1,
            peer_label: peer.2,
        },
        route: PreparedRoute {
            session_id: route.0,
            session_harness: route.1,
            call_mode: route.2,
            voice_transport: route.3,
            voice_target: route.4,
            host_answered_incoming: route.5,
            matrix_inbound_transport: route.6,
            context_fingerprint: route.7,
        },
    }
}

fn output(py: Python<'_>, entry: &PreparedEntry<Py<PyAny>>) -> Record {
    let metadata = &entry.metadata;
    let peer = &metadata.peer;
    let route = &metadata.route;
    (
        metadata.created_at,
        (
            peer.account_ref.clone(),
            peer.peer_ref.clone(),
            peer.peer_label.clone(),
        ),
        (
            route.session_id.clone(),
            route.session_harness.clone(),
            route.call_mode.clone(),
            route.voice_transport.clone(),
            route.voice_target.clone(),
            route.host_answered_incoming,
            route.matrix_inbound_transport,
            route.context_fingerprint.clone(),
        ),
        entry.payload.clone_ref(py),
    )
}

#[pymethods]
impl NativeVoicePreparedRegistry {
    fn put(
        &mut self,
        call_id: String,
        created_at: f64,
        peer: Peer,
        route: Route,
        payload: Py<PyAny>,
    ) -> PyResult<()> {
        self.state
            .put(call_id, metadata(created_at, peer, route), payload)
            .map_err(|_| invalid())
    }

    fn get(&self, py: Python<'_>, call_id: &str) -> Option<Record> {
        self.state.get(call_id).map(|entry| output(py, entry))
    }

    fn pop(&mut self, py: Python<'_>, call_id: &str) -> Option<Record> {
        self.state.pop(call_id).map(|entry| output(py, &entry))
    }

    fn consume(&mut self,py:Python<'_>,call_id:&str)->Option<Record> {
        self.state.consume(call_id).map(|entry|output(py,&entry))
    }
    fn begin_origin(&mut self,call_id:&str)->PyResult<()> {
        self.state.begin_origin(call_id).map_err(|_|invalid())
    }
    fn poll_origin(&mut self,call_id:&str)->PyResult<u8> {
        self.state.poll_origin(call_id).map(|state|state as u8).map_err(|_|invalid())
    }
    fn end_origin(&mut self,call_id:&str)->PyResult<()> {
        self.state.end_origin(call_id).map_err(|_|invalid())
    }

    fn contains(&self, call_id: &str) -> bool {
        self.state.contains(call_id)
    }

    fn len(&self) -> usize {
        self.state.len()
    }

    fn prune(&mut self, now: f64) -> PyResult<usize> {
        self.state.prune(now).map_err(|_| invalid())
    }
}

#[pyfunction]
pub(super) fn voice_prepared_registry() -> NativeVoicePreparedRegistry {
    NativeVoicePreparedRegistry {
        state: PreparedCallRegistry::new(),
    }
}

//! Registration policy and lifecycle for broker-assigned Telegram accounts.
use crate::broker_account_config::{
    configured_registrations, constant_time_equal, current_time, parse_request, text,
    valid_connector_url, Registration, Reply, Request,
};
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyDict, PyModule, PyString},
};

fn scoped(store: &Bound<'_, PyAny>, token: &str) -> PyResult<bool> {
    let principal = store.call_method1("authenticate_token_id", (token,))?;
    if principal.is_none() {
        return Ok(false);
    }
    if principal.getattr("messenger_grants")?.is_none()
        || principal.getattr("read_only")?.extract::<bool>()?
    {
        return Ok(false);
    }
    let connection = store.getattr("_connection")?;
    let row = connection
        .call_method1(
            "execute",
            (
                "SELECT 1 FROM api_tokens WHERE id=? AND kind='personal'",
                (token,),
            ),
        )?
        .call_method0("fetchone")?;
    Ok(!row.is_none())
}

fn row_text(row: &Bound<'_, PyAny>, column: &str) -> PyResult<String> {
    row.get_item(column)?.extract::<String>()
}

fn fetch_one_two<'py>(
    connection: &Bound<'py, PyAny>,
    statement: &str,
    first: &str,
    second: &str,
) -> PyResult<Bound<'py, PyAny>> {
    connection
        .call_method1("execute", (statement, (first, second)))?
        .call_method0("fetchone")
}

fn fetch_one_one<'py>(
    connection: &Bound<'py, PyAny>,
    statement: &str,
    parameter: &str,
) -> PyResult<Bound<'py, PyAny>> {
    connection
        .call_method1("execute", (statement, (parameter,)))?
        .call_method0("fetchone")
}

fn random_hex(py: Python<'_>, bytes: usize) -> PyResult<String> {
    PyModule::import(py, "secrets")?
        .call_method1("token_hex", (bytes,))?
        .extract::<String>()
}

fn random_bytes<'py>(py: Python<'py>, bytes: usize) -> PyResult<Bound<'py, PyAny>> {
    PyModule::import(py, "secrets")?.call_method1("token_bytes", (bytes,))
}

fn issue_link_token(py: Python<'_>, secret: &str, purpose: &str, id: &str) -> PyResult<String> {
    PyModule::import(py, "universal_userio.account_links")?
        .getattr("link_token")?
        .call1((secret, purpose, id))?
        .extract::<String>()
}

fn register_in_transaction(
    py: Python<'_>,
    store: &Bound<'_, PyAny>,
    connection: &Bound<'_, PyAny>,
    request: &Request,
    registration: &Registration,
) -> PyResult<Result<Reply, u16>> {
    if !scoped(store, &registration.token_id)? {
        return Ok(Err(403));
    }
    let row = fetch_one_two(
        connection,
        "SELECT * FROM broker_accounts WHERE host=? OR account=?",
        request.host_account.as_str(),
        request.account_ref.as_str(),
    )?;
    let id = if !row.is_none() {
        if row_text(&row, "consumer")? != request.consumer
            || row_text(&row, "token")? != registration.token_id
            || row_text(&row, "host")? != request.host_account
            || row_text(&row, "account")? != request.account_ref
        {
            return Ok(Err(409));
        }
        let id = row_text(&row, "id")?;
        connection.call_method1(
            "execute",
            (
                "UPDATE broker_accounts SET expires=? WHERE id=?",
                (
                    if request.active {
                        current_time() + 900.0
                    } else {
                        0.0
                    },
                    id.as_str(),
                ),
            ),
        )?;
        id
    } else if request.active {
        let credential = format!("session-host:{}", request.host_account);
        if fetch_one_two(
            connection,
            "SELECT 1 FROM provider_accounts WHERE id=? OR credential_ref=?",
            request.account_ref.as_str(),
            credential.as_str(),
        )?
        .is_some()
            || fetch_one_one(
                connection,
                "SELECT 1 FROM account_links WHERE account=? AND reason='logout_pending'",
                request.account_ref.as_str(),
            )?
            .is_some()
        {
            return Ok(Err(409));
        }
        let id = random_hex(py, 16)?;
        let user = format!("link_{id}");
        let now = current_time();
        let salt = random_bytes(py, 16)?;
        let password_hash = random_bytes(py, 32)?;
        connection.call_method1(
            "execute",
            (
                "INSERT INTO users(id,username,password_salt,password_hash,password_iterations,role,created_at,updated_at,auth_kind) VALUES(?,?,?,?,1,'user',?,?,'account_link')",
                (
                    user.as_str(),
                    user.as_str(),
                    salt,
                    password_hash,
                    now,
                    now,
                ),
            ),
        )?;
        connection.call_method1(
            "execute",
            (
                "INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES(?,?, 'telegram','Telegram',1,1,?,1)",
                (
                    user.as_str(),
                    request.account_ref.as_str(),
                    credential.as_str(),
                ),
            ),
        )?;
        connection.call_method1(
            "execute",
            (
                "INSERT INTO channel_routes(user_id,source,route_id) VALUES(?,'telegram','telegram')",
                (user.as_str(),),
            ),
        )?;
        connection.call_method1(
            "execute",
            (
                "INSERT INTO broker_accounts(id,consumer,token,host,account,expires) VALUES(?,?,?,?,?,?)",
                (
                    id.as_str(),
                    request.consumer.as_str(),
                    registration.token_id.as_str(),
                    request.host_account.as_str(),
                    request.account_ref.as_str(),
                    now + 900.0,
                ),
            ),
        )?;
        id
    } else {
        return Ok(Ok(Reply::Success {
            account_ref: request.account_ref.clone(),
            active: false,
            id: None,
            connector_token: None,
            inbound_token: None,
        }));
    };
    if !request.active {
        return Ok(Ok(Reply::Success {
            account_ref: request.account_ref.clone(),
            active: false,
            id: None,
            connector_token: None,
            inbound_token: None,
        }));
    }
    let connector_token = issue_link_token(py, &registration.secret, "execute", &id)?;
    let inbound_token = issue_link_token(py, &registration.secret, "inbound", &id)?;
    Ok(Ok(Reply::Success {
        account_ref: request.account_ref.clone(),
        active: true,
        id: Some(id),
        connector_token: Some(connector_token),
        inbound_token: Some(inbound_token),
    }))
}

fn register_locked(
    py: Python<'_>,
    store: &Bound<'_, PyAny>,
    request: &Request,
    registration: &Registration,
) -> PyResult<Result<Reply, u16>> {
    let connection = store.getattr("_connection")?;
    connection.call_method1("execute", ("BEGIN IMMEDIATE",))?;
    match register_in_transaction(py, store, &connection, request, registration) {
        Ok(Ok(reply)) => {
            if let Err(error) = connection.call_method0("commit") {
                let _ = connection.call_method0("rollback");
                Err(error)
            } else {
                Ok(Ok(reply))
            }
        }
        Ok(Err(status)) => {
            connection.call_method0("rollback")?;
            Ok(Err(status))
        }
        Err(error) => {
            let _ = connection.call_method0("rollback");
            Err(error)
        }
    }
}

fn run_registration(
    py: Python<'_>,
    store: &Bound<'_, PyAny>,
    data: &Bound<'_, PyAny>,
    presented: &str,
    service_token: &str,
) -> PyResult<(u16, Reply)> {
    let registrations = configured_registrations();
    if registrations.is_empty() {
        return Ok((404, Reply::Error("registration_denied")));
    }
    let Some(request) = parse_request(data)? else {
        return Ok((400, Reply::Error("registration_denied")));
    };
    let Some(registration) = registrations.get(&request.consumer) else {
        return Ok((403, Reply::Error("registration_denied")));
    };
    let link_secret = std::env::var("USERIO_LINK_SECRET").unwrap_or_default();
    if constant_time_equal(registration.secret.as_bytes(), service_token.as_bytes())
        || constant_time_equal(registration.secret.as_bytes(), link_secret.as_bytes())
        || registrations.iter().any(|(name, other)| {
            name != &request.consumer
                && constant_time_equal(registration.secret.as_bytes(), other.secret.as_bytes())
        })
    {
        return Ok((403, Reply::Error("registration_denied")));
    }
    let expected = format!("Bearer {}", registration.secret);
    if !constant_time_equal(presented.as_bytes(), expected.as_bytes())
        || !store
            .call_method1("authenticate_token", (registration.secret.as_str(),))?
            .is_none()
    {
        return Ok((403, Reply::Error("registration_denied")));
    }
    if !valid_connector_url(&registration.connector_url) {
        return Ok((503, Reply::Error("registration_denied")));
    }
    if request.host_account.is_empty()
        || request.host_account.chars().count() > 256
        || !valid_account_ref(&request.account_ref)
    {
        return Ok((400, Reply::Error("registration_denied")));
    }
    let lock = store.getattr("_lock")?;
    lock.call_method0("acquire")?;
    let result = register_locked(py, store, &request, registration);
    let release = lock.call_method0("release");
    match (result, release) {
        (Ok(Ok(reply)), Ok(_)) => Ok((200, reply)),
        (Ok(Err(status)), Ok(_)) => Ok((status, Reply::Error("registration_denied"))),
        (Err(_), Ok(_)) => Ok((503, Reply::Error("temporarily_unavailable"))),
        (_, Err(error)) => Err(error),
    }
}

fn valid_account_ref(value: &str) -> bool {
    let Some(id) = value.strip_prefix("telegram:") else {
        return false;
    };
    !id.is_empty()
        && id.len() <= 19
        && id.as_bytes()[0].is_ascii_digit()
        && id.as_bytes()[0] != b'0'
        && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn to_python_response<'py>(
    py: Python<'py>,
    status: u16,
    reply: Reply,
) -> PyResult<Bound<'py, PyDict>> {
    let body = PyDict::new(py);
    match reply {
        Reply::Error(error) => body.set_item("error", error)?,
        Reply::Success {
            account_ref,
            active,
            id,
            connector_token,
            inbound_token,
        } => {
            body.set_item("account_ref", account_ref)?;
            body.set_item("active", active)?;
            if let (Some(id), Some(connector_token), Some(inbound_token)) =
                (id, connector_token, inbound_token)
            {
                body.set_item("id", id)?;
                body.set_item("connector_token", connector_token)?;
                body.set_item("inbound_token", inbound_token)?;
            }
        }
    }
    let response = PyDict::new(py);
    response.set_item("status", status)?;
    response.set_item("body", body)?;
    Ok(response)
}

#[pyfunction]
pub(crate) fn register_broker_account<'py>(
    py: Python<'py>,
    store: &Bound<'py, PyAny>,
    data: &Bound<'py, PyAny>,
    presented: &Bound<'py, PyAny>,
    service_token: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let presented = text(presented).ok_or_else(|| PyValueError::new_err("invalid_request"))?;
    let service_token =
        text(service_token).ok_or_else(|| PyValueError::new_err("invalid_request"))?;
    let (status, reply) = match run_registration(py, store, data, &presented, &service_token) {
        Ok(result) => result,
        Err(_) => (503, Reply::Error("temporarily_unavailable")),
    };
    to_python_response(py, status, reply)
}

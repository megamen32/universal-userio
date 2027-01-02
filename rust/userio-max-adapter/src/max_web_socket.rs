//! Fixed native MAX WebSocket transport source. The upstream URL and
//! Origin are the existing provider contract. The caller must retain its
//! already-selected route and verified TLS policy; no runtime factory
//! currently constructs this connector, and no credentials are loaded here.
use crate::{
    max_session::{BinarySocket, ConnectSocket, LinkError},
    max_wire::MAX_PAYLOAD,
};
use rustls::ClientConfig;
use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};
use tungstenite::{
    client::IntoClientRequest, client_tls_with_config, handshake::client::Request,
    http::HeaderValue, protocol::WebSocketConfig, stream::MaybeTlsStream, Connector, Error,
    Message, WebSocket,
};

#[path = "max_selected_tls.rs"]
mod selected_tls;

const HOST: &str = "api.oneme.ru";
const URL: &str = "wss://api.oneme.ru/websocket";
const ORIGIN: &str = "https://web.max.ru";
const PORT: u16 = 443;
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_FRAME: usize = MAX_PAYLOAD + 10;

pub enum SelectedRoute {
    Direct,
    Socks5 { host: String, port: u16 },
}

pub struct MaxWebConnector {
    route: SelectedRoute,
    // Mandatory caller-provided verified TLS config. No automatic fallback
    // to permissive roots, plain transport or a different provider endpoint.
    tls: Arc<ClientConfig>,
}
impl MaxWebConnector {
    /// Construct the fixed MAX transport using only the explicitly selected
    /// certificate PEM. Bytes alone are not path custody; runtime caller
    /// must first retain and recheck the selected process trust source.
    pub fn from_selected_ca_pem(route: SelectedRoute, bytes: &[u8]) -> Result<Self, LinkError> {
        let tls = selected_tls::selected_ca_config(bytes).map_err(|_| LinkError::Configuration)?;
        Ok(Self { route, tls })
    }

    pub fn from_selected_route(route: SelectedRoute, tls: Arc<ClientConfig>) -> Self {
        Self { route, tls }
    }
}

fn fixed_request() -> Result<Request, LinkError> {
    let mut request = URL
        .into_client_request()
        .map_err(|_| LinkError::Configuration)?;
    request
        .headers_mut()
        .insert("Origin", HeaderValue::from_static(ORIGIN));
    Ok(request)
}

fn tcp(host: &str, port: u16) -> Result<TcpStream, LinkError> {
    if host.is_empty() || port == 0 {
        return Err(LinkError::Configuration);
    }
    let deadline = Instant::now() + TIMEOUT;
    for address in (host, port)
        .to_socket_addrs()
        .map_err(|_| LinkError::Transport)?
    {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        if let Ok(stream) = TcpStream::connect_timeout(&address, remaining) {
            stream
                .set_read_timeout(Some(TIMEOUT))
                .map_err(|_| LinkError::Transport)?;
            stream
                .set_write_timeout(Some(TIMEOUT))
                .map_err(|_| LinkError::Transport)?;
            return Ok(stream);
        }
    }
    Err(LinkError::Transport)
}

/// Existing PySocks setup carries no user/password and resolves the MAX
/// domain through the selected SOCKS5 proxy. Never retry by dialing direct.
fn socks5_connect(stream: &mut (impl Read + Write)) -> Result<(), LinkError> {
    stream
        .write_all(&[5, 1, 0])
        .map_err(|_| LinkError::Transport)?;
    stream.flush().map_err(|_| LinkError::Transport)?;
    let mut greeting = [0; 2];
    stream
        .read_exact(&mut greeting)
        .map_err(|_| LinkError::Transport)?;
    if greeting != [5, 0] {
        return Err(LinkError::Protocol);
    }
    let mut request = vec![5, 1, 0, 3, HOST.len() as u8];
    request.extend_from_slice(HOST.as_bytes());
    request.extend_from_slice(&PORT.to_be_bytes());
    stream
        .write_all(&request)
        .map_err(|_| LinkError::Transport)?;
    stream.flush().map_err(|_| LinkError::Transport)?;
    let mut head = [0; 4];
    stream
        .read_exact(&mut head)
        .map_err(|_| LinkError::Transport)?;
    if head[0..3] != [5, 0, 0] {
        return Err(LinkError::Protocol);
    }
    let length = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut size = [0];
            stream
                .read_exact(&mut size)
                .map_err(|_| LinkError::Transport)?;
            usize::from(size[0])
        }
        _ => return Err(LinkError::Protocol),
    };
    let mut bound_address_and_port = vec![0; length + 2];
    stream
        .read_exact(&mut bound_address_and_port)
        .map_err(|_| LinkError::Transport)?;
    Ok(())
}

pub struct MaxWebSocket {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
}
impl ConnectSocket for MaxWebConnector {
    type Socket = MaxWebSocket;
    fn connect(&mut self) -> Result<Self::Socket, LinkError> {
        let stream = match &self.route {
            SelectedRoute::Direct => tcp(HOST, PORT)?,
            SelectedRoute::Socks5 { host, port } => {
                let mut stream = tcp(host, *port)?;
                socks5_connect(&mut stream)?;
                stream
            }
        };
        let config = WebSocketConfig::default()
            .write_buffer_size(0)
            .max_write_buffer_size(MAX_FRAME * 2)
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME));
        // client_tls_with_config is a single handshake, unlike the general
        // redirect-following connect helper. It uses the fixed URI's SNI.
        let (ws, _) = client_tls_with_config(
            fixed_request()?,
            stream,
            Some(config),
            Some(Connector::Rustls(self.tls.clone())),
        )
        .map_err(|_| LinkError::Transport)?;
        if !matches!(ws.get_ref(), MaybeTlsStream::Rustls(_)) {
            return Err(LinkError::Protocol);
        }
        Ok(MaxWebSocket { ws })
    }
}

fn link_error(error: Error) -> LinkError {
    match error {
        Error::ConnectionClosed | Error::AlreadyClosed => LinkError::Closed,
        Error::Io(_) => LinkError::Transport,
        _ => LinkError::Protocol,
    }
}

impl MaxWebSocket {
    fn read_timeout(&mut self, timeout: Duration) -> Result<(), LinkError> {
        match self.ws.get_mut() {
            MaybeTlsStream::Rustls(stream) => stream
                .sock
                .set_read_timeout(Some(timeout.max(Duration::from_millis(1))))
                .map_err(|_| LinkError::Transport),
            _ => Err(LinkError::Protocol),
        }
    }
}

impl BinarySocket for MaxWebSocket {
    fn send_binary(&mut self, data: &[u8]) -> Result<(), LinkError> {
        if data.len() > MAX_FRAME {
            return Err(LinkError::Protocol);
        }
        self.ws
            .send(Message::Binary(data.to_vec().into()))
            .map_err(link_error)
    }

    fn recv_binary(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(LinkError::Configuration)?;
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            self.read_timeout(remaining)?;
            match self.ws.read() {
                Ok(Message::Binary(bytes)) => return Ok(Some(bytes.to_vec())),
                Ok(Message::Close(_)) => return Err(LinkError::Closed),
                Ok(Message::Ping(_)) => self.ws.flush().map_err(link_error)?,
                Ok(Message::Pong(_)) => {}
                Ok(_) => return Err(LinkError::Protocol), // no legacy JSON fallback
                Err(Error::Io(error))
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    return Ok(None)
                }
                Err(error) => return Err(link_error(error)),
            }
        }
        Ok(None)
    }

    fn close(&mut self) {
        let _ = self.ws.close(None);
    }
}

#[cfg(test)]
#[path = "max_web_socket_tests.rs"]
mod tests;

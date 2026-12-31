//! Same retained Matrix account/vault/credential endpoint resolution.
//! Current process selects exact trusted host allowlist only; no caller host,
//! arbitrary resolver output, public client/grant, DNS call during tests or
//! provider activation. Pinned transport must consume this same proof.
use super::{whitespace, Error, PreparedMatrixPollRead};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

fn selected_trusted_host(host: &str, value: Option<&str>) -> bool {
    value
        .unwrap_or("")
        .split(',')
        .map(|s| s.trim_matches(whitespace).to_lowercase())
        .filter(|s| !s.is_empty())
        .any(|s| s == host)
}
// Conservative supported subset of the legacy public_hostname IP policy.
// Python ipaddress tables differ by version; special-use/transition/multicast
// ranges never acquire a positive public witness from this implementation.
fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || a == 100 && (64..=127).contains(&b)
        || a == 169 && b == 254
        || a == 172 && (16..=31).contains(&b)
        || a == 192 && (b == 0 && (c == 0 || c == 2) || b == 88 && c == 99 || b == 168)
        || a == 198 && (b == 18 || b == 19 || b == 51 && c == 100)
        || a == 203 && b == 0 && c == 113)
}
fn public_ipv6(ip: Ipv6Addr) -> bool {
    let parts = ip.segments();
    // Global-unicast 2000::/3, refusing IETF protocol assignments,
    // documentation, transition and discard/special-use.
    (0x2000..=0x3fff).contains(&parts[0])
        && !(parts[0] == 0x2001 && (parts[1] < 0x0200 || parts[1] == 0x0db8))
        && parts[0] != 0x2002
        && parts[0] != 0x3fff
}
fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => public_ipv4(v),
        IpAddr::V6(v) => public_ipv6(v),
    }
}
fn selected_addresses(
    host: &str,
    trusted: bool,
    mut resolver: impl FnMut(&str) -> Result<Vec<SocketAddr>, Error>,
) -> Result<Vec<SocketAddr>, Error> {
    // Host already canonicalized in the protected stored record. Legacy
    // untrusted public_hostname also refuses .local and consecutive dots.
    if !trusted && (host.ends_with(".local") || host.contains("..")) {
        return Err(Error::MissingBinding);
    }
    let raw = resolver(host)?;
    if raw.is_empty() || raw.len() > 64 {
        return Err(Error::MissingBinding);
    }
    let mut accepted = Vec::new();
    for address in raw {
        let ip = address.ip();
        // Trusted split-DNS may use loopback/RFC1918/ULA; explicit exact
        // host allowlist is required. No ambiguous scoped/unspecified/
        // multicast/broadcast endpoint is admitted even when trusted.
        if address.port() != 443
            || ip.is_unspecified()
            || ip.is_multicast()
            || matches!(ip,IpAddr::V4(v) if v==Ipv4Addr::BROADCAST)
            || matches!(address,SocketAddr::V6(v) if v.scope_id()!=0)
            || (!trusted && !public_address(ip))
        {
            return Err(Error::MissingBinding);
        }
        if !accepted.contains(&address) {
            accepted.push(address)
        }
    }
    Ok(accepted)
}
fn same_address_set(left: &[SocketAddr], right: &[SocketAddr]) -> bool {
    left.len() == right.len() && left.iter().all(|address| right.contains(address))
}
fn current_trusted_host(host: &str) -> Result<bool, Error> {
    let raw = std::env::var_os("USERIO_MATRIX_TRUSTED_HOSTS");
    match raw.as_ref() {
        Some(raw) => Ok(selected_trusted_host(
            host,
            Some(raw.to_str().ok_or(Error::Incompatible)?),
        )),
        None => Ok(false),
    }
}
fn resolve_current(host: &str) -> Result<Vec<SocketAddr>, Error> {
    // This source is never invoked by bootstrap/default mode or tests.
    // System DNS, not a caller address list. No provider request.
    let mut addresses = (host, 443)
        .to_socket_addrs()
        .map_err(|_| Error::MissingBinding)?;
    let result = addresses.by_ref().take(65).collect::<Vec<_>>();
    if result.len() > 64 {
        return Err(Error::MissingBinding);
    }
    Ok(result)
}
pub(super) struct RetainedMatrixEndpoint<'a, 'r, 'owner, 'store> {
    reader: &'a PreparedMatrixPollRead<'r, 'owner, 'store>,
    host: String,
    trusted: bool,
    addresses: Vec<SocketAddr>,
}
impl<'r, 'owner, 'store> PreparedMatrixPollRead<'r, 'owner, 'store> {
    pub(crate) fn resolve_private_matrix_endpoint<'a>(
        &'a self,
    ) -> Result<RetainedMatrixEndpoint<'a, 'r, 'owner, 'store>, Error> {
        self.recheck()?;
        let host = self
            .config
            .homeserver
            .strip_prefix("https://")
            .ok_or(Error::MissingBinding)?;
        let trusted = current_trusted_host(host)?;
        let addresses = selected_addresses(host, trusted, resolve_current)?;
        self.recheck()?;
        if current_trusted_host(host)? != trusted {
            return Err(Error::Changed);
        }
        Ok(RetainedMatrixEndpoint {
            reader: self,
            host: host.to_owned(),
            trusted,
            addresses,
        })
    }
}
impl RetainedMatrixEndpoint<'_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), Error> {
        self.recheck_expected_cursor(self.reader.row.cursor.as_deref())
    }
    fn recheck_expected_cursor(&self, expected: Option<&str>) -> Result<(), Error> {
        self.reader.recheck_expected_cursor(expected)?;
        if current_trusted_host(&self.host)? != self.trusted {
            return Err(Error::Changed);
        }
        let current = selected_addresses(&self.host, self.trusted, resolve_current)?;
        if !same_address_set(&self.addresses, &current) {
            return Err(Error::Changed);
        }
        self.reader.recheck_expected_cursor(expected)?;
        if current_trusted_host(&self.host)? != self.trusted {
            return Err(Error::Changed);
        }
        Ok(())
    }
}

// Same maintained provider implementation, privately compiled under the
// retained backend proof. Only the internal runner seam is crate-visible;
// no public arbitrary resolver, token, endpoint or client constructor.
#[path = "../../userio-provider-http/src/http_endpoint_shape.rs"]
mod http_endpoint_shape;
#[path = "../../userio-provider-http/src/matrix_gap.rs"]
mod matrix_transport;
use matrix_transport::{
    ExistingMatrixReadConfig, ExistingMatrixSyncScope, MatrixGapRunner, MatrixHttpError,
    MatrixHttpRequest, MatrixHttpResponse, MatrixSyncHttpClient, MatrixSyncReceipt,
};
use std::{
    io::{self, Read},
    time::Duration,
};
const MAX_SYNC_BYTES: u64 = 8 * 1024 * 1024;
#[derive(Clone)]
struct PinnedResolver {
    netloc: String,
    addresses: Vec<SocketAddr>,
}
impl ureq::Resolver for PinnedResolver {
    fn resolve(&self, netloc: &str) -> io::Result<Vec<SocketAddr>> {
        if netloc != self.netloc {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unproved Matrix endpoint",
            ));
        }
        Ok(self.addresses.clone())
    }
}
struct PinnedSyncRunner {
    homeserver: String,
    resolver: PinnedResolver,
}
fn pinned_sync_agent(resolver: PinnedResolver, timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(timeout)
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .redirects(0)
        .try_proxy_from_env(false)
        .https_only(true)
        .max_idle_connections(0)
        .max_idle_connections_per_host(0)
        .resolver(resolver)
        .build()
}
impl MatrixGapRunner for PinnedSyncRunner {
    fn fetch(
        &mut self,
        req: &MatrixHttpRequest,
        token: &str,
    ) -> Result<MatrixHttpResponse, MatrixHttpError> {
        // Only the existing typed sync operation can use this runner. TLS
        // sees the exact original HTTPS hostname, never a substituted IP.
        let base = format!("{}/_matrix/client/v3/sync?timeout=0", self.homeserver);
        if req.timeout != Duration::from_secs(30)
            || !(req.url == base
                || req
                    .url
                    .strip_prefix(&base)
                    .is_some_and(|s| s.starts_with("&since=")))
        {
            return Err(MatrixHttpError::ScopeMismatch);
        }
        fetch_pinned_response(&self.resolver, req, token)
    }
}
// Private fixed runners validate their exact typed endpoint before using
// this shared bounded HTTPS read. Neither a generic URL nor a raw token
// leaves the retained backend source.
fn fetch_pinned_response(
    resolver: &PinnedResolver,
    req: &MatrixHttpRequest,
    token: &str,
) -> Result<MatrixHttpResponse, MatrixHttpError> {
    let agent = pinned_sync_agent(resolver.clone(), req.timeout);
    let response = match agent
        .get(&req.url)
        .set("Authorization", &format!("Bearer {token}"))
        .call()
    {
        Ok(resp) => resp,
        Err(ureq::Error::Status(_, resp)) => resp,
        Err(ureq::Error::Transport(_)) => return Err(MatrixHttpError::Transport),
    };
    let status = response.status();
    if (300..400).contains(&status) {
        return Err(MatrixHttpError::RedirectRefused);
    }
    if !(200..300).contains(&status) {
        return Err(MatrixHttpError::HttpStatus(status));
    }
    let mut body = Vec::new();
    response
        .into_reader()
        .take(MAX_SYNC_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|_| MatrixHttpError::Transport)?;
    if body.len() as u64 > MAX_SYNC_BYTES {
        return Err(MatrixHttpError::InvalidPage);
    }
    Ok(MatrixHttpResponse { status, body })
}

pub(crate) struct BoundMatrixSyncClient<'a, 'endpoint, 'r, 'owner, 'store> {
    endpoint: &'a RetainedMatrixEndpoint<'endpoint, 'r, 'owner, 'store>,
    client: MatrixSyncHttpClient,
    attempted: bool,
}
impl<'endpoint, 'r, 'owner, 'store> RetainedMatrixEndpoint<'endpoint, 'r, 'owner, 'store> {
    pub(crate) fn bind_private_pinned_matrix_sync<'a>(
        &'a self,
    ) -> Result<BoundMatrixSyncClient<'a, 'endpoint, 'r, 'owner, 'store>, Error> {
        self.recheck()?;
        let source = &self.reader;
        let config = ExistingMatrixReadConfig {
            homeserver: source.config.homeserver.clone(),
            token: source.config.token.clone(),
        };
        let scope = ExistingMatrixSyncScope {
            room_ids: source.scope.room_ids.clone(),
            prior_sync: source.scope.prior_sync.clone(),
        };
        let runner = PinnedSyncRunner {
            homeserver: source.config.homeserver.clone(),
            resolver: PinnedResolver {
                netloc: format!("{}:443", self.host),
                addresses: self.addresses.clone(),
            },
        };
        let client = MatrixSyncHttpClient::with_runner(config, scope, Box::new(runner))
            .map_err(|_| Error::Incompatible)?;
        self.recheck()?;
        Ok(BoundMatrixSyncClient {
            endpoint: self,
            client,
            attempted: false,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PrivateMatrixSyncError {
    Proof(Error),
    Attempted,
    Provider(MatrixHttpError),
}
// This helper sequences one read only. It cannot issue a bound receipt;
// the real caller below supplies the existing retained proof and fixed client.
fn read_verified_once<T>(
    attempted: &mut bool,
    mut check: impl FnMut() -> Result<(), Error>,
    effect: impl FnOnce() -> Result<T, MatrixHttpError>,
) -> Result<T, PrivateMatrixSyncError> {
    if *attempted {
        return Err(PrivateMatrixSyncError::Attempted);
    }
    check().map_err(PrivateMatrixSyncError::Proof)?;
    // No implicit replay after an uncertain transport or stale post-check.
    *attempted = true;
    let response = effect().map_err(PrivateMatrixSyncError::Provider)?;
    check().map_err(PrivateMatrixSyncError::Proof)?;
    Ok(response)
}
/// Opaque fixed sync response, tied to the exact pinned client and retained
/// cursor/account/endpoint. No event, content or next_batch getter; later gap
/// and genuine writer receipt remain mandatory before progress.
pub(crate) struct CapturedMatrixSync<'read, 'a, 'endpoint, 'r, 'owner, 'store> {
    binding: &'read BoundMatrixSyncClient<'a, 'endpoint, 'r, 'owner, 'store>,
    response: MatrixSyncReceipt,
    gap_started: std::time::Instant,
}
impl<'a, 'endpoint, 'r, 'owner, 'store> BoundMatrixSyncClient<'a, 'endpoint, 'r, 'owner, 'store> {
    pub(crate) fn read_current_private_sync<'read>(
        &'read mut self,
    ) -> Result<CapturedMatrixSync<'read, 'a, 'endpoint, 'r, 'owner, 'store>, PrivateMatrixSyncError>
    {
        let endpoint = self.endpoint;
        let (response, gap_started) = read_verified_once(
            &mut self.attempted,
            || endpoint.recheck(),
            || {
                self.client
                    .read()
                    .map(|response| (response, std::time::Instant::now()))
            },
        )?;
        Ok(CapturedMatrixSync {
            binding: self,
            response,
            gap_started,
        })
    }
}
impl CapturedMatrixSync<'_, '_, '_, '_, '_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), PrivateMatrixSyncError> {
        self.binding
            .endpoint
            .recheck()
            .map_err(PrivateMatrixSyncError::Proof)
    }
}

#[path = "configured_matrix_poll_page.rs"]
mod poll_page;
pub(super) use poll_page::PrivateMatrixPollError;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_trusted_hostname_and_conservative_public_address_fictional() {
        assert!(selected_trusted_host(
            "fixture.invalid",
            Some(" other, FIXTURE.INVALID ")
        ));
        assert!(!selected_trusted_host(
            "fixture.invalid",
            Some("fixture.invalid.evil")
        ));
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public_address(ip.parse().unwrap()));
        }
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "169.254.1.1",
            "192.0.2.1",
            "203.0.113.1",
            "224.0.0.1",
            "::1",
            "fc00::1",
            "2001:db8::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!public_address(ip.parse().unwrap()));
        }
        let private: SocketAddr = "127.0.0.1:443".parse().unwrap();
        let global: SocketAddr = "8.8.8.8:443".parse().unwrap();
        assert!(
            selected_addresses("fixture.invalid", false, |_| Ok(vec![global, private])).is_err()
        );
        assert_eq!(
            selected_addresses("fixture.invalid", true, |_| Ok(vec![private, private])).unwrap(),
            vec![private]
        );
        assert!(selected_addresses("fixture.local", false, |_| panic!(
            "local host should not resolve"
        ))
        .is_err());
        assert!(
            selected_addresses("fixture.invalid", true, |_| Ok(vec!["127.0.0.1:80"
                .parse()
                .unwrap()]))
            .is_err()
        );
        assert!(same_address_set(&[private, global], &[global, private]));
        assert!(!same_address_set(&[private], &[global]));
        use ureq::Resolver;
        let resolver = PinnedResolver {
            netloc: "fixture.invalid:443".into(),
            addresses: vec![global],
        };
        assert_eq!(
            resolver.resolve("fixture.invalid:443").unwrap(),
            vec![global]
        );
        assert!(resolver.resolve("fixture.invalid:80").is_err());
        assert!(resolver.resolve("other.invalid:443").is_err());
        // Construct an inert agent only. No request or DNS call.
        let _agent = pinned_sync_agent(resolver, Duration::from_secs(30));
    }
    #[test]
    fn exact_existing_fixed_sync_fake_runner_and_no_replay_after_failure_only() {
        use std::{cell::RefCell, rc::Rc};
        struct Fake {
            trace: Rc<RefCell<Vec<String>>>,
            refuse: bool,
        }
        impl MatrixGapRunner for Fake {
            fn fetch(
                &mut self,
                req: &MatrixHttpRequest,
                token: &str,
            ) -> Result<MatrixHttpResponse, MatrixHttpError> {
                assert_eq!(token, "fictional-token");
                assert_eq!(req.timeout, Duration::from_secs(30));
                self.trace.borrow_mut().push(req.url.clone());
                if self.refuse {
                    return Err(MatrixHttpError::Transport);
                }
                Ok(MatrixHttpResponse {
                    status: 200,
                    body: br#"{"next_batch":"fictional-next","rooms":{"join":{}}}"#.to_vec(),
                })
            }
        }
        let trace = Rc::new(RefCell::new(Vec::new()));
        let mut client = MatrixSyncHttpClient::with_runner(
            ExistingMatrixReadConfig {
                homeserver: "https://fixture.invalid".into(),
                token: "fictional-token".into(),
            },
            ExistingMatrixSyncScope {
                room_ids: vec!["*".into()],
                prior_sync: Some("old /?".into()),
            },
            Box::new(Fake {
                trace: trace.clone(),
                refuse: false,
            }),
        )
        .ok()
        .unwrap();
        let mut attempted = false;
        let mut checks = 0;
        let receipt = read_verified_once(
            &mut attempted,
            || {
                checks += 1;
                Ok(())
            },
            || client.read(),
        )
        .unwrap();
        assert_eq!(receipt.next_batch, "fictional-next");
        assert_eq!(checks, 2);
        assert_eq!(
            trace.borrow().as_slice(),
            ["https://fixture.invalid/_matrix/client/v3/sync?timeout=0&since=old+%2F%3F"]
        );
        assert!(matches!(
            read_verified_once(&mut attempted, || panic!("replay check"), || client.read()),
            Err(PrivateMatrixSyncError::Attempted)
        ));

        let mut refused = false;
        assert!(matches!(
            read_verified_once::<()>(
                &mut refused,
                || Err(Error::Changed),
                || panic!("stale precheck")
            ),
            Err(PrivateMatrixSyncError::Proof(Error::Changed))
        ));
        assert!(!refused);
        let mut failed = false;
        assert!(matches!(
            read_verified_once::<()>(&mut failed, || Ok(()), || Err(MatrixHttpError::Transport)),
            Err(PrivateMatrixSyncError::Provider(MatrixHttpError::Transport))
        ));
        assert!(failed);
        let mut changed = false;
        let mut rechecks = 0;
        assert!(matches!(
            read_verified_once(
                &mut changed,
                || {
                    rechecks += 1;
                    if rechecks == 1 {
                        Ok(())
                    } else {
                        Err(Error::Changed)
                    }
                },
                || Ok(())
            ),
            Err(PrivateMatrixSyncError::Proof(Error::Changed))
        ));
        assert!(changed);
    }
}

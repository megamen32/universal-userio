//! Restrictive existing-environment MAX TLS producer.
//! Default OpenSSL paths/direct directory bundles are deliberately unbound:
//! deployment must explicitly select an equivalent certificate-only file.
//! No fallback, real file read in tests, network or activation.
use super::{Error, Route};
#[path = "../../userio-native-server/src/protected_descriptor_primitives.rs"]
mod descriptor;
use descriptor::{effective_owner, open_path_at, Identity};
use std::{
    ffi::{CString, OsString},
    fs::{self, File, Metadata},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
};
use userio_max_adapter::max_web_socket::{MaxWebConnector, SelectedRoute};
const MAX_CA_BYTES: u64 = 4 * 1024 * 1024;
#[derive(Eq, PartialEq)]
struct Policy {
    ca: PathBuf,
    empty_dir: Option<PathBuf>,
}
fn selected_path(value: Option<OsString>) -> Result<PathBuf, Error> {
    let value = value.ok_or(Error::MissingBinding)?;
    let path = PathBuf::from(value);
    if !path.starts_with("/etc/ssl")
        || path == Path::new("/etc/ssl")
        || path.as_os_str().as_bytes().contains(&b':')
    {
        return Err(Error::MissingBinding);
    }
    let mut rebuilt = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Normal(_) => rebuilt.push(component.as_os_str()),
            _ => return Err(Error::MissingBinding),
        }
    }
    if rebuilt.as_os_str() != path.as_os_str() {
        return Err(Error::MissingBinding);
    }
    Ok(path)
}
fn select_policy(
    route: &Route,
    mut get: impl FnMut(&str) -> Option<OsString>,
) -> Result<Policy, Error> {
    match route {
        Route::Direct => {
            // Existing websocket-client may use implicit HTTP(S) proxy.
            // No unknown proxy bypass policy is silently downgraded.
            if [
                "HTTPS_PROXY",
                "https_proxy",
                "HTTP_PROXY",
                "http_proxy",
                "ALL_PROXY",
                "all_proxy",
            ]
            .into_iter()
            .any(|k| get(k).is_some_and(|s| !s.is_empty()))
            {
                return Err(Error::MissingBinding);
            }
            Ok(Policy {
                ca: selected_path(get("WEBSOCKET_CLIENT_CA_BUNDLE"))?,
                empty_dir: None,
            })
        }
        Route::Socks5 { .. } => {
            // OpenSSL load_default_certs includes BOTH configured file and
            // hashed CA directories. To match exactly, require a protected
            // empty directory rather than ignore another trust source.
            let ca = selected_path(get("SSL_CERT_FILE"))?;
            let dir = selected_path(get("SSL_CERT_DIR"))?;
            Ok(Policy {
                ca,
                empty_dir: Some(dir),
            })
        }
    }
}
fn validate(meta: &Metadata, directory: bool) -> Result<(), Error> {
    if meta.uid() != 0
        || meta.mode() & 0o7022 != 0
        || if directory {
            !meta.is_dir()
        } else {
            !meta.is_file() || meta.nlink() != 1 || !(1..=MAX_CA_BYTES).contains(&meta.size())
        }
    {
        return Err(Error::MissingBinding);
    }
    Ok(())
}
struct ProtectedPath {
    owner: (u32, u32),
    paths: Vec<PathBuf>,
    descriptors: Vec<File>,
    identities: Vec<Identity>,
    directory: bool,
    leaf: CString,
}
impl ProtectedPath {
    fn select(path: &Path, directory: bool) -> Result<Self, Error> {
        let owner = effective_owner();
        if owner.0 == 0 {
            return Err(Error::MissingBinding);
        }
        let mut paths = vec![PathBuf::from("/")];
        let mut descriptors =
            vec![open_path_at(libc::AT_FDCWD, c"/", true).map_err(|_| Error::MissingBinding)?];
        let mut identities = Vec::new();
        let root = descriptors[0]
            .metadata()
            .map_err(|_| Error::MissingBinding)?;
        validate(&root, true)?;
        identities.push(Identity::from(&root));
        let parts: Vec<_> = path.components().collect();
        if !matches!(parts.first(), Some(Component::RootDir)) || parts.len() < 2 {
            return Err(Error::MissingBinding);
        }
        let mut leaf = CString::new("").unwrap();
        for (index, part) in parts.iter().enumerate().skip(1) {
            let Component::Normal(name) = part else {
                return Err(Error::MissingBinding);
            };
            leaf = CString::new(name.as_bytes()).map_err(|_| Error::MissingBinding)?;
            let dir = directory || index + 1 < parts.len();
            let file = open_path_at(descriptors.last().unwrap().as_raw_fd(), &leaf, dir)
                .map_err(|_| Error::MissingBinding)?;
            let meta = file.metadata().map_err(|_| Error::MissingBinding)?;
            validate(&meta, dir)?;
            identities.push(Identity::from(&meta));
            paths.push(paths.last().unwrap().join(name));
            descriptors.push(file);
        }
        let source = Self {
            owner,
            paths,
            descriptors,
            identities,
            directory,
            leaf,
        };
        source.recheck()?;
        Ok(source)
    }
    fn recheck(&self) -> Result<(), Error> {
        if self.owner != effective_owner() {
            return Err(Error::Changed);
        }
        for (index, ((path, fd), identity)) in self
            .paths
            .iter()
            .zip(&self.descriptors)
            .zip(&self.identities)
            .enumerate()
        {
            let dir = self.directory || index + 1 < self.paths.len();
            let pm = fs::symlink_metadata(path).map_err(|_| Error::Changed)?;
            let fm = fd.metadata().map_err(|_| Error::Changed)?;
            validate(&pm, dir)?;
            validate(&fm, dir)?;
            if Identity::from(&pm) != *identity || Identity::from(&fm) != *identity {
                return Err(Error::Changed);
            }
        }
        Ok(())
    }
    fn check_leaf(&self, file: &File) -> Result<(), Error> {
        let metadata = file.metadata().map_err(|_| Error::Changed)?;
        validate(&metadata, false)?;
        if Identity::from(&metadata) != *self.identities.last().unwrap() {
            return Err(Error::Changed);
        }
        self.recheck()
    }
    fn read_ca(&self) -> Result<Vec<u8>, Error> {
        self.recheck()?;
        if self.directory {
            return Err(Error::MissingBinding);
        }
        let parent = self
            .descriptors
            .get(self.descriptors.len() - 2)
            .ok_or(Error::MissingBinding)?;
        // SAFETY: retained exact parent + validated NUL-terminated leaf,
        // no creation, no symlink following; returned fd owned once.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                self.leaf.as_ptr(),
                libc::O_RDONLY
                    | libc::O_NOFOLLOW
                    | libc::O_NONBLOCK
                    | libc::O_CLOEXEC
                    | libc::O_NOCTTY,
            )
        };
        if fd < 0 {
            return Err(Error::MissingBinding);
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        self.check_leaf(&file)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_CA_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::MissingBinding)?;
        self.check_leaf(&file)?;
        if bytes.len() as u64 != self.identities.last().unwrap().size
            || bytes.len() as u64 > MAX_CA_BYTES
        {
            return Err(Error::Changed);
        }
        Ok(bytes)
    }
    fn prove_empty_dir(&self) -> Result<(), Error> {
        self.recheck()?;
        if !self.directory {
            return Err(Error::MissingBinding);
        }
        // All directories and their exact retained descriptor identities
        // are root-owned and non-writable to this non-root process.
        if fs::read_dir(self.paths.last().unwrap())
            .map_err(|_| Error::MissingBinding)?
            .next()
            .is_some()
        {
            return Err(Error::MissingBinding);
        }
        self.recheck()
    }
}
pub(super) struct RetainedTlsPolicy {
    policy: Policy,
    ca: ProtectedPath,
    empty_dir: Option<ProtectedPath>,
}
impl RetainedTlsPolicy {
    pub(super) fn select(route: &Route) -> Result<Self, Error> {
        let policy = select_policy(route, |k| std::env::var_os(k))?;
        let ca = ProtectedPath::select(&policy.ca, false)?;
        let empty_dir = policy
            .empty_dir
            .as_ref()
            .map(|dir| ProtectedPath::select(dir, true))
            .transpose()?;
        let selected = Self {
            policy,
            ca,
            empty_dir,
        };
        selected.recheck(route)?;
        Ok(selected)
    }
    pub(super) fn recheck(&self, route: &Route) -> Result<(), Error> {
        if select_policy(route, |k| std::env::var_os(k))? != self.policy {
            return Err(Error::Changed);
        }
        self.ca.recheck()?;
        if let Some(dir) = &self.empty_dir {
            dir.prove_empty_dir()?;
        }
        Ok(())
    }
    pub(super) fn connector(&self, route: &Route) -> Result<MaxWebConnector, Error> {
        self.recheck(route)?;
        let bytes = self.ca.read_ca()?;
        let selected = match route {
            Route::Direct => SelectedRoute::Direct,
            Route::Socks5 { host, port } => SelectedRoute::Socks5 {
                host: host.clone(),
                port: *port,
            },
        };
        let connector = MaxWebConnector::from_selected_ca_pem(selected, &bytes)
            .map_err(|_| Error::Incompatible)?;
        self.recheck(route)?;
        Ok(connector)
    }
}
#[cfg(test)]
#[path = "configured_max_tls_source_tests.rs"]
mod tests;

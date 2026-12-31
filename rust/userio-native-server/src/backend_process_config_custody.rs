//! Fixed backend manifest custody; private source read, never launches a worker.
//! O_PATH deliberately does not constitute a readable descriptor or application authority.
use std::{
    ffi::CStr,
    fs::{self, File, Metadata},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::{Path, PathBuf},
};

#[path = "backend_process_topology.rs"]
mod backend_process_topology;
#[path = "gmail_account_list_custody.rs"]
mod gmail_account_list_custody;
#[path = "gmail_mailbox_config_custody.rs"]
mod gmail_mailbox_config_custody;
#[path = "gmail_role_selection.rs"]
mod gmail_role_selection;
#[cfg(feature = "sms-native-history-provider")]
#[path = "sms_native_provider_selection.rs"]
mod sms_native_provider_selection;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const COMPONENTS: [&CStr; 3] = [c"etc", c"userio-containers", c"processes.json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustodyError {
    UnsupportedOwner,
    InvalidMetadata,
    Changed,
    Unavailable,
    InvalidManifest,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    links: u64,
    size: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}

impl From<&Metadata> for Identity {
    fn from(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            mode: m.mode(),
            uid: m.uid(),
            gid: m.gid(),
            links: m.nlink(),
            size: m.size(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
        }
    }
}

fn effective_owner() -> (u32, u32) {
    // SAFETY: these libc functions have no pointer arguments or side effects.
    unsafe { (libc::geteuid(), libc::getegid()) }
}

fn validate(m: &Metadata, index: usize, owner: (u32, u32)) -> Result<(), CustodyError> {
    let (uid, gid) = owner;
    if uid == 0 {
        return Err(CustodyError::UnsupportedOwner);
    }
    let mode = m.mode() & 0o7777;
    let valid = match index {
        0 | 1 => m.is_dir() && (m.uid() == 0 || m.uid() == uid) && mode & 0o022 == 0,
        2 => m.is_dir() && m.uid() == uid && m.gid() == gid && mode == 0o700,
        3 => {
            m.is_file()
                && m.uid() == uid
                && m.gid() == gid
                && mode == 0o600
                && m.nlink() == 1
                && (1..=MAX_MANIFEST_BYTES).contains(&m.size())
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(CustodyError::InvalidMetadata)
    }
}

fn open_path_at(parent: i32, name: &CStr, directory: bool) -> io::Result<File> {
    let mut flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    if directory {
        flags |= libc::O_DIRECTORY;
    }
    // SAFETY: name is NUL terminated, no O_CREAT mode needed, and fd is checked.
    let fd = unsafe { libc::openat(parent, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor owned by this scope.
    Ok(unsafe { File::from_raw_fd(fd) })
}

struct BackendManifestMetadata {
    owner: (u32, u32),
    paths: Vec<PathBuf>,
    descriptors: Vec<File>,
    identities: Vec<Identity>,
}

impl BackendManifestMetadata {
    /// A metadata recheck, not an atomic open-for-read or a credential.
    fn recheck(&self) -> Result<(), CustodyError> {
        if effective_owner() != self.owner {
            return Err(CustodyError::Changed);
        }
        for (index, ((path, descriptor), identity)) in self
            .paths
            .iter()
            .zip(&self.descriptors)
            .zip(&self.identities)
            .enumerate()
        {
            let path_meta = fs::symlink_metadata(path).map_err(|_| CustodyError::Unavailable)?;
            let fd_meta = descriptor
                .metadata()
                .map_err(|_| CustodyError::Unavailable)?;
            validate(&path_meta, index, self.owner)?;
            validate(&fd_meta, index, self.owner)?;
            if Identity::from(&path_meta) != *identity || Identity::from(&fd_meta) != *identity {
                return Err(CustodyError::Changed);
            }
        }
        Ok(())
    }
}

// The file is opened for reading only relative to the retained protected parent.
// The new descriptor must match the exact retained O_PATH leaf before and after read.
// No path re-open, raw descriptor export, environment getter, or launch authorization.
struct RetainedBackendManifest {
    metadata: BackendManifestMetadata,
    topology: backend_process_topology::BackendTopology,
}

impl BackendManifestMetadata {
    fn read_known_manifest(self) -> Result<RetainedBackendManifest, CustodyError> {
        self.recheck()?;
        let parent = &self.descriptors[2];
        let flags =
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY;
        // SAFETY: fixed leaf C string and an owned directory descriptor. No create.
        let fd = unsafe { libc::openat(parent.as_raw_fd(), COMPONENTS[2].as_ptr(), flags) };
        if fd < 0 {
            return Err(CustodyError::Unavailable);
        }
        // SAFETY: openat returned a new descriptor owned by this scope.
        let mut file = unsafe { File::from_raw_fd(fd) };
        self.check_read_leaf(&file)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| CustodyError::Unavailable)?;
        self.check_read_leaf(&file)?;
        self.recheck()?;
        if bytes.len() as u64 != self.identities[3].size {
            return Err(CustodyError::Changed);
        }
        let decoded = backend_process_topology::parse_legacy_backend_topology(&bytes);
        bytes.fill(0);
        let topology = decoded.map_err(|_| CustodyError::InvalidManifest)?;
        self.check_read_leaf(&file)?;
        self.recheck()?;
        Ok(RetainedBackendManifest {
            metadata: self,
            topology,
        })
    }

    fn check_read_leaf(&self, file: &File) -> Result<(), CustodyError> {
        let metadata = file.metadata().map_err(|_| CustodyError::Unavailable)?;
        validate(&metadata, 3, self.owner)?;
        if Identity::from(&metadata) != self.identities[3] {
            return Err(CustodyError::Changed);
        }
        Ok(())
    }
}

// A protected manifest alone does not grant supervisor ownership or permission
// to call the launcher. Keep the matching spec with its source metadata.
struct ProtectedTelegramSpec {
    metadata: BackendManifestMetadata,
    spec: crate::startup_effects::TelegramProcessSpec,
}

struct ProtectedBackendRoleSpecs {
    metadata: BackendManifestMetadata,
    specs: backend_process_topology::BackendRoleSpecs,
}
struct ProtectedGmailAliasSelection<'a> {
    role: gmail_role_selection::SelectedGmailRole,
    list: gmail_account_list_custody::GmailAccountListCustody,
    protected: &'a ProtectedBackendRoleSpecs,
}
struct ProtectedGmailMailboxSelection<'a, 'p> {
    aliases: &'a ProtectedGmailAliasSelection<'p>,
    metadata: gmail_mailbox_config_custody::GmailMailboxConfigCustody,
    selected_alias: userio_core::gmail_role_aliases::GmailAlias,
}
#[cfg(feature = "gmail-mailbox-config")]
struct ProtectedGmailMailboxIdentity<'a, 'p> {
    protected: ProtectedGmailMailboxSelection<'a, 'p>,
    identity: gmail_mailbox_config_custody::MailboxIdentity,
}
#[cfg(feature = "gmail-mailbox-config")]
impl<'a, 'p> ProtectedGmailMailboxSelection<'a, 'p> {
    fn read_selected_mailbox_identity(
        self,
    ) -> Result<ProtectedGmailMailboxIdentity<'a, 'p>, CustodyError> {
        self.aliases.protected.metadata.recheck()?;
        if !self
            .aliases
            .list
            .contains_selected_alias(&self.selected_alias)?
        {
            return Err(CustodyError::Changed);
        }
        let identity = self.metadata.read_selected_mailbox()?;
        self.aliases.protected.metadata.recheck()?;
        if !self
            .aliases
            .list
            .contains_selected_alias(&self.selected_alias)?
        {
            return Err(CustodyError::Changed);
        }
        self.metadata.recheck()?;
        Ok(ProtectedGmailMailboxIdentity {
            protected: self,
            identity,
        })
    }
}

impl<'p> ProtectedGmailAliasSelection<'p> {
    fn observe_selected_mailbox_config<'a>(
        &'a self,
        alias: &userio_core::gmail_role_aliases::GmailAlias,
    ) -> Result<ProtectedGmailMailboxSelection<'a, 'p>, CustodyError> {
        self.protected.metadata.recheck()?;
        if !self.list.contains_selected_alias(alias)? {
            return Err(CustodyError::InvalidManifest);
        }
        let metadata =
            gmail_mailbox_config_custody::GmailMailboxConfigCustody::select_fixed(alias.clone())?;
        self.protected.metadata.recheck()?;
        if !self.list.contains_selected_alias(alias)? {
            return Err(CustodyError::Changed);
        }
        metadata.recheck()?;
        Ok(ProtectedGmailMailboxSelection {
            aliases: self,
            metadata,
            selected_alias: alias.clone(),
        })
    }
}
impl ProtectedBackendRoleSpecs {
    fn select_dormant_gmail_aliases(
        &self,
    ) -> Result<Option<ProtectedGmailAliasSelection<'_>>, CustodyError> {
        let Some(role) = self.select_dormant_gmail_role()? else {
            return Ok(None);
        };
        let list = gmail_account_list_custody::GmailAccountListCustody::select_fixed()?;
        self.metadata.recheck()?;
        list.recheck()?;
        Ok(Some(ProtectedGmailAliasSelection {
            role,
            list,
            protected: self,
        }))
    }
    fn select_dormant_gmail_role(
        &self,
    ) -> Result<Option<gmail_role_selection::SelectedGmailRole>, CustodyError> {
        self.metadata.recheck()?;
        let identity = current_process_identity()?;
        let role = self
            .specs
            .select_dormant_gmail_role()
            .map_err(|_| CustodyError::InvalidManifest)?;
        self.metadata.recheck()?;
        if current_process_identity()? != identity {
            return Err(CustodyError::Changed);
        }
        Ok(role)
    }
}

#[cfg(feature = "sms-native-history-provider")]
impl ProtectedBackendRoleSpecs {
    fn select_dormant_sms_role(
        &self,
    ) -> Result<Option<sms_native_provider_selection::SelectedSmsRole>, CustodyError> {
        self.metadata.recheck()?;
        let identity = current_process_identity()?;
        let selected = self
            .specs
            .select_dormant_sms_role()
            .map_err(|_| CustodyError::InvalidManifest)?;
        self.metadata.recheck()?;
        if current_process_identity()? != identity {
            return Err(CustodyError::Changed);
        }
        Ok(selected)
    }
}

// Existing native supervisor custody constructed with no child registrations.
// Unported generated roles remain inert; no initial reservation, start or readiness.
struct ProtectedBackendSupervisor {
    protected: ProtectedBackendRoleSpecs,
    supervisor: crate::worker_lifecycle::WorkerSupervisor<crate::owned_child::OwnedChild>,
}

impl ProtectedBackendRoleSpecs {
    fn into_unstarted_supervisor(self) -> Result<ProtectedBackendSupervisor, CustodyError> {
        self.metadata.recheck()?;
        let identity = current_process_identity()?;
        let slots = self
            .specs
            .slot_names()
            .map_err(|_| CustodyError::InvalidManifest)?;
        let supervisor =
            crate::worker_lifecycle::WorkerSupervisor::<crate::owned_child::OwnedChild>::new(
                slots, "core",
            )
            .map_err(|_| CustodyError::InvalidManifest)?;
        self.metadata.recheck()?;
        if current_process_identity()? != identity {
            return Err(CustodyError::Changed);
        }
        Ok(ProtectedBackendSupervisor {
            protected: self,
            supervisor,
        })
    }
}

/// Dormant construction only. No handle or mutable supervisor can escape.
fn select_current_process_unstarted_backend_supervisor(
) -> Result<ProtectedBackendSupervisor, CustodyError> {
    select_current_process_backend_role_specs()?.into_unstarted_supervisor()
}

fn current_process_identity() -> Result<((u32, u32), Vec<u32>), CustodyError> {
    let owner = effective_owner();
    // SAFETY: identity queries only. Refuse differing real/effective credentials.
    if unsafe { (libc::getuid(), libc::getgid()) } != owner || owner.0 == 0 {
        return Err(CustodyError::UnsupportedOwner);
    }
    // SAFETY: null pointer with zero capacity obtains current group count.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    if !(0..=65536).contains(&count) {
        return Err(CustodyError::Unavailable);
    }
    let mut groups = vec![0 as libc::gid_t; count as usize];
    // SAFETY: buffer has the checked number of gid_t elements.
    let received = unsafe { libc::getgroups(count, groups.as_mut_ptr()) };
    if received != count {
        return Err(CustodyError::Changed);
    }
    groups.sort_unstable();
    Ok((owner, groups))
}

impl RetainedBackendManifest {
    fn into_matching_telegram_spec(self) -> Result<Option<ProtectedTelegramSpec>, CustodyError> {
        self.metadata.recheck()?;
        let (owner, groups) = current_process_identity()?;
        let spec = self
            .topology
            .take_matching_telegram_spec(owner, &groups)
            .map_err(|_| CustodyError::UnsupportedOwner)?;
        self.metadata.recheck()?;
        if current_process_identity()? != (owner, groups) {
            return Err(CustodyError::Changed);
        }
        Ok(spec.map(|spec| ProtectedTelegramSpec {
            metadata: self.metadata,
            spec,
        }))
    }

    fn into_matching_backend_role_specs(self) -> Result<ProtectedBackendRoleSpecs, CustodyError> {
        self.metadata.recheck()?;
        let (owner, groups) = current_process_identity()?;
        let specs = self
            .topology
            .take_matching_role_specs(owner, &groups)
            .map_err(|_| CustodyError::UnsupportedOwner)?;
        self.metadata.recheck()?;
        if current_process_identity()? != (owner, groups) {
            return Err(CustodyError::Changed);
        }
        Ok(ProtectedBackendRoleSpecs {
            metadata: self.metadata,
            specs,
        })
    }
}

fn select_current_process_backend_role_specs() -> Result<ProtectedBackendRoleSpecs, CustodyError> {
    select_current_process_backend_manifest()?.into_matching_backend_role_specs()
}

/// Dormant privately selected exact Telegram spec; never invoked by default startup.
fn select_current_process_telegram_spec() -> Result<Option<ProtectedTelegramSpec>, CustodyError> {
    select_current_process_backend_manifest()?.into_matching_telegram_spec()
}

/// Dormant fixed process source. No default startup or worker path calls this.
fn select_current_process_backend_manifest() -> Result<RetainedBackendManifest, CustodyError> {
    select_current_process_backend_config_metadata()?.read_known_manifest()
}

/// No selection argument, arbitrary paths or descriptor export. Feature-off startup never calls it.
fn select_current_process_backend_config_metadata() -> Result<BackendManifestMetadata, CustodyError>
{
    let root = open_path_at(libc::AT_FDCWD, c"/", true).map_err(|_| CustodyError::Unavailable)?;
    observe_fixed_components(root, Path::new("/"))
}

fn observe_fixed_components(
    root: File,
    path: &Path,
) -> Result<BackendManifestMetadata, CustodyError> {
    let owner = effective_owner();
    let mut custody = BackendManifestMetadata {
        owner,
        paths: vec![path.to_owned()],
        descriptors: vec![root],
        identities: Vec::new(),
    };
    for (index, component) in COMPONENTS.iter().enumerate() {
        let next = open_path_at(
            custody.descriptors.last().unwrap().as_raw_fd(),
            component,
            index != 2,
        )
        .map_err(|_| CustodyError::Unavailable)?;
        custody.paths.push(
            custody
                .paths
                .last()
                .unwrap()
                .join(component.to_str().unwrap()),
        );
        custody.descriptors.push(next);
    }
    for (index, descriptor) in custody.descriptors.iter().enumerate() {
        let meta = descriptor
            .metadata()
            .map_err(|_| CustodyError::Unavailable)?;
        validate(&meta, index, owner)?;
        custody.identities.push(Identity::from(&meta));
    }
    custody.recheck()?;
    Ok(custody)
}

#[cfg(test)]
#[path = "backend_process_config_custody_tests.rs"]
mod tests;

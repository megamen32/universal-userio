//! Unix process effect for the existing fixed Himalaya read port.
//! Inputs are the runtime's already selected account alias and folder. This
//! module does not resolve a provider, retrieve credentials, inspect a config
//! file, construct arbitrary shell commands, or expose a new route.
use std::{
    io::{ErrorKind, Read},
    os::{fd::AsRawFd, unix::process::ExitStatusExt},
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};
use userio_core::native_himalaya_read::{
    BoundHimalayaReadRunner, HimalayaCommandFailure as Failure,
    HimalayaReadInvocation, HimalayaReadOperation, HIMALAYA_READ_EXECUTABLE,
};

// Explicit bounded stdout; messages outside this capture budget are unavailable
// rather than returning truncated JSON. The existing per-command timeout still applies.
const MAX_STDOUT: usize = 32 * 1024 * 1024;
const WAIT_INTERVAL: Duration = Duration::from_millis(10);

pub struct ConfiguredHimalayaProcess {
    account: String,
    mailbox: String,
}

impl ConfiguredHimalayaProcess {
    pub fn from_existing_config(account: &str, mailbox: &str) -> Result<Self, &'static str> {
        // Exact legacy lexical form plus the pinned child's reserved
        // default selector. This boundary cannot prove the marked default.
        if !userio_core::gmail_role_aliases::is_literal_named_himalaya_alias(account) {
            return Err("invalid Himalaya account");
        }
        Ok(Self { account: account.to_owned(), mailbox: mailbox.to_owned() })
    }

    fn args(&self, operation: HimalayaReadOperation<'_>) -> Vec<String> {
        let literals: &[&str] = match operation {
            HimalayaReadOperation::Snapshot => &["--json", "imap", "search", "-m"],
            HimalayaReadOperation::Envelopes(_) => &["--json", "imap", "fetch", "-m"],
            HimalayaReadOperation::Body(_) => &["--backend", "imap", "--json", "message", "read", "-m"],
        };
        let mut args = vec!["-a".to_owned(), self.account.clone()];
        args.extend(literals.iter().map(|value| (*value).to_owned()));
        args.push(self.mailbox.clone());
        match operation {
            HimalayaReadOperation::Snapshot => {}
            HimalayaReadOperation::Envelopes(uids) => {
                args.push("--envelope".to_owned());
                args.push(uids.iter().map(u32::to_string).collect::<Vec<_>>().join(","));
            }
            HimalayaReadOperation::Body(uid) => args.push(uid.to_string()),
        }
        args
    }

    fn spawn_read(&self, read: HimalayaReadInvocation<'_>) -> Result<Vec<u8>, Failure> {
        let child = Command::new(HIMALAYA_READ_EXECUTABLE)
            .args(self.args(read.operation()))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            // The legacy boundary never returns stderr. Do not retain it.
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Failure::SpawnError)?;
        let mut child = OwnedReadChild { child, reaped: false };
        let mut stdout = child.child.stdout.take().ok_or(Failure::InvalidResponse)?;
        set_nonblocking(&stdout)?;
        collect_stdout(&mut child, &mut stdout, read.timeout())
    }
}

impl BoundHimalayaReadRunner for ConfiguredHimalayaProcess {
    fn invoke(&mut self, read: HimalayaReadInvocation<'_>) -> Result<Vec<u8>, Failure> {
        self.spawn_read(read)
    }
}

/// Exclusively owns this one created child. All error paths reap it; no process
/// lookup or signal to processes outside this invocation.
struct OwnedReadChild {
    child: Child,
    reaped: bool,
}

impl OwnedReadChild {
    fn try_wait(&mut self) -> Result<Option<ExitStatus>, Failure> {
        let status = self.child.try_wait().map_err(|_| Failure::SpawnError)?;
        self.reaped = status.is_some();
        Ok(status)
    }
}

impl Drop for OwnedReadChild {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn set_nonblocking(stdout: &ChildStdout) -> Result<(), Failure> {
    let fd = stdout.as_raw_fd();
    // SAFETY: fd belongs to the currently owned ChildStdout; no alias closes
    // it during this call. Preserve all existing status flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(Failure::InvalidResponse);
    }
    // SAFETY: same owned fd and valid F_SETFL flags.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(Failure::InvalidResponse);
    }
    Ok(())
}

fn append_bounded(output: &mut Vec<u8>, bytes: &[u8]) -> Result<(), Failure> {
    if bytes.len() > MAX_STDOUT.saturating_sub(output.len()) {
        return Err(Failure::InvalidResponse);
    }
    output.extend_from_slice(bytes);
    Ok(())
}

fn successful_status(status: ExitStatus) -> Result<(), Failure> {
    if status.success() {
        return Ok(());
    }
    let code = status.code().or_else(|| status.signal().map(|signal| -signal))
        .ok_or(Failure::SpawnError)?;
    Err(Failure::NonzeroExit(code))
}

fn collect_stdout(child: &mut OwnedReadChild, stdout: &mut ChildStdout, timeout: Duration)
    -> Result<Vec<u8>, Failure>
{
    let started = Instant::now();
    let mut output = Vec::new();
    let mut scratch = [0u8; 8192];
    let mut eof = false;
    let mut status = None;
    loop {
        if started.elapsed() >= timeout {
            // OwnedReadChild drop terminates/reaps only this child.
            return Err(Failure::Timeout);
        }
        let mut progress = false;
        if !eof {
            match stdout.read(&mut scratch) {
                Ok(0) => { eof = true; progress = true; }
                Ok(size) => { append_bounded(&mut output, &scratch[..size])?; progress = true; }
                Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => return Err(Failure::InvalidResponse),
            }
        }
        if status.is_none() {
            status = child.try_wait()?;
        }
        if let Some(done) = status {
            successful_status(done)?;
            if eof {
                return Ok(output);
            }
        }
        if !progress {
            thread::sleep(WAIT_INTERVAL.min(timeout.saturating_sub(started.elapsed())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use userio_core::native_himalaya_read::{
        GmailPollRequest, GmailSdkPollError, GmailPollError, HimalayaReadError,
        NativeHimalayaRead, HIMALAYA_READ_TIMEOUT,
    };
    use userio_core::native_himalaya_sender::CanonicalHimalayaDecoder;

    struct FakeRunner<'a> {
        config: &'a ConfiguredHimalayaProcess,
        calls: Vec<Vec<String>>,
        failure: Option<Failure>,
    }

    impl BoundHimalayaReadRunner for FakeRunner<'_> {
        fn invoke(&mut self, read: HimalayaReadInvocation<'_>) -> Result<Vec<u8>, Failure> {
            assert_eq!(read.executable(), HIMALAYA_READ_EXECUTABLE);
            assert_eq!(read.timeout(), HIMALAYA_READ_TIMEOUT);
            let mut observed = vec![read.executable().to_owned()];
            observed.extend(self.config.args(read.operation()));
            self.calls.push(observed);
            if let Some(failure) = self.failure {
                return Err(failure);
            }
            let response = match read.operation() {
                HimalayaReadOperation::Snapshot => json!({"uid_mode":true,"ids":[{"id":1},{"id":9}]}),
                HimalayaReadOperation::Envelopes(ids) => json!({"messages":ids.iter().map(|uid|
                    json!({"uid":uid,"envelope":{"message_id":format!("<fixture-{uid}>"),"from":["fixture@example.invalid"]}})
                ).collect::<Vec<_>>()}),
                HimalayaReadOperation::Body(_) => json!({"parts":[{"body":"fixture text"}],"text_body":[0]}),
            };
            Ok(serde_json::to_vec(&response).unwrap())
        }
    }

    fn request() -> GmailPollRequest<'static> {
        GmailPollRequest { cursor:None, limit:10, snapshot_size:10,
            known_message_ids:&[], mailbox_address:"fixture@example.invalid" }
    }

    #[test]
    fn actual_native_poll_uses_legacy_fixed_argv_without_launching_process() {
        let fixture: Value = serde_json::from_str(include_str!("../tests/fixtures/himalaya_read_process_v1.json")).unwrap();
        let config = ConfiguredHimalayaProcess::from_existing_config(
            fixture["account"].as_str().unwrap(), fixture["mailbox"].as_str().unwrap(),
        ).unwrap();
        let mut runner = FakeRunner {config:&config, calls:vec![], failure:None};
        let mut decoder = CanonicalHimalayaDecoder;
        let result = NativeHimalayaRead::from_existing_binding(Some(&mut runner), Some(&mut decoder))
            .unwrap().poll(request(), || Duration::ZERO).unwrap();
        let calls: Vec<Vec<String>> = serde_json::from_value(fixture["calls"].clone()).unwrap();
        assert_eq!(runner.calls, calls);
        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[0].message_id, "fixture-1");
        assert_eq!(result.messages[1].message_id, "fixture-9");
    }

    #[test]
    fn pinned_default_selector_cannot_be_a_literal_configured_account() {
        assert!(ConfiguredHimalayaProcess::from_existing_config("default", "Inbox").is_err());
        for alias in ["Default", "DEFAULT", "default-1", "fixture"] {
            assert!(ConfiguredHimalayaProcess::from_existing_config(alias, "Inbox").is_ok());
        }
    }

    #[test]
    fn exact_sanitized_failure_and_legacy_alias_validation() {
        let fixture: Value = serde_json::from_str(include_str!("../tests/fixtures/himalaya_read_process_v1.json")).unwrap();
        for row in fixture["aliases"].as_array().unwrap() {
            assert_eq!(ConfiguredHimalayaProcess::from_existing_config(row["value"].as_str().unwrap(), "Inbox").is_ok(),
                row["valid"].as_bool().unwrap());
        }
        let config = ConfiguredHimalayaProcess::from_existing_config("fixture", "Inbox").unwrap();
        let failures = [Failure::Timeout, Failure::SpawnError, Failure::NonzeroExit(-15),
            Failure::InvalidResponse];
        for (row, failure) in fixture["failure_messages"].as_array().unwrap().iter().zip(failures) {
            let mut runner = FakeRunner {config:&config, calls:vec![], failure:Some(failure)};
            let mut decoder = CanonicalHimalayaDecoder;
            let got = NativeHimalayaRead::from_existing_binding(Some(&mut runner), Some(&mut decoder))
                .unwrap().poll(request(), || Duration::ZERO);
            let Err(GmailSdkPollError::Poll(GmailPollError::Effect(error @ HimalayaReadError::Command { .. }))) = got
            else { panic!("expected command failure") };
            assert_eq!(error.to_string(), row.as_str().unwrap());
            assert_eq!(runner.calls.len(), 1);
        }
    }

    #[test]
    fn bounded_capture_and_signal_exit_are_not_partial_success() {
        let mut bytes = vec![0; MAX_STDOUT - 1];
        assert_eq!(append_bounded(&mut bytes, b"a"), Ok(()));
        assert_eq!(append_bounded(&mut bytes, b"b"), Err(Failure::InvalidResponse));
        assert_eq!(bytes.len(), MAX_STDOUT);
        assert_eq!(successful_status(ExitStatus::from_raw(0)), Ok(()));
        assert_eq!(successful_status(ExitStatus::from_raw(7 << 8)), Err(Failure::NonzeroExit(7)));
        assert_eq!(successful_status(ExitStatus::from_raw(15)), Err(Failure::NonzeroExit(-15)));
    }
}

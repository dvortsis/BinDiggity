use super::{MediaInput, START_TIMEOUT, before_deadline};
use crate::worker_broker::platform::{Launcher, Process};
use crate::worker_broker::status;
use serde_json::Value;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::FromRawFd;
use std::path::Path;
use std::process::{ChildStdout, Stdio};

/// Starts tools through the media worker, which confines itself and then becomes the tool.
pub(super) struct Runner(Launcher);

/// A sealed, anonymous copy of the bytes that can be opened and seeked like a file.
fn memory_file(bytes: &[u8]) -> io::Result<File> {
    // SAFETY: the name is NUL-terminated; on success this owns the new descriptor.
    let mut file = unsafe {
        let fd = libc::memfd_create(
            c"media".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        File::from_raw_fd(fd)
    };
    file.write_all(bytes)?;
    let seals = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
    // SAFETY: scalar arguments on a descriptor owned by `file`.
    if unsafe {
        libc::fcntl(
            std::os::fd::AsRawFd::as_raw_fd(&file),
            libc::F_ADD_SEALS,
            seals,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

impl Runner {
    pub(super) fn new(worker: &Path, _scratch: &Path) -> io::Result<Self> {
        Ok(Self(Launcher::new(worker.canonicalize()?)?))
    }

    pub(super) fn start(
        &self,
        tool: &Path,
        job: &Value,
        input: Option<&MediaInput>,
    ) -> io::Result<(Process, ChildStdout)> {
        let input = match input {
            None => Stdio::null(),
            Some(MediaInput::Memory(bytes)) => memory_file(bytes)?.into(),
            Some(MediaInput::File(file)) => file.try_clone()?.into(),
        };
        let (process, mut output) = self.0.tool(tool, job, input)?;
        before_deadline(process, START_TIMEOUT, move || {
            status(&mut output, "SANDBOX_READY")?;
            Ok(output)
        })
    }
}

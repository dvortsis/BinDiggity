use super::MediaInput;
use crate::worker_broker::platform::{Limits, Process, start_confined};
use bindiggity_video_job::{Job, MEMORY_BYTES};
use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::{self, PipeReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, ReOpenFile,
};

/// Files from memory that are kept on disk for the next seek. As many as can play at once, and
/// two whose thumbnail is made.
const MAX_COPIES: usize = 4;
const COPY_PREFIX: &str = "video-";

/// Starts the tools themselves in the sandbox, because a Windows process cannot become another.
pub(super) struct Runner {
    scratch: PathBuf,
    copies: Mutex<Vec<(Weak<Vec<u8>>, File)>>,
}

/// The same file for one more process. A duplicated handle would share its position with the
/// other processes that read the file.
fn reopen(file: &File) -> io::Result<File> {
    // SAFETY: the handle is valid for the call; on success this owns the new one.
    unsafe {
        let handle = ReOpenFile(
            file.as_raw_handle(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            0,
        );
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_handle(handle))
    }
}

/// Written so that `CommandLineToArgvW` and the C runtime read back exactly these arguments.
fn command_line(name: &str, arguments: &[String]) -> String {
    let mut line = name.to_owned();
    for argument in arguments {
        line.push_str(" \"");
        let mut backslashes = 0;
        for c in argument.chars() {
            // Backslashes are only special in front of a quotation mark.
            if c == '"' {
                line.extend(std::iter::repeat_n('\\', backslashes + 1));
            }
            backslashes = if c == '\\' { backslashes + 1 } else { 0 };
            line.push(c);
        }
        line.extend(std::iter::repeat_n('\\', backslashes));
        line.push('"');
    }
    line
}

impl Runner {
    pub(super) fn new(_worker: &Path, scratch: &Path) -> io::Result<Self> {
        // Windows deletes the copies when this process ends, but not when the power fails.
        for entry in std::fs::read_dir(scratch)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(COPY_PREFIX) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(Self {
            scratch: scratch.to_owned(),
            copies: Mutex::default(),
        })
    }

    /// A running process keeps its own copy until it ends.
    pub(super) fn drop_unused_copies(&self) {
        let mut copies = self.copies.lock().unwrap_or_else(|e| e.into_inner());
        copies.retain(|(source, _)| source.strong_count() > 0);
    }

    /// Writes the bytes to a file that only this process can find, once for all jobs on them.
    fn on_disk(&self, bytes: &Arc<Vec<u8>>) -> io::Result<File> {
        let mut copies = self.copies.lock().unwrap_or_else(|e| e.into_inner());
        copies.retain(|(source, _)| source.strong_count() > 0);
        if let Some((_, copy)) = copies
            .iter()
            .find(|(source, _)| source.as_ptr() == Arc::as_ptr(bytes))
        {
            return reopen(copy);
        }
        let name = format!("{COPY_PREFIX}{}.tmp", uuid::Uuid::new_v4());
        let mut copy = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .attributes(FILE_ATTRIBUTE_TEMPORARY)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(self.scratch.join(name))?;
        copy.write_all(bytes)?;
        let input = reopen(&copy)?;
        if copies.len() == MAX_COPIES {
            copies.remove(0);
        }
        copies.push((Arc::downgrade(bytes), copy));
        Ok(input)
    }

    pub(super) fn start(
        &self,
        tool: &Path,
        job: &Value,
        input: Option<&MediaInput>,
    ) -> io::Result<(Process, PipeReader)> {
        let job: Job = serde_json::from_value(job.clone())?;
        let input = match input {
            None => File::open("NUL")?,
            Some(MediaInput::Memory(bytes)) => self.on_disk(bytes)?,
            Some(MediaInput::File(file)) => reopen(file)?,
        };
        start_confined(
            tool,
            &command_line("tool", &job.arguments()),
            input.into(),
            Limits {
                cpu_seconds: job.cpu_seconds(),
                memory_bytes: MEMORY_BYTES as usize,
            },
            |_| Ok(()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Seek};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

    #[test]
    fn windows_reads_back_the_same_arguments() {
        let arguments = [
            "scale=-2:min(720\\,trunc(ih/2)*2)",
            "",
            "two words",
            "ends with \\",
            "a \"quoted\" part",
            "\\\"",
            "%PATH% ^ & | *.*",
        ]
        .map(str::to_owned);
        let line = command_line("tool", &arguments);
        let line: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
        // SAFETY: the line is NUL-terminated, and the returned strings are read before the free.
        let read: Vec<String> = unsafe {
            let mut count = 0;
            let list = CommandLineToArgvW(line.as_ptr(), &mut count);
            assert!(!list.is_null());
            let read = (0..count as usize)
                .map(|index| {
                    let text = *list.add(index);
                    let length = (0..).take_while(|at| *text.add(*at) != 0).count();
                    String::from_utf16(std::slice::from_raw_parts(text, length)).unwrap()
                })
                .collect();
            LocalFree(list.cast());
            read
        };
        assert_eq!(read[0], "tool");
        assert_eq!(read[1..], arguments);
    }

    #[test]
    fn a_file_from_memory_is_written_once_and_leaves_nothing_behind() {
        let scratch =
            std::env::temp_dir().join(format!("bindiggity-copies-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&scratch).unwrap();
        std::fs::write(scratch.join("video-left.tmp"), b"after a power failure").unwrap();
        std::fs::write(scratch.join("other"), b"not ours").unwrap();
        let files = || std::fs::read_dir(&scratch).unwrap().count();
        let runner = Runner::new(Path::new(""), &scratch).unwrap();
        assert_eq!(files(), 1);

        let bytes = Arc::new(b"0123456789".to_vec());
        let mut first = runner.on_disk(&bytes).unwrap();
        let mut second = runner.on_disk(&bytes).unwrap();
        assert_eq!(files(), 2);
        let mut start = [0; 4];
        first.read_exact(&mut start).unwrap();
        // Each process has its own position.
        assert_eq!(second.stream_position().unwrap(), 0);
        let mut all = Vec::new();
        second.read_to_end(&mut all).unwrap();
        assert_eq!(all, *bytes);
        assert!(first.write_all(b"x").is_err());
        drop((first, second));

        let others: Vec<_> = (0..3u8).map(|n| Arc::new(vec![n])).collect();
        for other in &others {
            runner.on_disk(other).unwrap();
        }
        assert_eq!(files(), 1 + MAX_COPIES);
        drop(others);
        runner.drop_unused_copies();
        assert_eq!(files(), 2);
        runner.on_disk(&bytes).unwrap();
        assert_eq!(files(), 2);
        drop(runner);
        assert_eq!(files(), 1);
        std::fs::remove_dir_all(scratch).unwrap();
    }
}

//! Where log lines go: standard error for the console application, files for the app window.
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

const FILES: usize = 5;
const FILE_BYTES: u64 = 5 * 1000 * 1000;

/// Structured logs to stderr. `BINDIGGITY_LOG` takes a level (`warn`, `info`,
/// `debug`) or a full `tracing` filter directive; the default is `info`.
pub fn to_stderr() {
    start(io::stderr);
}

/// The same logs to `folder`, for an application without a console. Panics are logged too,
/// but only where they happened, because their text can name a file or a subject.
pub fn to_files(folder: &Path) -> io::Result<()> {
    start(Mutex::new(LogFiles::open(folder, FILE_BYTES)?));
    std::panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        tracing::error!(place = place.as_deref().unwrap_or("unknown"), "panicked");
    }));
    Ok(())
}

fn start(writer: impl for<'w> MakeWriter<'w> + Send + Sync + 'static) {
    let filter = env::var("BINDIGGITY_LOG")
        .ok()
        .and_then(|value| EnvFilter::try_new(value).ok())
        .unwrap_or_else(|| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .try_init();
}

/// `bindiggity.log`, and the older `bindiggity.1.log` to `bindiggity.4.log`.
struct LogFiles {
    folder: PathBuf,
    limit: u64,
    file: File,
    written: u64,
    /// Another program holds a file, so the current one goes on up to this size.
    retry_at: u64,
}

fn path(folder: &Path, age: usize) -> PathBuf {
    folder.join(match age {
        0 => "bindiggity.log".into(),
        _ => format!("bindiggity.{age}.log"),
    })
}

fn append(folder: &Path) -> io::Result<File> {
    File::options()
        .create(true)
        .append(true)
        .open(path(folder, 0))
}

impl LogFiles {
    fn open(folder: &Path, limit: u64) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let file = append(folder)?;
        Ok(Self {
            folder: folder.to_owned(),
            limit,
            written: file.metadata()?.len(),
            retry_at: limit,
            file,
        })
    }

    /// If another program holds one of the files, logging goes on in the current file.
    fn rotate(&mut self) -> io::Result<()> {
        for age in (0..FILES - 1).rev() {
            match fs::rename(path(&self.folder, age), path(&self.folder, age + 1)) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => {
                    self.retry_at = self.written + self.limit / 10;
                    let kind = err.kind();
                    writeln!(
                        self.file,
                        "WARN a log file is in use, so this one goes on: {kind}"
                    )?;
                    return Ok(());
                }
                _ => {}
            }
        }
        self.file = append(&self.folder)?;
        (self.written, self.retry_at) = (0, self.limit);
        Ok(())
    }
}

impl Write for LogFiles {
    /// Called once for each log line.
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if self.written > 0 && self.written + line.len() as u64 > self.retry_at {
            self.rotate()?;
        }
        self.file.write_all(line)?;
        self.written += line.len() as u64;
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_files_rotate_and_the_oldest_goes() {
        let folder = env::temp_dir().join(format!("bindiggity-logs-{}", uuid::Uuid::new_v4()));
        let read = |age| fs::read_to_string(path(&folder, age)).unwrap();
        let mut logs = LogFiles::open(&folder, 20).unwrap();
        logs.write_all(b"line 0\n").unwrap();
        drop(logs);
        // A new start continues the file.
        let mut logs = LogFiles::open(&folder, 20).unwrap();
        for line in 1..14 {
            logs.write_all(format!("line {line}\n").as_bytes()).unwrap();
        }
        assert_eq!(read(0), "line 12\nline 13\n");
        assert_eq!(read(1), "line 10\nline 11\n");
        assert_eq!(read(4), "line 4\nline 5\n");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), FILES);
        // A line over the limit still gets written, whole and in a file of its own.
        logs.write_all(&[b'x'; 50]).unwrap();
        logs.write_all(b"after\n").unwrap();
        assert_eq!((read(1).len(), read(0).as_str()), (50, "after\n"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_in_the_way_does_not_stop_the_log_or_its_count() {
        let folder = env::temp_dir().join(format!("bindiggity-logs-{}", uuid::Uuid::new_v4()));
        let mut logs = LogFiles::open(&folder, 100).unwrap();
        for age in 1..FILES {
            fs::create_dir_all(path(&folder, age).join("in the way")).unwrap();
        }
        for _ in 0..12 {
            logs.write_all(b"123456789\n").unwrap();
        }
        let long = fs::read_to_string(path(&folder, 0)).unwrap();
        assert!(long.contains("a log file is in use"), "{long}");
        assert!(logs.written >= 120, "{}", logs.written);
        for age in 1..FILES {
            fs::remove_dir_all(path(&folder, age)).unwrap();
        }
        logs.write_all(b"123456789\n").unwrap();
        logs.write_all(b"123456789\n").unwrap();
        assert!(fs::metadata(path(&folder, 0)).unwrap().len() <= 20);
        fs::remove_dir_all(folder).unwrap();
    }
}

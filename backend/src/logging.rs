use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing_subscriber::fmt::MakeWriter;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TAIL_READ_BYTES: u64 = 64 * 1024;

struct RotatingState {
    path: PathBuf,
    file: Option<File>,
    size: u64,
}

impl RotatingState {
    fn open(path: PathBuf) -> Self {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok();
        Self { path, file, size }
    }

    fn write_bytes(&mut self, buf: &[u8]) {
        if self.file.is_none() {
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
            self.size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        }

        if self.size + buf.len() as u64 > MAX_LOG_BYTES {
            self.rotate();
        }

        if let Some(file) = self.file.as_mut() {
            if file.write_all(buf).is_ok() {
                self.size += buf.len() as u64;
            }
        }
    }

    fn rotate(&mut self) {
        self.file.take();
        let backup = backup_path(&self.path);
        let _ = std::fs::remove_file(&backup);
        let _ = std::fs::rename(&self.path, &backup);
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)
            .ok();
        self.size = 0;
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

#[derive(Clone)]
struct DualMakeWriter {
    state: Arc<Mutex<RotatingState>>,
}

struct DualWriter {
    state: Arc<Mutex<RotatingState>>,
}

impl Write for DualWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stdout().write_all(buf);
        if let Ok(mut guard) = self.state.lock() {
            guard.write_bytes(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stdout().flush();
        if let Ok(mut guard) = self.state.lock() {
            if let Some(file) = guard.file.as_mut() {
                let _ = file.flush();
            }
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for DualMakeWriter {
    type Writer = DualWriter;

    fn make_writer(&'a self) -> Self::Writer {
        DualWriter {
            state: self.state.clone(),
        }
    }
}

pub fn init_logging(log_path: PathBuf) {
    let state = Arc::new(Mutex::new(RotatingState::open(log_path)));
    let make_writer = DualMakeWriter { state };

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "spicetify_uncensor=info".into()),
        )
        .with_ansi(false)
        .with_writer(make_writer)
        .init();
}

pub fn read_log_tail(path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    let len = meta.len();
    let offset = len.saturating_sub(MAX_TAIL_READ_BYTES);
    if offset > 0 && file.seek(SeekFrom::Start(offset)).is_err() {
        return Vec::new();
    }

    let mut raw = Vec::new();
    if file.read_to_end(&mut raw).is_err() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&raw);
    let mut lines: Vec<&str> = text.lines().collect();
    if offset > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let keep = max_lines.clamp(1, 1000);
    let start = lines.len().saturating_sub(keep);
    lines[start..].iter().map(|s| (*s).to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_oversized_log_and_reads_tail() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_log_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("uncensor.log");

        {
            let mut state = RotatingState::open(path.clone());
            let big = vec![b'a'; (MAX_LOG_BYTES as usize) + 16];
            state.write_bytes(&big);
            state.write_bytes(b"line-1\nline-2\nline-3\n");
        }

        assert!(backup_path(&path).is_file());
        let tail = read_log_tail(&path, 2);
        assert_eq!(tail, vec!["line-2".to_string(), "line-3".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

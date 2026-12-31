use std::fs::{self, File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::domain::ports::{InstanceGuard, InstanceLock};

const TAKE_OVER_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_millis(50);

pub struct FileInstanceLock {
    path: PathBuf,
}

impl FileInstanceLock {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Default for FileInstanceLock {
    fn default() -> Self {
        let home = std::env::var("HOME").expect("HOME not set");
        Self::new(PathBuf::from(home).join("Library/Application Support/caffeine/lock"))
    }
}

struct FileInstanceGuard {
    _file: File,
}

impl InstanceGuard for FileInstanceGuard {}

fn holder_pid(path: &Path) -> Option<libc::pid_t> {
    fs::read_to_string(path)
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|pid| *pid > 1)
}

impl InstanceLock for FileInstanceLock {
    fn take_over(&self) -> Result<Box<dyn InstanceGuard>, String> {
        let fail = |e: std::io::Error| format!("instance lock {}: {e}", self.path.display());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(fail)?;
        }
        let mut file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.path)
            .map_err(fail)?;

        let deadline = Instant::now() + TAKE_OVER_TIMEOUT;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    if let Some(pid) = holder_pid(&self.path) {
                        unsafe { libc::kill(pid, libc::SIGTERM) };
                    }
                    thread::sleep(RETRY_DELAY);
                }
                Err(TryLockError::WouldBlock) => {
                    return Err("another caffeine instance did not exit".into());
                }
                Err(TryLockError::Error(e)) => return Err(fail(e)),
            }
        }

        file.set_len(0).map_err(fail)?;
        write!(file, "{}", std::process::id()).map_err(fail)?;
        Ok(Box::new(FileInstanceGuard { _file: file }))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;

    use super::*;

    #[test]
    fn terminates_the_running_instance_and_takes_its_lock() {
        let path = std::env::temp_dir().join(format!("caffeine-lock-{}", std::process::id()));
        let held = File::create(&path).unwrap();
        held.try_lock().unwrap();
        let mut holder = Command::new("sleep").arg("30").stdin(held).spawn().unwrap();
        fs::write(&path, holder.id().to_string()).unwrap();

        let guard = FileInstanceLock::new(path.clone()).take_over().unwrap();

        assert_eq!(holder.wait().unwrap().signal(), Some(libc::SIGTERM));
        assert_eq!(holder_pid(&path), Some(std::process::id() as libc::pid_t));
        assert!(File::open(&path).unwrap().try_lock().is_err());
        drop(guard);
        assert!(File::open(&path).unwrap().try_lock().is_ok());
        fs::remove_file(path).unwrap();
    }
}

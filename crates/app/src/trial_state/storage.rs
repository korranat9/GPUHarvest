use super::{Run, View};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Action {
    Status,
    Pause,
    Resume,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub struct State {
    path: PathBuf,
    uid: u32,
}

impl State {
    #[cfg(all(test, feature = "miner-bench"))]
    pub(crate) fn isolated(dir: &tempfile::TempDir) -> Result<Self> {
        Ok(Self {
            path: dir.path().join("cuda"),
            uid: dir.path().metadata()?.uid(),
        })
    }

    pub fn local() -> Result<Self> {
        let status = fs::read_to_string("/proc/self/status")?;
        let uid = status
            .lines()
            .find_map(|line| line.strip_prefix("Uid:"))
            .and_then(|v| v.split_whitespace().nth(1))
            .context("unknown effective UID")?
            .parse()?;
        ensure!(uid != 0, "run as an unprivileged user");
        let root = env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/state")))
            .context("set HOME or XDG_STATE_HOME")?;
        ensure!(root.is_absolute(), "state path must be absolute");
        Ok(Self {
            path: root.join("gpuharvest/cuda"),
            uid,
        })
    }

    fn check_directory(&self) -> Result<()> {
        let meta = self.path.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.uid() == self.uid && meta.mode() & 0o077 == 0,
            "CUDA state requires a private directory owned by this user"
        );
        Ok(())
    }

    fn open(&self) -> Result<File> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.path)?;
        self.check_directory()?;
        Ok(File::open(&self.path)?)
    }

    fn paused(&self) -> Result<bool> {
        match self.path.join("paused").symlink_metadata() {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    #[cfg(any(test, feature = "cuda-trial", feature = "miner-bench"))]
    pub fn check_enabled(&self) -> Result<()> {
        self.check_directory()?;
        ensure!(!self.paused()?, "CUDA trial paused");
        Ok(())
    }

    #[cfg(any(test, feature = "cuda-trial", feature = "miner-bench"))]
    pub fn acquire(&self) -> Result<File> {
        let dir = self.open()?;
        dir.try_lock().context("another CUDA trial is active")?;
        self.check_enabled()?;
        Ok(dir)
    }

    pub fn control(&self, action: Action) -> Result<View> {
        if matches!(action, Action::Status) {
            return self.read();
        }
        let dir = self.open()?;
        let marker = self.path.join("paused");
        match action {
            Action::Pause => match fs::create_dir(marker) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                result => result?,
            },
            Action::Resume => {
                // A pause must stay visible until the supervisor drops its lock.
                dir.try_lock()
                    .context("wait for the CUDA trial to stop before resuming")?;
                match fs::remove_dir(marker) {
                    Err(e) if e.kind() == ErrorKind::NotFound => (),
                    result => result?,
                }
            }
            Action::Status => unreachable!(),
        }
        dir.sync_all()?;
        self.read()
    }

    #[cfg(any(test, feature = "cuda-trial"))]
    pub fn publish(&self, run: &mut Run) -> Result<()> {
        run.updated_ms = now_ms();
        let mut temp = tempfile::NamedTempFile::new_in(&self.path)?;
        serde_json::to_writer(&mut temp, run)?;
        temp.persist(self.path.join("latest.json"))?;
        Ok(())
    }

    pub fn read(&self) -> Result<View> {
        if !self.path.try_exists()? {
            return Ok(View::default());
        }
        self.check_directory()?;
        let path = self.path.join("latest.json");
        let last = match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            meta => {
                let meta = meta?;
                ensure!(
                    meta.is_file() && meta.uid() == self.uid && meta.len() < 16384,
                    "invalid CUDA report"
                );
                let run: Run = serde_json::from_reader(File::open(path)?.take(16384))?;
                ensure!(run.stages.len() <= 3, "unexpected stage count");
                Some(run.observed(now_ms()))
            }
        };
        Ok(View {
            paused: self.paused()?,
            last,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_survives_reopening_and_cannot_be_cleared_mid_run() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let open = || State {
            path: dir.path().join("cuda"),
            uid: dir.path().metadata().unwrap().uid(),
        };
        let state = open();
        assert!(!state.read()?.paused);
        let lock = state.acquire()?;
        assert!(open().acquire().is_err());
        assert!(open().control(Action::Pause)?.paused);
        assert!(state.check_enabled().is_err());
        assert!(open().control(Action::Resume).is_err());
        drop(lock);
        assert!(open().acquire().is_err());
        assert!(!open().control(Action::Resume)?.paused);
        let _again = open().acquire()?;
        Ok(())
    }

    #[test]
    fn only_read_bounded_regular_reports_in_private_directories() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = State {
            path: dir.path().join("cuda"),
            uid: dir.path().metadata()?.uid(),
        };
        let _lock = state.acquire()?;
        state.publish(&mut Run::start(now_ms()))?;
        assert!(state.read()?.last.is_some());
        let path = state.path.join("latest.json");
        fs::write(&path, vec![b' '; 16385])?;
        assert!(state.read().is_err());
        fs::remove_file(&path)?;
        std::os::unix::fs::symlink("/dev/null", path)?;
        assert!(state.read().is_err());
        Ok(())
    }
}

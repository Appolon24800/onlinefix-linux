use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};

use crate::runner::LaunchSpec;

pub fn log_directory(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("logs")
}

pub fn new_log_path(config_path: &Path, game_name: &str, now: u64) -> Result<PathBuf> {
    let directory = log_directory(config_path);
    fs::create_dir_all(&directory).with_context(|| format!("creating {}", directory.display()))?;
    let name = crate::model::safe_file_name(game_name);
    Ok(directory.join(format!("{name}-{now}.log")))
}

pub fn run_and_capture(mut child: Child, spec: &LaunchSpec, path: &Path) -> Result<ExitStatus> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(path)
        .with_context(|| format!("creating {}", path.display()))?;
    let file = Arc::new(Mutex::new(file));
    write_line(&file, &format!("$ {}", spec.command_line()))?;
    write_line(&file, &format!("cwd: {}", spec.cwd.display()))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_file = Arc::clone(&file);
    let stderr_file = Arc::clone(&file);
    let stdout_thread = std::thread::spawn(move || capture_stream(stdout, "OUT", stdout_file));
    let stderr_thread = std::thread::spawn(move || capture_stream(stderr, "ERR", stderr_file));
    let status = child.wait().context("waiting for game process")?;
    stdout_thread
        .join()
        .map_err(|_| anyhow::anyhow!("stdout capture thread panicked"))??;
    stderr_thread
        .join()
        .map_err(|_| anyhow::anyhow!("stderr capture thread panicked"))??;
    write_line(&file, &format!("exit: {status}"))?;
    Ok(status)
}

fn capture_stream(
    stream: Option<impl std::io::Read>,
    label: &str,
    file: Arc<Mutex<File>>,
) -> Result<()> {
    let Some(stream) = stream else {
        return Ok(());
    };
    for line in BufReader::new(stream).lines() {
        let line = line?;
        write_line(&file, &format!("{label}: {line}"))?;
    }
    Ok(())
}

fn write_line(file: &Arc<Mutex<File>>, line: &str) -> Result<()> {
    let mut file = file
        .lock()
        .map_err(|_| anyhow::anyhow!("log file lock poisoned"))?;
    writeln!(file, "{line}")?;
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::LaunchSpec;
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::path::PathBuf;
    use tempfile::tempdir;

    #[test]
    fn captures_stdout_and_stderr_in_a_game_log() {
        let directory = tempdir().unwrap();
        let spec = LaunchSpec {
            program: PathBuf::from("sh"),
            args: vec![
                OsString::from("-c"),
                OsString::from("printf out; printf err >&2"),
            ],
            cwd: directory.path().to_path_buf(),
            environment: BTreeMap::new(),
        };
        let child = crate::runner::start(&spec).unwrap();
        let log = directory.path().join("game.log");
        let status = run_and_capture(child, &spec, &log).unwrap();
        assert!(status.success());
        let contents = fs::read_to_string(log).unwrap();
        assert!(contents.contains("OUT: out"));
        assert!(contents.contains("ERR: err"));
    }
}

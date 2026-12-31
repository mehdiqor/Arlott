use command_group::{AsyncCommandGroup, AsyncGroupChild};
use std::{
    ffi::OsStr,
    io,
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{ChildStdin, ChildStdout, Command},
    time::sleep,
};
use tokio_util::sync::CancellationToken;

const STREAM_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("Git operation was cancelled")]
    Cancelled,
    #[error("Git operation timed out")]
    TimedOut,
    #[error("Git output exceeded its limit")]
    OutputLimit,
    #[error("could not start Git: {0}")]
    Spawn(io::Error),
    #[error("Git process I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("Git exited with {status}")]
    Failed {
        status: ExitStatus,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
}

pub(crate) struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn checked(self) -> Result<Vec<u8>, ProcessError> {
        if self.status.success() {
            Ok(self.stdout)
        } else {
            Err(self.into_failure())
        }
    }

    pub fn into_failure(self) -> ProcessError {
        ProcessError::Failed {
            status: self.status,
            stdout: self.stdout,
            stderr: self.stderr,
        }
    }
}

struct RunningChild(Option<AsyncGroupChild>);

impl Drop for RunningChild {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.start_kill();
        }
    }
}

pub(crate) async fn run_env(
    executable: &OsStr,
    directory: &Path,
    args: &[&OsStr],
    env: &[(&OsStr, &OsStr)],
    input: Option<&[u8]>,
    timeout: Duration,
    cancellation: &CancellationToken,
) -> Result<Output, ProcessError> {
    run_env_bounded(
        executable,
        directory,
        args,
        env,
        input,
        timeout,
        cancellation,
        STREAM_LIMIT,
    )
    .await
}

pub(crate) async fn run_with_stdout_limit(
    executable: &OsStr,
    directory: &Path,
    args: &[&OsStr],
    input: Option<&[u8]>,
    timeout: Duration,
    cancellation: &CancellationToken,
    stdout_limit: usize,
) -> Result<Output, ProcessError> {
    run_env_bounded(
        executable,
        directory,
        args,
        &[],
        input,
        timeout,
        cancellation,
        stdout_limit,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_env_bounded(
    executable: &OsStr,
    directory: &Path,
    args: &[&OsStr],
    env: &[(&OsStr, &OsStr)],
    input: Option<&[u8]>,
    timeout: Duration,
    cancellation: &CancellationToken,
    stdout_limit: usize,
) -> Result<Output, ProcessError> {
    let (status, stdout, stderr) = run_with_env(
        executable,
        directory,
        args,
        env,
        input.is_some(),
        timeout,
        cancellation,
        async |stdin, stdout| {
            let (stdout, ()) = tokio::try_join!(drain_limit(stdout, stdout_limit), async {
                if let Some(input) = input {
                    let mut stdin = stdin.ok_or_else(|| io::Error::other("missing stdin pipe"))?;
                    stdin.write_all(input).await?;
                }
                Ok(())
            },)?;
            Ok::<_, ProcessError>(stdout)
        },
    )
    .await?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub(crate) async fn run_with<T, E>(
    executable: &OsStr,
    directory: &Path,
    args: &[&OsStr],
    pipe_input: bool,
    timeout: Duration,
    cancellation: &CancellationToken,
    exchange: impl for<'a> AsyncFnOnce(Option<ChildStdin>, &'a mut ChildStdout) -> Result<T, E>,
) -> Result<(ExitStatus, T, Vec<u8>), E>
where
    E: From<ProcessError>,
{
    run_with_env(
        executable,
        directory,
        args,
        &[],
        pipe_input,
        timeout,
        cancellation,
        exchange,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_with_env<T, E>(
    executable: &OsStr,
    directory: &Path,
    args: &[&OsStr],
    env: &[(&OsStr, &OsStr)],
    pipe_input: bool,
    timeout: Duration,
    cancellation: &CancellationToken,
    exchange: impl for<'a> AsyncFnOnce(Option<ChildStdin>, &'a mut ChildStdout) -> Result<T, E>,
) -> Result<(ExitStatus, T, Vec<u8>), E>
where
    E: From<ProcessError>,
{
    if cancellation.is_cancelled() {
        return Err(ProcessError::Cancelled.into());
    }

    let mut command = Command::new(executable);
    command
        .args(args)
        .current_dir(dunce::simplified(directory))
        .stdin(if pipe_input {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, _) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if upper.starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    for (name, value) in env {
        command.env(name, value);
    }

    command.kill_on_drop(true);
    let child = command
        .group()
        .kill_on_drop(true)
        .spawn()
        .map_err(ProcessError::Spawn)?;
    let mut running = RunningChild(Some(child));
    let child = running
        .0
        .as_mut()
        .ok_or_else(|| ProcessError::Io(io::Error::other("missing child process")))?;
    let stdin = child.inner().stdin.take();
    let mut stdout = child
        .inner()
        .stdout
        .take()
        .ok_or_else(|| ProcessError::Io(io::Error::other("missing stdout pipe")))?;
    let mut stderr = child
        .inner()
        .stderr
        .take()
        .ok_or_else(|| ProcessError::Io(io::Error::other("missing stderr pipe")))?;

    let result = tokio::select! {
        biased;
        () = cancellation.cancelled() => Err(ProcessError::Cancelled.into()),
        () = sleep(timeout) => Err(ProcessError::TimedOut.into()),
        output = async {
            let (status, value, stderr) = tokio::try_join!(
                async { child.wait().await.map_err(|error| ProcessError::Io(error).into()) },
                exchange(stdin, &mut stdout),
                async { drain(&mut stderr).await.map_err(Into::into) },
            )?;
            Ok((status, value, stderr))
        } => output,
    };

    if result.is_err() {
        match child.start_kill() {
            Ok(()) => {}
            Err(error)
                if error.kind() == io::ErrorKind::InvalidInput
                    || error.kind() == io::ErrorKind::NotFound
                    || (cfg!(unix) && error.raw_os_error() == Some(3)) => {}
            Err(error) => return Err(ProcessError::Io(error).into()),
        }
        child.wait().await.map_err(ProcessError::Io)?;
    }
    running.0.take();
    result
}

async fn drain(pipe: impl AsyncRead + Unpin) -> Result<Vec<u8>, ProcessError> {
    drain_limit(pipe, STREAM_LIMIT).await
}

async fn drain_limit(
    mut pipe: impl AsyncRead + Unpin,
    limit: usize,
) -> Result<Vec<u8>, ProcessError> {
    let mut bytes = Vec::new();
    (&mut pipe)
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > limit {
        return Err(ProcessError::OutputLimit);
    }
    Ok(bytes)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    async fn shell(
        cwd: &Path,
        script: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Output, ProcessError> {
        run_env(
            OsStr::new("/bin/sh"),
            cwd,
            &[OsStr::new("-c"), OsStr::new(script)],
            &[],
            None,
            timeout,
            cancel,
        )
        .await
    }

    #[tokio::test]
    async fn drains_both_streams_and_preserves_failed_output() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let output = shell(
            temp.path(),
            "head -c 131072 /dev/zero >&2; head -c 131072 /dev/zero; printf failure >&2; exit 42",
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .expect("run process");
        assert!(
            matches!(output.checked(), Err(ProcessError::Failed {status, stdout, stderr})
            if status.code() == Some(42) && stdout.len() == 131072 && stderr.ends_with(b"failure") && stderr.len() == 131079)
        );
    }

    #[tokio::test]
    async fn bounds_output() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let result = shell(
            temp.path(),
            "yes",
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await;
        assert!(
            matches!(result, Err(ProcessError::OutputLimit)),
            "{:?}",
            result.err()
        );
    }

    #[tokio::test]
    async fn cancels_running_process_group_and_times_out_descendants_holding_pipes() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let cancel = CancellationToken::new();
        let stopped = shell(temp.path(), "sleep 30", Duration::from_secs(10), &cancel);
        let cancellation = async {
            sleep(Duration::from_millis(100)).await;
            cancel.cancel();
        };
        let (result, ()) = tokio::join!(stopped, cancellation);
        assert!(matches!(result, Err(ProcessError::Cancelled)));

        let result = shell(
            temp.path(),
            "(sleep 1; touch escaped) & exit 0",
            Duration::from_millis(150),
            &CancellationToken::new(),
        )
        .await;
        assert!(matches!(result, Err(ProcessError::TimedOut)));
        sleep(Duration::from_secs(1)).await;
        assert!(!temp.path().join("escaped").exists());
    }
}

//! Windows equivalent of the launcher's Unix script process group.
use process_wrap::tokio::{ChildWrapper, CommandWrap, CreationFlags, JobObject, KillOnDrop};
use std::io;
use std::process::ExitStatus;
use tokio::process::{ChildStderr, ChildStdout, Command};

/// Keeps the kill-on-close job alive until the supervisor finishes draining.
pub(super) struct WindowsScriptJob {
    job: Box<dyn ChildWrapper>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

impl WindowsScriptJob {
    pub fn spawn(command: Command) -> io::Result<Self> {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // JobObject starts the child suspended and only resumes after assignment.
        // Never retry an assignment failure outside the job.
        let mut job = CommandWrap::from(command)
            .wrap(CreationFlags(CREATE_NO_WINDOW))
            .wrap(KillOnDrop)
            .wrap(JobObject)
            .spawn()?;
        Ok(Self {
            stdout: job.stdout().take(),
            stderr: job.stderr().take(),
            job,
        })
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        // Don't let descendants keep pipes open or outlive a successful leader.
        // Waiting on the outer wrapper first would wait for *them* to exit.
        let status = self.job.inner_mut().wait().await?;
        self.kill().await?;
        Ok(status)
    }

    pub async fn kill(&mut self) -> io::Result<()> {
        self.job.start_kill()?;
        self.job.wait().await?;
        Ok(())
    }
}

//! macOS `proc_pidinfo` + `kqueue(EVFILT_PROC)` process identity so PID reuse never targets an unrelated process.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pid: u32,
    start_sec: u64,
    start_usec: u64,
}

impl ProcessIdentity {
    pub fn capture(pid: u32) -> Result<Self> {
        ensure!(pid > 1, "Invalid capture process ID");
        let (start_sec, start_usec) =
            read_start_time(pid)?.context("Capture process exited during startup")?;
        Ok(Self {
            pid,
            start_sec,
            start_usec,
        })
    }

    #[cfg(test)]
    pub fn for_test(pid: u32) -> Self {
        Self {
            pid,
            start_sec: 0,
            start_usec: 0,
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn open(&self) -> Result<Option<ProcessHandle>> {
        ensure!(self.pid > 1, "Invalid capture process ID");
        let Some((sec, usec)) = read_start_time(self.pid)? else {
            return Ok(None);
        };
        if (sec, usec) != (self.start_sec, self.start_usec) {
            return Ok(None);
        }
        Ok(Some(ProcessHandle {
            pid: self.pid as libc::pid_t,
            start_sec: self.start_sec,
            start_usec: self.start_usec,
        }))
    }
}

fn read_start_time(pid: u32) -> Result<Option<(u64, u64)>> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let ret = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    if ret <= 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH)
            || unsafe { libc::kill(pid as libc::pid_t, 0) } != 0
        {
            return Ok(None);
        }
        return Err(err).context("proc_pidinfo failed");
    }
    Ok(Some((info.pbi_start_tvsec, info.pbi_start_tvusec)))
}

pub struct ProcessHandle {
    pid: libc::pid_t,
    start_sec: u64,
    start_usec: u64,
}

impl ProcessHandle {
    fn still_same_process(&self) -> bool {
        read_start_time(self.pid as u32)
            .ok()
            .flatten()
            .is_some_and(|t| t == (self.start_sec, self.start_usec))
    }

    pub fn signal(&self, signal: i32) -> Result<()> {
        if !self.still_same_process() {
            return Ok(());
        }
        let rc = unsafe { libc::kill(self.pid, signal) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                return Err(err).context("Cannot signal capture process");
            }
        }
        Ok(())
    }

    pub fn wait(&self, timeout_ms: i32) -> Result<()> {
        let kq = unsafe { libc::kqueue() };
        if kq < 0 {
            return Err(io::Error::last_os_error()).context("kqueue failed");
        }
        struct KqGuard(libc::c_int);
        impl Drop for KqGuard {
            fn drop(&mut self) {
                unsafe { libc::close(self.0) };
            }
        }
        let _guard = KqGuard(kq);

        let changelist = [libc::kevent {
            ident: self.pid as libc::uintptr_t,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        }];
        let reg = unsafe {
            libc::kevent(
                kq,
                changelist.as_ptr(),
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if reg < 0 {
            let err = io::Error::last_os_error();
            // ESRCH means the process exited before kqueue could attach.
            if err.raw_os_error() == Some(libc::ESRCH) || !self.still_same_process() {
                return Ok(());
            }
            return Err(err).context("Registering kqueue process exit watch");
        }

        if !self.still_same_process() {
            return Ok(());
        }

        let timeout = if timeout_ms >= 0 {
            Some(libc::timespec {
                tv_sec: (timeout_ms / 1000) as libc::time_t,
                tv_nsec: ((timeout_ms % 1000) as libc::c_long) * 1_000_000,
            })
        } else {
            None
        };
        let timeout_ptr = timeout.as_ref().map_or(std::ptr::null(), |t| t);
        let mut event: libc::kevent = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut event, 1, timeout_ptr) };
        if rc < 0 {
            return Err(io::Error::last_os_error()).context("Waiting for capture process");
        }
        ensure!(
            rc > 0,
            "Capture process has not exited; retaining session for a later stop attempt"
        );
        Ok(())
    }
}

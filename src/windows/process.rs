//! Windows `GetProcessTimes` + named stop-event process identity so PID reuse
//! never targets an unrelated process and workers shut down cleanly to flush media.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, STILL_ACTIVE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetExitCodeProcess, GetProcessTimes, INFINITE, OpenEventW,
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    SetEvent, TerminateProcess, WaitForSingleObject,
};

pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pid: u32,
    creation_time: u64,
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub(crate) fn stop_event_name(pid: u32) -> Vec<u16> {
    format!("Local\\hyshot-stop-{pid}\0")
        .encode_utf16()
        .collect()
}

/// Creates (or opens) the per-PID manual-reset stop event that `ProcessHandle::signal` triggers.
pub(crate) fn create_current_stop_event() -> Option<HANDLE> {
    let name = stop_event_name(std::process::id());
    let h = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
    (!h.is_null()).then_some(h)
}

pub(crate) fn is_stop_event_signaled(event: Option<HANDLE>) -> bool {
    let Some(h) = event else {
        return false;
    };
    unsafe { WaitForSingleObject(h, 0) == WAIT_OBJECT_0 }
}

fn read_creation_time(pid: u32) -> Result<Option<u64>> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return Ok(None);
    }
    let mut exit_code: u32 = 0;
    let exit_ok = unsafe { GetExitCodeProcess(handle, &raw mut exit_code) };
    if exit_ok != 0 && exit_code != STILL_ACTIVE as u32 {
        unsafe { CloseHandle(handle) };
        return Ok(None);
    }
    let mut creation = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = creation;
    let mut kernel = creation;
    let mut user = creation;
    let ok = unsafe {
        GetProcessTimes(
            handle,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        )
    };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return Ok(None);
    }
    Ok(Some(filetime_to_u64(creation)))
}

impl ProcessIdentity {
    pub fn capture(pid: u32) -> Result<Self> {
        ensure!(pid > 0, "Invalid capture process ID");
        let creation_time =
            read_creation_time(pid)?.context("Capture process exited during startup")?;
        Ok(Self { pid, creation_time })
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn for_test(pid: u32) -> Self {
        Self {
            pid,
            creation_time: 0,
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn open(&self) -> Result<Option<ProcessHandle>> {
        ensure!(self.pid > 0, "Invalid capture process ID");
        let Some(ct) = read_creation_time(self.pid)? else {
            return Ok(None);
        };
        if ct != self.creation_time {
            return Ok(None);
        }
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                self.pid,
            )
        };
        if handle.is_null() {
            return Ok(None);
        }
        Ok(Some(ProcessHandle {
            pid: self.pid,
            creation_time: self.creation_time,
            handle,
        }))
    }
}

pub struct ProcessHandle {
    pid: u32,
    creation_time: u64,
    handle: HANDLE,
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { CloseHandle(self.handle) };
        }
    }
}

impl ProcessHandle {
    fn still_same_process(&self) -> bool {
        read_creation_time(self.pid)
            .ok()
            .flatten()
            .is_some_and(|ct| ct == self.creation_time)
    }

    pub fn signal(&self, signal: i32) -> Result<()> {
        if !self.still_same_process() {
            return Ok(());
        }
        // Try cooperative named-event shutdown first so workers flush MP4/GIF/PNG cleanly.
        let name = stop_event_name(self.pid);
        let ev = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
        if !ev.is_null() {
            unsafe {
                SetEvent(ev);
                CloseHandle(ev);
            }
            if signal != 9 {
                return Ok(());
            }
        }
        // Fallback when target helper has no stop event (e.g. Control Pill or SIGKILL).
        unsafe {
            TerminateProcess(self.handle, 0);
        }
        Ok(())
    }

    pub fn wait(&self, timeout_ms: i32) -> Result<()> {
        let wait_ms = if timeout_ms < 0 {
            INFINITE
        } else {
            timeout_ms as u32
        };
        let rc = unsafe { WaitForSingleObject(self.handle, wait_ms) };
        ensure!(
            rc == WAIT_OBJECT_0,
            "Capture process has not exited; retaining session for a later stop attempt"
        );
        Ok(())
    }
}

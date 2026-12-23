//! Programs of this computer that go through the proxy although they were not
//! told to.

use std::sync::{MutexGuard, PoisonError, TryLockError};

use peekwire_capture::{Capture, GUEST_PREFIX, IS_SUPPORTED, Wanted};
use peekwire_platform::{Process, Program, find_processes, running_programs};
use serde::Serialize;

use crate::Session;

#[derive(Debug, Serialize)]
pub struct CaptureState {
    pub on: bool,
    /// Why it ended by itself.
    pub problem: Option<String>,
    /// Those that the user chose, by the names of their files.
    pub chosen: Vec<String>,
    /// Those that run now.
    pub running: Vec<Program>,
}

/// The process behind a connection that was redirected to us.
pub(super) fn find_process(guest: &str) -> Option<Process> {
    let pid = guest.strip_prefix(GUEST_PREFIX)?.parse().ok()?;
    find_processes(&[pid]).remove(&pid)
}

impl Session {
    pub const CAN_CAPTURE: bool = IS_SUPPORTED;

    fn helper(&self) -> MutexGuard<'_, Option<Capture>> {
        self.capture.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wanted(&self) -> Result<Wanted, String> {
        let addr = self.proxy_addr();
        let addr = addr.map_err(|error| format!("the proxy is not running: {error}"))?;
        Ok(Wanted {
            port: addr.port(),
            programs: self.settings().captured,
        })
    }

    pub fn capture(&self) -> CaptureState {
        CaptureState {
            on: self.is_capturing(),
            problem: self.capture_problem(),
            chosen: self.settings().captured,
            running: running_programs(),
        }
    }

    pub fn is_capturing(&self) -> bool {
        let helper = self.helper();
        helper.as_ref().is_some_and(|one| one.problem().is_none())
    }

    /// Why the capture ended by itself.
    fn capture_problem(&self) -> Option<String> {
        self.helper().as_ref()?.problem()
    }

    /// Windows asks the user for permission, so starting may take minutes.
    pub fn set_capture(&self, on: bool) -> Result<(), String> {
        if !on {
            *self.helper() = None;
            return Ok(());
        }
        let _starting = match self.starting_capture.try_lock() {
            Ok(starting) => starting,
            Err(TryLockError::Poisoned(starting)) => starting.into_inner(),
            Err(TryLockError::WouldBlock) => {
                return Err("Windows is already asking for your permission".to_owned());
            }
        };
        if self.is_capturing() {
            return Ok(());
        }
        let started = Capture::start(&self.dir, &self.wanted()?)?;
        *self.helper() = Some(started);
        // The choice may have changed meanwhile.
        self.update_capture()
    }

    /// Choose what to capture. Only new connections are affected.
    pub fn set_captured(&self, programs: Vec<String>) -> Result<(), String> {
        self.lock().settings.captured = programs;
        self.update_capture()?;
        self.save()
    }

    /// Tell the helper what changed.
    pub(super) fn update_capture(&self) -> Result<(), String> {
        if !self.is_capturing() {
            return Ok(());
        }
        let wanted = self.wanted()?;
        match self.helper().as_ref() {
            Some(helper) => helper.change(&wanted),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirected_connection_leads_to_its_process() {
        let me = std::process::id();
        let found = find_process(&format!("{GUEST_PREFIX}{me}")).unwrap();
        assert_eq!((found.pid, found.path), (me, std::env::current_exe().ok()));
        assert_eq!(find_process("emulator-5554/10143"), None);
        assert_eq!(find_process(GUEST_PREFIX), None);
    }

    #[test]
    fn the_choice_is_kept_while_nothing_is_captured() {
        let dir = tempfile::tempdir().unwrap();
        let session = Session::open(dir.path().to_owned()).unwrap();
        session.set_captured(vec!["Game.exe".to_owned()]).unwrap();
        let state = session.capture();
        assert!(!state.on && state.problem.is_none());
        assert_eq!(state.chosen, ["Game.exe"]);
        // Without a proxy there is nowhere to send the connections.
        assert!(session.set_capture(true).is_err());
        session.set_capture(false).unwrap();
        drop(session);
        let session = Session::open(dir.path().to_owned()).unwrap();
        assert_eq!(session.capture().chosen, ["Game.exe"]);
    }
}

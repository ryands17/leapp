//! Pinned sessions (F6 design 5): a pin is a session id in `Workspace::pinned`.

use crate::error::{Error, Result};
use crate::model::{SessionId, Workspace};
use crate::{Leapp, store};

impl Workspace {
    /// True if the session `id` is pinned.
    pub fn is_pinned(&self, id: SessionId) -> bool {
        self.pinned.contains(&id)
    }

    /// Removes the pins of sessions that are not in the workspace.
    pub(crate) fn drop_dead_pins(&mut self) {
        let sessions = &self.sessions;
        self.pinned.retain(|p| sessions.iter().any(|s| s.id == *p));
    }
}

impl Leapp {
    /// Pins or unpins the session `id` and saves the workspace. Pinning a pinned session, or
    /// unpinning one that is not pinned, changes nothing. No secret is read or written.
    ///
    /// # Errors
    /// - `Error::NotFound`: there is no session `id`. Nothing changes.
    /// - A save error: nothing changes.
    pub fn set_pinned(&self, id: SessionId, pinned: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.ws.session(id).is_none() {
            return Err(Error::NotFound(id));
        }
        if state.ws.is_pinned(id) == pinned {
            return Ok(());
        }
        let mut next = state.ws.clone();
        if pinned {
            next.pinned.push(id);
        } else {
            next.pinned.retain(|p| *p != id);
        }
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(())
    }
}

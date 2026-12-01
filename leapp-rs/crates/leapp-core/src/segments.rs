//! Segments (F6 design 4.2): named, saved filters in `Workspace::segments`.

use crate::error::{Error, Field, Result};
use crate::filter::SessionFilter;
use crate::model::Segment;
use crate::{Leapp, store};

/// What `Leapp::save_segment` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveSegment {
    Added,
    Replaced,
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

impl Leapp {
    /// True if a segment has this name (trimmed, case-insensitive).
    pub fn segment_exists(&self, name: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.ws.segments.iter().any(|s| same_name(&s.name, name))
    }

    /// Saves `filter` as the segment `name` and saves the workspace. A name that exists
    /// (trimmed, case-insensitive) gets the new filter in its place and keeps its first name; a
    /// new name goes at the end. No secret is read or written.
    ///
    /// # Errors
    /// - `Error::InvalidInput` (`Field::SegmentName`): the trimmed name is empty.
    /// - A save error: nothing changes.
    pub fn save_segment(&self, name: &str, filter: SessionFilter) -> Result<SaveSegment> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::InvalidInput {
                field: Field::SegmentName,
                message: "A segment needs a name.".into(),
            });
        }
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        let result = match next.segments.iter_mut().find(|s| same_name(&s.name, name)) {
            Some(existing) => {
                existing.filter = filter;
                SaveSegment::Replaced
            }
            None => {
                next.segments.push(Segment {
                    name: name.to_string(),
                    filter,
                });
                SaveSegment::Added
            }
        };
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(result)
    }

    /// Removes the segment at `index` and saves the workspace.
    ///
    /// # Errors
    /// - `Error::SegmentNotFound`: `index` is out of range. Nothing changes.
    /// - A save error: nothing changes.
    pub fn delete_segment(&self, index: usize) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if index >= state.ws.segments.len() {
            return Err(Error::SegmentNotFound(index));
        }
        let mut next = state.ws.clone();
        next.segments.remove(index);
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(())
    }
}

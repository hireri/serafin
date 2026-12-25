//! One Jellyfin server's SyncPlay session: commands out over REST, a WebSocket in, and a short event log that the app
//! long-polls.

use crate::Result;
use serafin_sources::jellyfin::Jellyfin;
use serde_json::Value;
use std::sync::Arc;

pub struct SyncPlay {
    server: Arc<Jellyfin>,
}

/// Dropping it leaves the group and closes the socket.
impl SyncPlay {
    pub fn new(server: Arc<Jellyfin>) -> Self {
        Self { server }
    }
    /// `[{id, name, state, participants}]`
    pub fn groups(&self) -> Result<Value> {
        let _ = &self.server;
        todo!()
    }
    /// Returns the new group's id.
    pub fn create(&self, _name: &str) -> Result<String> {
        todo!()
    }
    pub fn join(&self, _group: &str) -> Result<()> {
        todo!()
    }
    pub fn leave(&self) -> Result<()> {
        todo!()
    }
    /// `{type, positionMs, ids, index, playing, itemId}`
    pub fn command(&self, _command: &Value) -> Result<()> {
        todo!()
    }
    /// `{seq, events}` after `after`, waiting up to `wait` seconds for one.
    pub fn events(&self, _after: u64, _wait: u64) -> Value {
        todo!()
    }
}

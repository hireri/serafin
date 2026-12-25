use super::Play;
use crate::store::Store;
use crate::Result;
use serde_json::Value;
use std::sync::Arc;

pub struct ListenBrainz {
    store: Arc<Store>,
    http: ureq::Agent,
}

impl ListenBrainz {
    pub fn new(store: Arc<Store>, http: ureq::Agent) -> Self {
        Self { store, http }
    }
    pub fn get(&self) -> Result<Value> {
        let _ = (&self.store, &self.http);
        todo!()
    }
    pub fn update(&self, _body: &Value) -> Result<Value> {
        todo!()
    }
    /// `{url}` of the page where the user approves the app; the reply arrives on a local port, or through `reply`.
    pub fn start(self: &Arc<Self>) -> Result<Value> {
        todo!()
    }
    /// Completes the sign-in from the query on the redirect. Android catches the redirect itself and calls this.
    pub fn reply(&self, _query: &str) -> Result<()> {
        todo!()
    }
    pub fn logout(&self) -> Result<Value> {
        todo!()
    }
    /// Both say whether it was sent, as opposed to skipped by a setting or for want of a login.
    pub fn now_playing(&self, _play: &Play) -> Result<bool> {
        todo!()
    }
    pub fn scrobble(&self, _play: &Play) -> Result<bool> {
        todo!()
    }
}

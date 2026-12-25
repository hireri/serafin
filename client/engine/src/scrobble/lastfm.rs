use super::Play;
use crate::store::Store;
use crate::Result;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

pub struct LastFm {
    store: Arc<Store>,
    http: ureq::Agent,
    /// `serafin-login`, whose webview can read the profile picture; the API no longer has it.
    helper: PathBuf,
}

/// Every method but `start` and the three that send returns the same object as `get`.
impl LastFm {
    pub fn new(store: Arc<Store>, http: ureq::Agent, helper: PathBuf) -> Self {
        Self { store, http, helper }
    }
    pub fn get(&self) -> Result<Value> {
        let _ = (&self.store, &self.http, &self.helper);
        todo!()
    }
    /// `{apiKey, secret}`; both empty goes back to the built-in key.
    pub fn set_key(&self, _body: &Value) -> Result<Value> {
        todo!()
    }
    pub fn update(&self, _body: &Value) -> Result<Value> {
        todo!()
    }
    /// `{url}` of the page where the user approves the app.
    pub fn start(&self) -> Result<Value> {
        todo!()
    }
    pub fn finish(&self) -> Result<Value> {
        todo!()
    }
    pub fn logout(&self) -> Result<Value> {
        todo!()
    }
    /// These three say whether it was sent, as opposed to skipped by a setting or for want of a login.
    pub fn now_playing(&self, _play: &Play) -> Result<bool> {
        todo!()
    }
    pub fn scrobble(&self, _play: &Play) -> Result<bool> {
        todo!()
    }
    pub fn love(&self, _play: &Play) -> Result<bool> {
        todo!()
    }
}

use serde_json::Value;

#[cfg(target_os = "ios")]
pub fn innertubex(id: &str) -> Result<Value, String> {
    use std::ffi::{c_char, CStr, CString};
    extern "C" {
        fn serafin_stream(id: *const c_char) -> *const c_char;
    }
    let id = CString::new(id).map_err(|e| e.to_string())?;
    // Kotlin allocates the answer; leaking one per song started is a few KB.
    let json = unsafe { CStr::from_ptr(serafin_stream(id.as_ptr())) }.to_string_lossy();
    let v: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    match v["error"].as_str() {
        Some(e) => Err(e.into()),
        None => Ok(v),
    }
}

#[cfg(not(target_os = "ios"))]
pub fn innertubex(_: &str) -> Result<Value, String> {
    Err("only on iOS".into())
}

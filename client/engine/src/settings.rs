//! The settings the engine and the daemon act on; the app keeps its own look and playback ones.

use crate::store::{Pref, Prefs, Store};
use crate::{lyrics, Java, Result};
use crate::locales::{COUNTRIES, LANGUAGES};
use serde_json::{json, Map, Value};

const SYSTEM: &str = "SYSTEM_DEFAULT";

pub fn report_history(p: &Prefs) -> bool {
    p.bool("pauseListenHistory") != Some(true)
}

/// One Liked Songs of every account, instead of each by itself.
pub fn combine_likes(p: &Prefs) -> bool {
    p.bool("combineLikes") == Some(true)
}

pub fn lyrics_on(p: &Prefs, provider: &str) -> bool {
    lyrics::setting(provider).and_then(|key| p.bool(key)).unwrap_or(true)
}

/// Language and country of the system.
pub fn system_locale() -> (Option<String>, Option<String>) {
    let l = sys_locale::get_locale().unwrap_or_default().replace('_', "-");
    let mut parts = l.split(['-', '.']);
    let language = parts.next().filter(|l| !l.is_empty()).map(str::to_lowercase);
    (language, parts.find(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic())).map(str::to_uppercase))
}

/// What to ask YouTube for.
pub fn locale(p: &Prefs) -> (String, String) {
    let (language, country) = system_locale();
    let pick = |key: &str, system: Option<String>, known: &[(&str, &str)], default: &str| {
        p.str(key).filter(|v| *v != SYSTEM).map(str::to_string).or(system.filter(|s| known.iter().any(|k| k.0 == s))).unwrap_or_else(|| default.into())
    };
    (pick("contentLanguage", language, &LANGUAGES, "en"), pick("contentCountry", country, &COUNTRIES, "US"))
}

fn valid_address(a: &str) -> bool {
    a.rsplit_once(':').is_some_and(|(host, port)| !host.trim().is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0))
}

/// The proxy as ureq wants it, when it is on.
pub fn proxy(p: &Prefs) -> Option<String> {
    let address = p.str("proxyUrl").filter(|a| p.bool("proxyEnabled") == Some(true) && valid_address(a))?;
    let scheme = if p.str("proxyType") == Some("SOCKS") { "socks5" } else { "http" };
    let (user, password) = (p.str("proxyUsername").unwrap_or_default(), p.str("proxyPassword").unwrap_or_default());
    // Not percent-encoded: ureq sends these exactly as written.
    let login = if user.is_empty() && password.is_empty() { String::new() } else { format!("{user}:{password}@") };
    Some(format!("{scheme}://{login}{address}"))
}

pub fn get(p: &Prefs) -> Value {
    let names = |t: &[(&str, &str)]| t.iter().map(|(code, name)| json!({ "code": code, "name": name })).collect::<Value>();
    let enabled: Map<String, Value> = lyrics::DEFAULT_ORDER.iter().map(|n| (n.to_string(), lyrics_on(p, n).into())).collect();
    json!({
        "audioQuality": p.str("audioQuality").filter(|q| ["AUTO", "LOW", "HIGH"].contains(q)).unwrap_or("AUTO"),
        "contentLanguage": p.str("contentLanguage").unwrap_or(SYSTEM),
        "contentCountry": p.str("contentCountry").unwrap_or(SYSTEM),
        "proxy": {
            "enabled": p.bool("proxyEnabled").unwrap_or(false),
            "type": p.str("proxyType").filter(|t| *t == "SOCKS").unwrap_or("HTTP"),
            "url": p.str("proxyUrl").unwrap_or("host:port"),
            "username": p.str("proxyUsername").unwrap_or_default(),
            "password": p.str("proxyPassword").unwrap_or_default(),
        },
        "reportHistory": report_history(p),
        "combineLikes": combine_likes(p),
        "lyrics": { "providers": lyrics::DEFAULT_ORDER, "enabled": enabled, "order": lyrics::order(p.str("lyricsProviderOrder").unwrap_or_default()) },
        "languages": names(&LANGUAGES),
        "countries": names(&COUNTRIES),
    })
}

/// Nothing is saved when any part of `new` is invalid. True when YouTube has to be connected to anew.
pub fn update(store: &Store, java: &Java, new: &Value) -> Result<bool> {
    let text = |v: &Value| v.as_str().map(|s| Pref::Str(s.into()));
    let flag = |v: &Value| v.as_bool().map(Pref::Bool);
    let one_of = |v: &Value, what: &str, known: &dyn Fn(&str) -> bool| match v.as_str() {
        Some(s) if !known(s) => Err(format!("Unknown {what}: {s}")),
        _ => Ok(()),
    };
    one_of(&new["audioQuality"], "audio quality", &|q| ["AUTO", "LOW", "HIGH"].contains(&q))?;
    one_of(&new["contentLanguage"], "language", &|l| l == SYSTEM || LANGUAGES.iter().any(|k| k.0 == l))?;
    one_of(&new["contentCountry"], "country", &|c| c == SYSTEM || COUNTRIES.iter().any(|k| k.0 == c))?;
    let proxy = &new["proxy"];
    one_of(&proxy["type"], "proxy type", &|t| t == "HTTP" || t == "SOCKS")?;
    let order = &new["lyrics"]["order"];
    let provider = |n: &str| lyrics::DEFAULT_ORDER.contains(&n);
    for name in order.as_array().into_iter().flatten() {
        one_of(name, "lyrics provider", &provider)?;
    }
    let mut switches = vec![];
    for (name, on) in new["lyrics"]["enabled"].as_object().into_iter().flatten() {
        switches.push((lyrics::setting(name).ok_or_else(|| format!("{name} lyrics can't be turned off"))?, flag(on)));
    }
    let saved = store.prefs();
    let on = proxy["enabled"].as_bool().or(saved.bool("proxyEnabled")).unwrap_or(false);
    if proxy.is_object() && on && !valid_address(proxy["url"].as_str().or(saved.str("proxyUrl")).unwrap_or_default()) {
        return Err("The proxy address must look like host:port".into());
    }

    store.update_prefs(|p| {
        // The daemon keeps its settings in memory and saves all of them on a change. Asked in here, it can't undo ours:
        // `p` was read before, and is written after.
        java.tell("PUT", "/settings", Some(new));
        p.set("audioQuality", text(&new["audioQuality"]));
        p.set("contentLanguage", text(&new["contentLanguage"]));
        p.set("contentCountry", text(&new["contentCountry"]));
        p.set("pauseListenHistory", new["reportHistory"].as_bool().map(|on| Pref::Bool(!on)));
        p.set("proxyEnabled", flag(&proxy["enabled"]));
        for (key, field) in [("proxyType", "type"), ("proxyUrl", "url"), ("proxyUsername", "username"), ("proxyPassword", "password")] {
            p.set(key, text(&proxy[field]));
        }
        p.set("combineLikes", flag(&new["combineLikes"]));
        for (key, on) in switches {
            p.set(key, on);
        }
        p.set("lyricsProviderOrder", order.as_array().map(|o| Pref::Str(o.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","))));
    })?;
    Ok(!new["contentLanguage"].is_null() || !new["contentCountry"].is_null() || !proxy.is_null())
}

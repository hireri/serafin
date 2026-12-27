//! A server's id is made from who is signed in to it, so every device calls it the same and history, queues and hand-offs
//! between them agree. Ids used to be random; this renames those, in the file names and the text of everything saved.

use crate::store::{SourceConfig, Store};
use std::path::Path;

/// The id `c` should have, once enough is known to say. Subsonic has no user ids, so a Navidrome server is known by its
/// address and the name signed in with.
pub fn id_for(c: &SourceConfig) -> Option<String> {
    let who = match c.kind.as_str() {
        "jellyfin" => c.account.clone()?,
        "navidrome" => {
            let url = c.url.as_deref()?.to_lowercase();
            format!("{}\n{}", url.split_once("://").map_or(url.as_str(), |u| u.1), c.username.as_deref()?.to_lowercase())
        }
        _ => return None,
    };
    let hash = who.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    Some(format!("{}-{hash:016x}", c.kind))
}

/// Renames the sources whose id is out of date, before anything has read the files. Returns the (old, new) pairs, and the
/// servers still to be signed in to before their id is known.
pub fn run(dir: &Path) -> (Vec<(String, String)>, Vec<String>) {
    let Ok(creds) = Store::new(dir).creds() else { return Default::default() };
    let (mut renames, mut unknown) = (Vec::<(String, String)>::new(), vec![]);
    for c in &creds.sources {
        match id_for(c) {
            Some(new) if new != c.id && !creds.sources.iter().any(|s| s.id == new) && !renames.iter().any(|r| r.1 == new) => renames.push((c.id.clone(), new)),
            None if c.kind == "jellyfin" => unknown.push(c.id.clone()),
            _ => {}
        }
    }
    if !renames.is_empty() {
        rename(dir, &renames);
    }
    (renames, unknown)
}

pub fn renamed(text: &str, renames: &[(String, String)]) -> String {
    renames.iter().fold(text.to_string(), |t, (old, new)| t.replace(old, new))
}

/// Replaces each old text by its new one in the names and the text of the files saved in `dir`.
pub fn rename(dir: &Path, renames: &[(String, String)]) {
    let Ok(all) = std::fs::read_dir(dir) else { return };
    for entry in all.flatten() {
        let (mut path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
        // Other programs' files, and thousands of them.
        if name == "webview" || name.starts_with("presets") {
            continue;
        }
        let new = renamed(&name, renames);
        if new != name && std::fs::rename(&path, dir.join(&new)).is_ok() {
            path = dir.join(&new);
        }
        if path.is_dir() {
            rename(&path, renames);
        } else if path.extension().is_some_and(|e| ["json", "jsonl", "tsv"].iter().any(|t| e == *t)) {
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let new = renamed(&text, renames);
            let part = path.with_extension("rekey");
            if new != text && std::fs::write(&part, new).and_then(|()| std::fs::rename(&part, &path)).is_err() {
                eprintln!("rekey: can't rewrite {}", path.display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_id_is_renamed_everywhere() {
        let dir = std::env::temp_dir().join(format!("serafin-rekey-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("library")).unwrap();
        let mut c = SourceConfig::new("jellyfin-2aa5", "jellyfin", "Home");
        c.account = Some("user".into());
        let new = id_for(&c).unwrap();
        Store::new(dir.clone()).update(|creds| creds.sources.push(c)).unwrap();
        std::fs::write(dir.join("library/jellyfin-2aa5-albums.json"), r#"["jellyfin-2aa5:a"]"#).unwrap();
        let (renames, unknown) = run(&dir);
        let (albums, after) = (std::fs::read_to_string(dir.join(format!("library/{new}-albums.json"))), run(&dir));
        let ids: Vec<_> = Store::new(dir.clone()).creds().unwrap().sources.into_iter().map(|s| s.id).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((renames.len(), unknown.len(), after.0.len()), (1, 0, 0));
        assert_eq!(albums.unwrap(), format!(r#"["{new}:a"]"#));
        assert_eq!(ids, [new]);
    }
}

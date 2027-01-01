//! What the helper process adds to the library: environment, stdin, stdout and exit codes.

use serafin_login::{spotify, spotify_play};
use std::time::Duration;

/// Exit codes the app and the daemon tell apart from a plain failure (1).
const REJECTED: i32 = 2;
const PORT_BUSY: i32 = 3;

/// Prints "Browse to: <url>" for whoever shows that page (`webview.rs`, or the app on Android), waits for approval and hands
/// the reusable login to the daemon.
pub fn sign_in() -> ! {
    if std::net::TcpListener::bind(spotify::REDIRECT_ADDR).is_err() {
        eprintln!("port 8898 is in use");
        std::process::exit(PORT_BUSY);
    }
    // A page nobody approves on never calls back.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(300));
        std::process::exit(1);
    });
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let token = librespot_oauth::OAuthClientBuilder::new(spotify::CLIENT_ID, &format!("http://{}/login", spotify::REDIRECT_ADDR), vec!["streaming"])
            .with_custom_message("<html><body>Signed in. Going back to Serafin.</body></html>")
            .build()?
            .get_access_token()?;
        let login = spotify::stored_login(token.access_token)?;
        crate::post("/auth/spotify", serde_json::json!({ "login": login }))?;
        // The cookie profile left by the old webview sign-in is of no further use.
        let _ = std::fs::remove_dir_all(crate::data_dir("spotify"));
        Ok(())
    })();
    match result {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("spotify sign-in: {e}");
            std::process::exit(1)
        }
    }
}

/// For the daemon: reads the saved login from `SPOTIFY_LOGIN`, prints `{bearer, clientToken, expiresIn, premium}`.
pub fn token() -> ! {
    match spotify::mint(&std::env::var("SPOTIFY_LOGIN").unwrap_or_default()) {
        Ok(json) => {
            println!("{json}");
            std::process::exit(0)
        }
        Err(refused) => std::process::exit(if refused { REJECTED } else { 1 }),
    }
}

/// `spotify_play` as a process: prints `<port> <key>`, takes Connect state on stdin, gives commands on stdout.
pub fn play() -> ! {
    let server = spotify_play::start(|event| println!("{event}")).expect("loopback");
    println!("{} {}", server.port, server.key);
    // The app holds stdin open for as long as it runs.
    for line in std::io::stdin().lines() {
        let Ok(line) = line else { break };
        if let Ok(state) = serde_json::from_str(&line) {
            server.publish(state);
        }
    }
    std::process::exit(0)
}

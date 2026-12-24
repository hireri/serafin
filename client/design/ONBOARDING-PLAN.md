# Onboarding and empty queue: client changes

Mockup: `onboarding-prototype.html`. Branch: `claude/onboarding`.

## 1. Nothing loaded, no player (desktop)
- `app.rs` `fn ui`: "has" = a song is loaded here or another device is mirrored. Without it the side player, the edge
  sliver and the bottom bar are gone and the page takes their room.
- `player_open` stays the saved choice and is never written because the queue is empty.
- After setup `player_open` is false, so the first song brings up the bottom bar over the page.

## 2. Setup, shared (`onboarding.rs`)
- `Prefs.onboarded`: only a fresh install sees setup. Saved preferences without the field count as done.
- Steps: hi, linked (phone, after pairing), accounts, you, extra.
- Reuses: `Data::account`, `Sources` (SoundCloud and server form), `profile`, `Scrobbler`, `sync` pairing.
- `SERAFIN_ONBOARDING=1` shows it again for testing.

## 3. Desktop
- Setup covers the page only. Sidebar and title bar are the real ones, dimmed and dead; window controls and dragging work.
- Shortcuts, palette and mouse back/forward are off during setup.
- Rows show the account (picture, name, platform); own server is a modal.
- Back and Continue at the bottom right.

## 4. Phone
- Pages swipe vertically, buttons included. Accounts stack at the top.
- `Login.kt`: the service's page opens in a bottom sheet. Settings sign-ins get the same sheet.
- Success card (picture, name, Done) in Rust; Done adds the account to the stack.
- "I use Serafin on my PC" explains the camera scan, which opens the existing link confirmation.

## 5. Ending
- Setup leaves, home settles in from the centre outwards. Phone dock rises.

## On hold
- Main and player surfaces running to the top of the window with glass off.

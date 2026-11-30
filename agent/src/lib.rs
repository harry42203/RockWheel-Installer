//! The Last.fm helper: a small program apart from the window, with an icon
//! in the Mac's menu bar or Windows' notification area while sending is on.
//! It notices a RockWheel iPod being connected and sends the plays in its
//! `.scrobbler.log` with rw-lastfm.
//!
//! The window and the helper share a few files in rw-lastfm's data folder
//! ([`files`]); everything that touches Last.fm or the session in the
//! Keychain or Credential Manager runs in the helper's own program (its
//! commands, run by the window), so that one program owns the session.

pub mod files;
pub mod glyph;
pub mod login;
pub mod message;
pub mod plural;
pub mod texts;
pub mod work;

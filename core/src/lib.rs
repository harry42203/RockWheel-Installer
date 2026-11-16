//! rw-core: the RockWheel Installer's engine, with no window dependencies.
//!
//! - What is connected and what is on it: [`discover`], [`state`].
//! - The latest release and its files: [`release`], [`source`].
//! - What the iPod's disk holds, read without writing: [`fwpart`], [`diskinfo`]
//!   ([`authopen`] on a Mac), [`patcher`] and [`inspect`] for the helper.
//! - The bootloader's write, by ipodpatcher's steps: [`bootwrite`].
//! - The copy and its check: [`archive`], [`volume`], [`install`]; then
//!   [`eject`].
//! - Playlist folders from Music or iTunes: [`folders`].
//! - Which iPod a volume belongs to, for the device card: [`sysinfo`].

pub mod archive;
#[cfg(all(target_os = "macos", feature = "authopen"))]
pub mod authopen;
pub mod bootloaders;
pub mod bootwrite;
pub mod diskinfo;
pub mod discover;
pub mod eject;
pub mod folders;
pub mod fwpart;
pub mod inspect;
pub mod install;
#[cfg(target_os = "macos")]
pub mod mac_volume;
pub mod patcher;
pub mod release;
pub mod report;
pub mod source;
pub mod state;
pub mod sysinfo;
pub mod version;
pub mod volume;

#[cfg(test)]
pub(crate) mod testvol;

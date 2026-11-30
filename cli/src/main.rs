//! rockwheel-cli: RockWheel Installer on the command line, for Linux. The
//! window's install and update (app/src/flow.rs), in a terminal, on the same
//! engine and the same steps: the release's files for the iPod's model, the
//! room on it, the disk check and, for a first install, the bootloader
//! (rw_core::linux_prepare, through udisks2: polkit asks for the password,
//! in the desktop's dialog or, in a terminal with no desktop, pkttyagent's
//! prompt), the copy and its check, the eject.
//!
//!   rockwheel-cli status
//!   rockwheel-cli install [--tag <tag> | --from <folder or zip>] [--games add|remove]
//!                         [--reinstall] [--no-eject] [--yes]
//!   rockwheel-cli check
//!   rockwheel-cli covers [--dry-run]
//!   rockwheel-cli eject
//!
//! It keeps its downloads and the bootloader backups where the window does
//! (its identifier's folders in ~/.cache and ~/.local/share), so that a
//! write one of them didn't finish is settled by the other's next run.
//! Nothing here needs to run as root: udisks2 opens the disk.

#[cfg(target_os = "linux")]
mod agent;
#[cfg(target_os = "linux")]
mod run;
#[cfg(target_os = "linux")]
mod term;

use std::process::ExitCode;

const USAGE: &str = "\
usage: rockwheel-cli <command> [options]

  status                 the connected iPod, what is on it, and the latest release
  install                install RockWheel, or update it, from the latest release
      --tag <tag>        that release instead
      --from <path>      the files of a folder or a zip instead (rockbox.zip, ...)
      --games add|remove add the extra games, or take them off (default: as the iPod has them)
      --reinstall        install the version the iPod has again
      --no-eject         leave the iPod connected at the end
      --yes, -y          don't ask before starting
  check                  read the iPod's disk: its model, Apple's software and the bootloader
                         (asks for your password; nothing is written)
  covers [--dry-run]     make covers for the songs copied onto the iPod by hand
  eject                  unmount the iPod and power it off, to unplug it

A first install writes the bootloader to the iPod's disk: your system asks
for your password once. Ctrl-C stops a copy after the current file; the next
run finishes it.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), None | Some("-h" | "--help" | "help")) {
        println!("{USAGE}");
        return if args.is_empty() { ExitCode::from(2) } else { ExitCode::SUCCESS };
    }
    if matches!(args[0].as_str(), "-V" | "--version") {
        println!("rockwheel-cli {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    #[cfg(target_os = "linux")]
    {
        run::main(&args)
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("rockwheel-cli is for Linux: on a Mac or Windows, use the RockWheel app");
        ExitCode::from(2)
    }
}

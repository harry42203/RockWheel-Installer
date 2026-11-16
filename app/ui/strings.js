// Every string the window shows, in one place (English for now; plan §11, question 13).
"use strict";

const STRINGS = {
  checkButton: "Check iPod",
  checking: "Checking…",
  fromFolder: "Install from a Folder…",
  optionsLink: "Options…",
  footChecks: "Checks for new versions when you open it",
  about: "About",
  download: (mb) => `${mb} MB download`,

  searching: "Looking for your iPod…",
  connectHead: "Connect your iPod",
  connectText: {
    mac: "Connect it with its cable. On the stock firmware it should show up in Finder; if it doesn't, enable disk use for it in Finder first.",
    windows: "Connect it with its cable. On the stock firmware it should show up in File Explorer; if it doesn't, turn on “Enable disk use” for it in iTunes first.",
  },
  moreHead: "More than one iPod is connected",
  moreText: (n) => `${n} iPods are connected. Leave only the one to install on.`,
  // plan §7.3: refused, with what to do; no conversion here
  macHead: {
    mac: "This iPod is formatted for Mac",
    // Windows can't tell a Mac-formatted iPod from a blank one: either is restored in iTunes
    windows: "This iPod isn't formatted for Windows",
  },
  macText: {
    mac: "RockWheel needs the Windows format (FAT32). To change the format, the iPod has to be erased: sync it first, and the README explains the rest.",
    windows:
      "RockWheel needs the Windows format (FAT32). Restore the iPod in iTunes on this PC: that formats it as FAT32, and erases it. Sync it first, then install RockWheel.",
  },
  macLink: "How to change the format",
  noVolumeHead: "The iPod's music volume isn't there",
  noVolumeText: {
    mac: "The Mac sees the iPod but hasn't mounted its music volume. Wait a moment, or unplug it and connect it again.",
    windows: "Windows sees the iPod but has given it no drive letter. It may be formatted for Mac: Check iPod tells.",
  },
  cantReadText: {
    mac: "RockWheel wasn't allowed to read the iPod. Allow it in System Settings › Privacy & Security › Files and Folders › Removable Volumes.",
    windows: "RockWheel couldn't read the iPod's drive.",
  },

  deviceName: "iPod",
  deviceMeta: (size, free) => [size, free && `${free} free`].filter(Boolean).join(" · "),
  noDevice: "No iPod",

  onYourIpod: "On your iPod",
  latest: "Latest",
  available: "Available",
  kindRockWheel: "RockWheel",
  kindRockbox: "Rockbox",
  kindStock: "Stock firmware only",
  kindDev: "Development build",
  kindUnfinished: "Update not finished",
  kindOther: (t) => `Firmware for another player (${t})`,
  noRockWheel: "None",
  versionUnknown: "Unknown",
  latestUnknown: "—",
  latestOffline: "Couldn't check",
  latestChecking: "Checking…",

  offers: {
    install: (to) => `RockWheel ${to} can be installed. Your music stays on the iPod. The stock firmware stays too.`,
    rockbox: "Rockbox. Its settings would be kept in a folder named .rockbox-old.",
    update: (from, to) => `Update ${from} → ${to} available. Your settings, library and play counts stay as they are.`,
    up_to_date: (v) => `Up to date: ${v} is the latest release.`,
    newer: (v, latest) => `${v} is newer than the latest release, ${latest}.`,
    development_build: "A development build: no release is offered for it by itself.",
    unknown_version: "RockWheel, but its version can't be read.",
    no_release: "",
    not_supported: "This iPod isn't supported: RockWheel runs only on the iPod Video (5th and 5.5th generation).",
    finish: (to) => `The update to ${to} didn't finish. The iPod still starts its previous version until it does.`,
  },

  // the big button, by offer
  go: {
    install: (to) => `Install RockWheel ${to}`,
    update: (to) => `Update to ${to}`,
    reinstall: (v) => `Reinstall ${v}`,
    finish: (to) => `Finish the Update to ${to}`,
  },

  passwordNote: {
    mac: "macOS asks for your password to read the iPod's disk. Nothing is written by Check iPod.",
    windows: "Windows asks for permission to read the iPod's disk. Nothing is written by Check iPod.",
  },
  goNote: {
    mac: "macOS asks for your password once, to check the iPod's disk.",
    windows: "Windows asks for permission once, to check the iPod's disk.",
  },
  cancelledNote: "Cancelled. Nothing was changed.",

  resultHead: "Check results",
  resultRaw: "The full report",
  cancelled: "Checking was cancelled. Nothing was read.",
  failed: (e) => `Checking failed: ${e}`,
  rows: {
    model: "Model",
    format: "Format",
    bootloader: "Bootloader",
    partition: "Firmware partition",
    sector: "Sector size",
    osos: "Main firmware image",
    next: "Next image",
    gap: "Room after the bootloader",
    maxBoot: "Largest bootloader in place",
    method: "Read through",
    patcherError: "ipodpatcher",
    directError: "Direct read",
    refused: "Refused",
  },
  formatWin: "Windows (FAT32), “winpod”",
  formatMac: "Mac (HFS+), “macpod”",
  bootloaderYes: (n, name) =>
    `Installed, ${typeof n === "number" ? n.toLocaleString("en-US") : n} bytes` + (name ? ` (${name})` : ""),
  bootloaderNo: "Not installed",
  // a check that couldn't read the disk knows nothing of the bootloader
  bootloaderUnknown: "Unknown: the disk couldn't be read",
  bytes: (n) => `${n.toLocaleString("en-US")} bytes`,
  osos: (off, len, entry) => `at ${off}, ${len} long, bootloader at +${entry}`,
  methods: { authopen: "macOS's authopen", direct: "a direct read", helper: "the helper" },

  // the progress screen (mockup 3)
  run: {
    headUpdate: (v) => `Updating to ${v}`,
    headFinish: (v) => `Finishing the update to ${v}`,
    headFolder: "Installing from a folder",
    sub: "Keep the iPod connected.",
    files: { now: "Downloading", nowFolder: "Checking the files", done: "Downloaded and checked", doneFolder: "Files checked" },
    ipod: {
      now: "Checking the iPod",
      nowNote: { mac: "macOS asks for your password", windows: "Windows asks for permission" },
      done: "iPod checked",
      doneNote: "iPod Video, ready for the update",
      doneNoteFirst: "iPod Video, ready for RockWheel",
    },
    // the bootloader, without the word (mockups, screen 3)
    prepare: {
      now: "Preparing the iPod to start RockWheel",
      nowNote: { mac: "", windows: "Windows asks for permission again" },
      done: "iPod ready to start RockWheel",
      doneNote: "The iPod's own firmware stays too",
    },
    copy: (v) => `Copying RockWheel ${v}`,
    check: "Checking the copy",
    eject: { mac: "Ejecting", windows: "Safely removing" },
    filesOf: (a, b) => `${a} of ${b} files`,
    mbOf: (a, b) => `${a} of ${b} MB`,
    stop: "Stop",
    stopping: "Stopping after this file…",
  },

  // the done screen (mockup 3b)
  done: {
    head: (v) => `RockWheel ${v} is on your iPod`,
    ejected: { mac: "The iPod is ejected.", windows: "The iPod is safely removed." },
    busy: {
      mac: (by) => `The iPod couldn't be ejected${by ? `: ${by} is using it` : ""}. Eject it in Finder before you unplug it.`,
      windows: (by) =>
        `The iPod couldn't be safely removed${by ? `: ${by} is using it` : ""}. Remove it from File Explorer before you unplug it.`,
    },
    notEjected: { mac: "Eject the iPod in Finder before you unplug it.", windows: "Remove the iPod safely in File Explorer before you unplug it." },
    next: (v) => `Unplug the iPod. It restarts into ${v} by itself.`,
    // after a first install, as the scripts say it
    firstSteps: {
      mac: [
        "Unplug the iPod. If it doesn't restart by itself, hold Menu and Select until it does.",
        "Connect it again. It appears in Finder as an iPod: sync your music from there. Don't choose Restore in Finder: that erases the iPod and removes RockWheel.",
        "Unplug it. The library comes in while the progress bar runs.",
      ],
      windows: [
        "Unplug the iPod. If it doesn't restart by itself, hold Menu and Select until it does.",
        "Connect it again. It appears in iTunes as an iPod: sync your music from there. Don't choose Restore in iTunes: that erases the iPod and removes RockWheel.",
        "Unplug it. The library comes in while the progress bar runs.",
      ],
    },
    firstNote: "To start the stock firmware instead, for video, turn the Hold switch on while it starts.",
    rewritten: (n) => `${n} ${n === 1 ? "file was" : "files were"} written twice: the first copy didn't read back the same.`,
    gamesMissing: "These files have no extra games, so the games were left as they are.",
    button: "Done",
  },

  // the error screen, by the engine's code; Continue where it helps
  errors: {
    no_room: {
      head: (e) => `The iPod needs ${e.short_mb} MB more free space`,
      text: {
        mac: "Free some up (remove a few albums in Finder) and try again. Nothing has been changed on the iPod.",
        windows: "Free some up (remove a few albums in iTunes) and try again. Nothing has been changed on the iPod.",
      },
    },
    download: { head: "Couldn't download RockWheel", text: "Check the internet connection and press Continue." },
    damaged: { head: "The download is damaged", text: "Its checksums don't match, so nothing was copied. Try again later." },
    unknown_bootloader: { head: "The bootloader isn't the expected one", text: "The release's bootloader isn't one this app knows. Nothing was copied." },
    missing: { head: "rockbox.zip isn't in that folder", text: "Choose a RockWheel release folder, or a build folder with rockbox.zip in it." },
    archive: { head: "The files can't be read", text: "rockbox.zip is damaged or isn't RockWheel for the iPod Video. Nothing was copied." },
    files: { head: "The files can't be read", text: "Copy the report for an issue." },
    no_ipod: { head: "The iPod isn't connected", text: "Connect it and press Continue." },
    no_volume: { head: "The iPod's music volume isn't there", text: "Wait a moment, or unplug the iPod and connect it again, then press Continue." },
    more_than_one: { head: "More than one iPod is connected", text: "Leave only the one to install on." },
    mac_formatted: {
      head: { mac: "This iPod is formatted for Mac", windows: "This iPod isn't formatted for Windows" },
      text: {
        mac: "RockWheel needs the Windows format (FAT32). Changing it erases the iPod: the README explains how. Nothing was changed.",
        windows: "RockWheel needs the Windows format (FAT32). Restore the iPod in iTunes on this PC: that formats it as FAT32, and erases it. Nothing was changed.",
      },
    },
    other_model: { head: "This iPod has firmware for another player", text: "RockWheel runs only on the iPod Video (5th and 5.5th generation)." },
    not_video: { head: "This isn't an iPod Video", text: "RockWheel runs only on the iPod Video (5th and 5.5th generation). Nothing was changed." },
    unreadable: { head: "The iPod can't be read", text: "Reconnect it and press Continue." },
    not_allowed: { head: "The password wasn't accepted", text: "An administrator's password is needed to read and prepare the iPod's disk. Nothing was changed." },
    no_bootloader_file: {
      head: "These files can't prepare a new iPod",
      text: "A first install needs the release's bootloader-ipodvideo.ipod. Choose a release folder, or install the latest release. Nothing was changed.",
    },
    no_room_bootloader: {
      head: "The iPod's firmware has no room for RockWheel's start",
      text: "Its firmware partition is laid out unusually. Copy the report for an issue. Nothing was changed.",
    },
    prepare_refused: { head: "The iPod can't be prepared", text: "Its firmware isn't laid out as expected. Copy the report for an issue. Nothing was changed." },
    backup: { head: "RockWheel couldn't keep a backup", text: "It keeps a copy of what it changes on this computer first, and couldn't. Nothing was changed." },
    unmount: {
      head: "The iPod is in use",
      text: (e) =>
        e.by ? `${e.by} is using the iPod. Quit it and press Continue. Nothing was changed.` : "Close any window on the iPod and press Continue. Nothing was changed.",
    },
    rolled_back: {
      head: "The iPod couldn't be prepared",
      text: "What was written didn't read back the same, so RockWheel put the iPod back as it was. Reconnect it and press Continue to try again.",
    },
    restore_failed: {
      head: "The iPod was left half prepared",
      text: {
        mac: "RockWheel kept what it changed on this computer. Reconnect the iPod and press Continue: it finishes or undoes the change first. If the iPod doesn't start meanwhile, its disk mode still works: hold Select and Play while it restarts.",
        windows: "Reconnect the iPod and press Continue: RockWheel prepares it again from the start. If the iPod doesn't start meanwhile, its disk mode still works: hold Select and Play while it restarts.",
      },
    },
    backup_copy: {
      head: "RockWheel couldn't keep its backup",
      text: "The iPod's backup couldn't be copied into the app's own folder, so it was left where the report says. Copy the report for an issue.",
    },
    fda_refused: {
      head: "macOS still refuses the iPod's disk",
      text: "Full Disk Access is on, and macOS still didn't let RockWheel reach the iPod's disk. Copy the report for an issue. Nothing was changed.",
    },
    prepare_failed: {
      head: "The iPod couldn't be prepared",
      text: "Nothing was changed on the iPod. Details say why; press Continue to try again, and copy the report if it happens again.",
    },
    check_unknown: { head: "The iPod's disk couldn't be read", text: "Reconnect the iPod and press Continue. Nothing was changed." },
    check_failed: { head: "The iPod couldn't be checked", text: "Reconnect the iPod and press Continue. Nothing was changed." },
    ipod_changed: { head: "The iPod changed", text: "Connect only the iPod you started with, and press Continue." },
    write: {
      head: "Copying stopped",
      text: "Reconnect the iPod and press Continue: the update finishes from here. Until then the iPod starts its previous version.",
    },
    full: { head: "The iPod is full", text: "Free some space and press Continue. Until then the iPod starts its previous version." },
    read: { head: "The copy couldn't be read back", text: "Reconnect the iPod and press Continue to check it again." },
    remount: {
      head: "The copy couldn't be checked",
      text: (e) => (e.by ? `${e.by} is using the iPod. Quit it and press Continue.` : "Close any Finder window on the iPod and press Continue."),
    },
    mismatch: {
      head: "The copy didn't match, twice",
      text: "A file read back differently after it was written again. The iPod may have a disk problem: copy the report for an issue, then press Continue to try once more.",
    },
    generic: { head: "Something went wrong", text: "Copy the report for an issue." },
  },
  stopped: {
    head: "Stopped",
    text: "The update isn't finished. Until it is, the iPod starts its previous version. The app offers to finish it next time.",
    textEarly: "Nothing was changed on the iPod.",
  },
  copyReport: "Copy Report",
  copied: "Copied",
  continueButton: "Continue",
  finishButton: "Finish the Update",
  back: "Back",
  details: "Details",

  // Full Disk Access, when macOS refuses the disk even with the password
  fda: {
    head: "Allow RockWheel to reach the iPod's disk",
    text: "macOS didn't let RockWheel read or prepare the iPod's disk, even with your password. It needs Full Disk Access once:",
    steps: [
      "Open System Settings › Privacy & Security › Full Disk Access.",
      "Turn on RockWheel. If it isn't in the list, add it with +: it's in Applications.",
      "If macOS asks to quit RockWheel, let it, and open it again.",
      "Press Try Again.",
    ],
    open: "Open Privacy & Security",
    again: "Try Again",
    note: "RockWheel uses it only for the iPod's disk. You can turn the access off again afterwards.",
  },

  // the Options sheet (mockups, screen 2)
  options: {
    head: "Options",
    done: "Done",
    games: {
      title: "Extra games",
      text: "Eight games from Rockbox in Extras › Games, kept up to date with each update.",
      // under the main screen's versions, while the switch differs from the iPod
      pendingOn: "The extra games are added when you install or update.",
      pendingOff: "The extra games are taken off when you install or update.",
      noIpod: "Connect the iPod to choose.",
    },
    // plan §6's three points
    folders: {
      title: "Playlist folders",
      text: {
        mac: "Finder doesn’t sync playlist folders to this iPod. Bring them over from Music, and they appear after your next sync.",
        windows: "iTunes doesn’t sync playlist folders to this iPod. Bring them over from iTunes, and they appear after your next sync.",
      },
      more: {
        mac: "Changed your folders? Bring them over again. Only the folders’ names and which playlists are in them go to the iPod, and nothing leaves this Mac.",
        windows: "Changed your folders? Bring them over again. Only the folders’ names and which playlists are in them go to the iPod, and nothing leaves this PC.",
      },
      hint: {
        mac: "macOS asks once to let RockWheel read your playlists in Music.",
        windows: "This needs iTunes from Apple’s website: the one from the Microsoft Store can’t be read.",
      },
      go: { mac: "Bring Over from Music", windows: "Bring Over from iTunes" },
      reading: { mac: "Reading your playlists in Music…", windows: "Reading your playlists in iTunes…" },
      done: (n, p) =>
        `${n} ${n === 1 ? "folder" : "folders"} with ${p} ${p === 1 ? "playlist" : "playlists"} in them went to the iPod. They appear after your next sync.`,
      // an answer without folders writes nothing (owner's decision, review S3)
      none: {
        mac: "Music has no playlist folders, so nothing was written: the iPod keeps the folders it has. If Music has just opened, wait for your library to load, then try again.",
        windows: "iTunes has no playlist folders, so nothing was written: the iPod keeps the folders it has. If iTunes has just opened, wait for your library to load, then try again.",
      },
      needsRockWheel: "Install RockWheel first: the folders go into its own folder on the iPod.",
      openAutomation: "Open Privacy & Security",
      // by the backend's code; nothing was written in any of them
      errors: {
        not_allowed: {
          mac: "RockWheel isn’t allowed to read Music. In System Settings › Privacy & Security › Automation, turn on Music under RockWheel, then try again. Nothing was written.",
          windows: "iTunes refused. Nothing was written.",
        },
        no_answer: {
          mac: "Music didn’t answer. Open Music, close any window it shows, then try again. Nothing was written.",
          windows: "iTunes didn’t answer. Open iTunes, close any window it shows, then try again. Nothing was written.",
        },
        no_itunes:
          "iTunes couldn’t be reached. Install iTunes from Apple’s website (the one from the Microsoft Store can’t be read), open it once, then try again. Nothing was written.",
        unreadable: { mac: "Music’s answer couldn’t be read. Nothing was written.", windows: "iTunes’ answer couldn’t be read. Nothing was written." },
        failed: { mac: "Reading the playlists in Music failed. Nothing was written.", windows: "Reading the playlists in iTunes failed. Nothing was written." },
        no_rockwheel: "Install RockWheel first: the folders go into its own folder on the iPod. Nothing was written.",
        no_ipod: "Connect the iPod, then try again. Nothing was written.",
        more_than_one: "More than one iPod is connected. Leave only one, then try again. Nothing was written.",
        mac_formatted: "This iPod needs the Windows format (FAT32) first. Nothing was written.",
        no_volume: "The iPod’s music volume isn’t there. Wait a moment, then try again. Nothing was written.",
        ipod_changed: "The iPod changed while the playlists were read. Connect it again, then try again. Nothing was written.",
        write: "The folders couldn’t be written to the iPod. Reconnect it, then bring them over again.",
        generic: "Something went wrong. Nothing was written.",
      },
    },
    // plan §5, option A: a hint, not a button, until the iPod can take a mark
    covers: {
      title: "Rebuild synced covers",
      text: "Your computer makes every cover again at the next sync, with sharp ones for the main menu.",
      hint: "On the iPod: Settings › Rebuild Synced Covers, then sync.",
    },
  },

  aboutText: {
    title: "RockWheel",
    version: (v) => `App version ${v}`,
    licence:
      "Free software: you may share and change it under the GNU General Public License, version 3 or later. Its source code is under the GPL version 2 or later; the app is built with Tauri's window library, which is under the Apache License 2.0, so the app as a whole is under version 3 or later.",
    network:
      "When it opens, it asks GitHub once for the latest RockWheel release, and it downloads only that release's files. Nothing about you, this computer or your iPod is sent.",
    close: "Close",
  },
};

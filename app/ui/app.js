// The window: the main screen (the iPod's state, polled; the latest release,
// once when the window opens; Check iPod), the Options sheet (the extra games
// for the next run, playlist folders, the covers hint, Install from a
// Folder…), and an install or update told by the backend's "install" events:
// progress, done, an error with its report, or the Full Disk Access screen.
"use strict";

const S = STRINGS;
const $ = (id) => document.getElementById(id);
const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
const listen = (name, f) => window.__TAURI__.event.listen(name, f);
const POLL_MS = 3000;

let latest = null; // the Latest the backend returned
let latestState = "checking";
let platform = "mac";
let busy = false; // Check iPod is reading
let lastKey = "";
let view = null; // the last StateView
let note = ""; // a one-time line under the versions ("Cancelled…")

// The Options sheet's games switch, for the iPod it was set for: kept in the
// window until a run takes it to the iPod, or another iPod is connected
let games = null; // { key, on }
let bringing = false; // playlist folders are being read and written

// the run in progress or just ended
let run = null; // { tag, folder, games, version, finishing, checkOnly, fromFolder }
let lastFailure = null;
let fdaRun = null; // the run the Full Disk Access screen came from, for Try Again

const per = (table) => (typeof table === "string" ? table : table[platform] || table.mac);
const val = (x, arg) => (typeof x === "function" ? x(arg) : per(x));
const gb = (b) => (b == null ? null : `${(b / 1e9).toFixed(b >= 100e9 ? 0 : 1)} GB`);
const mb = (b) => Math.round(b / 1e6);
const hex = (n) => (n == null ? "?" : "0x" + n.toString(16));

function dateText(iso) {
  if (!iso) return "";
  try {
    return new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "long", year: "numeric" }).format(new Date(iso));
  } catch {
    return "";
  }
}

function show(id, on) {
  $(id).hidden = !on;
}

function setText(id, text) {
  $(id).textContent = text || "";
}

function screen(name) {
  for (const s of ["main", "run", "done", "error", "fda"]) show(`screen-${s}`, s === name);
  markOverflow();
}

// A line above a screen's bottom part while its content is taller than the
// window and scrolls under it
function markOverflow() {
  if (!document.querySelectorAll) return;
  requestAnimationFrame(() => {
    for (const sc of document.querySelectorAll(".body > .scroll")) {
      const bottom = sc.parentElement.querySelector(":scope > .bottom");
      if (bottom) bottom.classList.toggle("over", sc.scrollHeight > sc.clientHeight + 1);
    }
  });
}

// ---------------------------------------------------------------- main screen

function renderLatest() {
  const v = latest && latest.release;
  if (latestState === "ok" && v) {
    setText("ver-latest", v.version || v.tag);
    setText("ver-latest-date", dateText(v.published_at));
  } else {
    setText("ver-latest", latestState === "error" ? S.latestOffline : S.latestChecking);
    setText("ver-latest-date", "");
  }
}

// The drawings (index.html's symbols), with their size in px
const PICS = {
  video: [36, 60],
  photo: [36, 60],
  classic: [36, 60]
};
// getmodel's number (Check iPod) and rockbox-info.txt's Target, to a drawing.
// The owner chose three: the Photo/Color, the Video and the classic (Rockbox's
// ipod6g). The 4G, 3G and 1G/2G take the Photo's (the same body and 2-inch
// screen); the mini and the nanos take the Video's, the neutral one.
const BY_NUMBER = { 0x01: "photo", 0x02: "photo", 0x50: "photo", 0x60: "photo", 0xb0: "video", 0x40: "video", 0x70: "video", 0xc0: "video", 0x100: "video" };
const BY_TARGET = {
  ipod1g2g: "photo", ipod3g: "photo", ipod4g: "photo", ipod4gray: "photo", ipodcolor: "photo",
  ipodvideo: "video", ipodmini1g: "video", ipodmini2g: "video", ipodnano1g: "video", ipodnano2g: "video", ipodnano3g: "video", ipodnano4g: "video",
  ipod6g: "classic",
};
let checkedModel = null; // { disk, number } from the last Check iPod of this iPod

// What the window knows of the model: Check iPod's answer for this disk,
// else the iPod's SysInfoExtended, else the firmware's target on the
// volume; the Video by default
function modelPic(st) {
  if (st && st.ipod && checkedModel && checkedModel.disk === st.ipod.disk && BY_NUMBER[checkedModel.number]) {
    return BY_NUMBER[checkedModel.number];
  }
  if (st && st.ipod && view && view.state === st && view.model && view.model in PICS) return view.model;
  if (st && st.installed && st.installed.kind === "other_model" && BY_TARGET[st.installed.target]) return BY_TARGET[st.installed.target];
  return "video";
}

function devicePic(key) {
  const svg = $("device-pic").querySelector("svg");
  const [w, h] = PICS[key] || PICS.video;
  svg.setAttribute("width", w);
  svg.setAttribute("height", h);
  svg.setAttribute("viewBox", `0 0 ${w} ${h}`);
  svg.querySelector("use").setAttribute("href", `#ipod-${key in PICS ? key : "video"}`);
}

function deviceCard(ipod) {
  $("device").classList.toggle("absent", !ipod);
  devicePic(modelPic(view && view.state));
  show("dot", !!ipod);
  if (!ipod) {
    setText("device-name", S.noDevice);
    setText("device-meta", "");
    return;
  }
  setText("device-name", ipod.volume_name || S.deviceName);
  setText("device-meta", S.deviceMeta(gb(ipod.disk_bytes), gb(ipod.free_bytes)));
}

function message(head, text, link) {
  show("message", !!head);
  setText("message-head", head);
  setText("message-text", text);
  show("message-link", !!link);
  setText("message-link", link);
}

function versionCell(v, kindText) {
  if (v && v.kind === "development") return [v.raw, S.kindDev, true];
  return [v ? v.version : S.versionUnknown, kindText, false];
}

function installedCell(installed) {
  switch (installed.kind) {
    case "stock_only":
      return [S.noRockWheel, S.kindStock, false];
    case "rockwheel":
      return versionCell(installed.version, S.kindRockWheel);
    case "rockbox":
      return versionCell(installed.version, S.kindRockbox);
    case "unfinished": {
      const [v, , small] = versionCell(installed.version, "");
      return [installed.version ? v : S.versionUnknown, S.kindUnfinished, small];
    }
    case "other_model":
      return ["—", S.kindOther(installed.target), false];
    default:
      return ["?", "", false];
  }
}

function offerText(offer, installed) {
  if (installed && installed.kind === "unreadable") return per(S.cantReadText);
  if (!offer) return "";
  const o = S.offers;
  switch (offer.kind) {
    case "install":
      return installed.kind === "rockbox" ? o.rockbox : o.install(offer.to);
    case "update":
      return o.update(offer.from, offer.to);
    case "up_to_date":
      return o.up_to_date(offer.version);
    case "newer":
      return o.newer(offer.version, offer.latest);
    case "development_build":
      return o.development_build;
    case "unknown_version":
      return o.unknown_version;
    case "not_supported":
      return o.not_supported;
    case "finish":
      return o.finish(offer.to);
    default:
      return "";
  }
}

// What the big button does for an offer: [label, start arguments, secondary]
function goFor(offer) {
  const tag = latest && latest.release && latest.release.tag;
  if (!offer) return null;
  switch (offer.kind) {
    case "install":
      return tag ? [S.go.install(offer.to), { tag }, false] : null;
    case "update":
      return tag ? [S.go.update(offer.to), { tag }, false] : null;
    case "up_to_date":
      return tag ? [S.go.reinstall(offer.version), { tag }, true] : null;
    case "finish":
      // a folder's run is finished from the folder: Install from a Folder…
      return offer.tag ? [S.go.finish(offer.to), { tag: offer.tag, finishing: true }, false] : null;
    default:
      return null;
  }
}

function render(v) {
  view = v;
  const st = v.state;
  let canCheck = false;
  let text = "";
  show("versions", false);
  switch (st.kind) {
    case "no_ipod":
      deviceCard(null);
      message(S.connectHead, per(S.connectText));
      break;
    case "more_than_one":
      deviceCard(null);
      message(S.moreHead, S.moreText(st.count));
      break;
    case "mac_formatted":
      deviceCard(st.ipod);
      // the README's section on converting, on a Mac (plan §7.3)
      message(per(S.macHead), per(S.macText), platform === "mac" ? S.macLink : "");
      canCheck = true;
      break;
    case "no_music_volume":
      deviceCard(st.ipod);
      message(S.noVolumeHead, per(S.noVolumeText));
      canCheck = true;
      break;
    case "one": {
      deviceCard(st.ipod);
      message("", "");
      const [value, kind, small] = installedCell(st.installed);
      setText("ver-on-label", S.onYourIpod);
      setText("ver-on", value);
      $("ver-on").classList.toggle("small", small);
      setText("ver-on-kind", kind);
      setText("ver-latest-label", st.installed.kind === "rockwheel" ? S.available : S.latest);
      renderLatest();
      show("versions", true);
      text = offerText(v.offer, st.installed);
      canCheck = true;
      break;
    }
  }
  const noteEl = $("note");
  noteEl.classList.toggle("warn", st.kind === "one" && ["unreadable", "other_model", "unfinished"].includes(st.installed.kind));
  noteEl.textContent = note || text;
  // a change the next run makes: games added, or games there taken off
  const pending = gamesChoice();
  const change = pending === "add" ? S.options.games.pendingOn : pending === "remove" && gamesOnIpod() ? S.options.games.pendingOff : "";
  show("games-note", !!change);
  setText("games-note", change);

  const go = st.kind === "one" ? goFor(v.offer) : null;
  const goBtn = $("go");
  show("go", !!go);
  if (go) {
    goBtn.textContent = go[0];
    goBtn.classList.toggle("sec", go[2]);
    goBtn.disabled = busy || bringing;
  }
  setText("hint", go ? per(S.goNote) : canCheck ? per(S.passwordNote) : "");
  // the download's size, only when the button would download that release:
  // a development build, or no button, is offered nothing to download
  const rel = latest && latest.release;
  const downloads = go && rel && go[1].tag === rel.tag && rel.download_bytes;
  setText("foot-left", downloads ? S.download(Math.round(rel.download_bytes / 1e6)) : "");
  const btn = $("check");
  btn.disabled = busy || !canCheck;
  btn.textContent = busy ? S.checking : S.checkButton;
  $("from-folder").disabled = busy || bringing || st.kind !== "one";
  // a different iPod (or none): old results no longer apply
  const key = st.ipod ? st.ipod.disk : st.kind;
  if (key !== lastKey) show("result", false);
  lastKey = key;
  if (!$("options").hidden) renderOptions();
  markOverflow();
}

async function refresh(reread) {
  if (run) return;
  try {
    const v = await invoke("ipod_state", {
      latest: (latest && latest.release && latest.release.version) || null,
      reread: !!reread,
    });
    platform = v.platform;
    document.body.classList.toggle("windows", platform === "windows");
    if (!run) render(v);
  } catch (e) {
    deviceCard(null);
    message(S.searching, String(e));
  }
}

async function loadLatest() {
  try {
    latest = await invoke("latest_release");
    latestState = "ok";
  } catch {
    latestState = "error";
  }
  renderLatest();
  refresh(false);
}

function row(dl, label, value, bad) {
  if (value == null || value === "") return;
  const dt = document.createElement("dt");
  dt.textContent = label;
  const dd = document.createElement("dd");
  dd.textContent = value;
  if (bad) dd.className = "bad";
  dl.append(dt, dd);
}

// Stage 0's check results, with the bootloader never "Not installed" unless
// the disk was read and said so
function bootloaderText(s) {
  if (s.has_bootloader === true) return S.bootloaderYes(s.bootloader_bytes ?? "?", s.bootloader_known);
  if (s.has_bootloader === false) return S.bootloaderNo;
  return S.bootloaderUnknown;
}

function showResult(res) {
  const dl = $("result-rows");
  dl.replaceChildren();
  setText("result-head", S.resultHead);
  setText("result-raw-label", S.resultRaw);
  const r = S.rows;
  if (res.kind === "cancelled") {
    row(dl, "", S.cancelled);
    show("result-details", false);
  } else if (res.kind === "failed") {
    row(dl, "", S.failed(res.error), true);
    show("result-details", false);
  } else if (res.kind === "needs_full_disk_access") {
    fdaScreen(null);
    return;
  } else {
    const s = res.summary;
    if (s.model_number != null && view && view.state.ipod) {
      checkedModel = { disk: view.state.ipod.disk, number: s.model_number };
      deviceCard(view.state.ipod);
    }
    row(dl, r.refused, s.refused, true);
    row(dl, r.model, s.model, s.is_video === false);
    row(dl, r.format, s.format === "winpod" ? S.formatWin : s.format === "macpod" ? S.formatMac : s.format);
    row(dl, r.bootloader, bootloaderText(s), s.has_bootloader == null);
    if (s.fw_partition_bytes != null) row(dl, r.partition, S.bytes(s.fw_partition_bytes));
    if (s.sector_size != null) row(dl, r.sector, S.bytes(s.sector_size));
    if (s.osos_dev_offset != null) row(dl, r.osos, S.osos(hex(s.osos_dev_offset), hex(s.osos_len), hex(s.osos_entry_offset)));
    if (s.next_dev_offset != null) row(dl, r.next, hex(s.next_dev_offset));
    if (s.gap_after_osos != null) row(dl, r.gap, S.bytes(s.gap_after_osos), s.gap_after_osos < 0);
    if (s.max_bootloader_without_move != null) row(dl, r.maxBoot, S.bytes(s.max_bootloader_without_move));
    row(dl, r.method, s.method && (S.methods[s.method] || s.method));
    row(dl, r.patcherError, s.patcher_error, true);
    row(dl, r.directError, s.direct_error, true);
    setText("result-raw", res.report);
    show("result-details", true);
  }
  show("result", true);
  markOverflow();
}

async function check(afterFda) {
  if (busy || run) return;
  busy = true;
  note = "";
  $("check").disabled = true;
  $("check").textContent = S.checking;
  try {
    showResult(await invoke("check_ipod", { afterFda: !!afterFda }));
  } catch (e) {
    showResult({ kind: "failed", error: String(e) });
  } finally {
    busy = false;
    refresh(false);
  }
}

// ---------------------------------------------------------------- options

// One iPod as the main screen sees it: its disk, its card's name and size,
// and on Windows its volume's serial. Connected again under another disk
// number, it starts from what the iPod has.
function ipodKey(st) {
  const i = st && st.ipod;
  return i ? [i.disk, i.volume_name || "", i.disk_bytes || "", i.volume_serial ?? ""].join("|") : null;
}

// The one iPod whose state the main screen shows, with a volume to read
function optionsIpod() {
  const st = view && view.state;
  return st && st.kind === "one" && !["unreadable", "other_model"].includes(st.installed.kind) ? st : null;
}

// What the iPod has: on when its extra games are there
function gamesOnIpod() {
  return !!(view && view.games === "added");
}

// The switch's place for the current iPod: the person's, or else the iPod's
function gamesOn() {
  const st = optionsIpod();
  if (games && st && games.key === ipodKey(st)) return games.on;
  return gamesOnIpod();
}

// What a run is told: "add" or "remove" only when the person changed the
// switch from what the iPod has; otherwise the backend keeps the iPod's
function gamesChoice() {
  const st = optionsIpod();
  if (!games || !st || games.key !== ipodKey(st)) return null;
  if (games.on === gamesOnIpod() && view.games !== "not_chosen") return null;
  return games.on ? "add" : "remove";
}

function toggleGames() {
  const st = optionsIpod();
  if (!st) return;
  games = { key: ipodKey(st), on: !gamesOn() };
  renderOptions();
  if (view) render(view);
}

function renderOptions() {
  const o = S.options;
  setText("options-title", o.head);
  const st = optionsIpod();

  setText("games-title", o.games.title);
  setText("games-text", o.games.text);
  const sw = $("games-switch");
  sw.disabled = !st || bringing;
  sw.setAttribute("aria-checked", st && gamesOn() ? "true" : "false");
  show("games-hint", !st);
  setText("games-hint", st ? "" : o.games.noIpod);

  const f = o.folders;
  setText("folders-title", f.title);
  setText("folders-text", per(f.text));
  setText("folders-more", per(f.more));
  setText("folders-hint", per(f.hint));
  const go = $("folders-go");
  const hasRockWheel = !!st && ["rockwheel", "unfinished"].includes(st.installed.kind);
  go.textContent = per(f.go);
  go.disabled = bringing || !!run || !hasRockWheel;
  const status = $("folders-status");
  if (bringing) {
    status.className = "status";
    status.textContent = per(f.reading);
    status.title = "";
  } else if (!status.dataset.kept) {
    // the last result stays until the sheet is opened again
    status.className = "status";
    status.textContent = st && !hasRockWheel ? f.needsRockWheel : "";
    status.title = "";
  }

  setText("covers-title", o.covers.title);
  setText("covers-text", o.covers.text);
  setText("covers-hint", o.covers.hint);

  $("from-folder").disabled = busy || bringing || !!run || !(view && view.state.kind === "one");
  setText("options-done", o.done);
}

function openOptions() {
  if (run) return;
  const status = $("folders-status");
  if (!bringing) {
    status.textContent = "";
    delete status.dataset.kept;
    show("folders-open", false);
  }
  renderOptions();
  show("options", true);
  const sw = $("games-switch");
  (sw.disabled ? $("options-done") : sw).focus();
}

function closeOptions() {
  show("options", false);
  $("options-open").focus();
}

async function bringFolders() {
  if (bringing || run) return;
  bringing = true;
  const status = $("folders-status");
  show("folders-open", false);
  renderOptions();
  if (view) render(view);
  let res;
  try {
    res = await invoke("bring_folders");
  } catch (e) {
    res = { kind: "failed", code: "generic", detail: String(e) };
  }
  bringing = false;
  const f = S.options.folders;
  if (res.kind === "done") {
    status.className = "status ok";
    status.textContent = f.done(res.folders, res.playlists);
  } else if (res.kind === "no_folders") {
    status.className = "status";
    status.textContent = per(f.none);
  } else {
    status.className = "status bad";
    status.textContent = per(f.errors[res.code] || f.errors.generic);
    status.title = res.detail || "";
    show("folders-open", platform === "mac" && res.code === "not_allowed");
    setText("folders-open", f.openAutomation);
  }
  status.dataset.kept = "1";
  renderOptions();
  if (view) render(view);
}

// ---------------------------------------------------------------- a run

function stepEl(name) {
  return document.querySelector(`#steps li[data-step="${name}"]`);
}

function setStep(name, state, title, m) {
  const li = stepEl(name);
  const ic = li.querySelector(".ic");
  ic.className = "ic " + (state === "done" ? "done" : state === "now" ? "now" : "todo");
  ic.textContent = state === "done" ? "✓" : "";
  li.classList.toggle("wait", state === "todo");
  if (title != null) li.querySelector(".t").textContent = title;
  if (m != null) li.querySelector(".m").textContent = m;
  if (state !== "now") li.querySelector(".bar2").hidden = true;
  if (state !== "todo") li.hidden = false;
}

function setBar(name, frac) {
  const bar = stepEl(name).querySelector(".bar2");
  bar.hidden = false;
  bar.querySelector("i").style.width = `${Math.max(0, Math.min(1, frac)) * 100}%`;
}

function runHead() {
  if (!run.version) return run.fromFolder ? S.run.headFolder : S.run.headUpdate(run.tag || "");
  return run.finishing ? S.run.headFinish(run.version) : S.run.headUpdate(run.version);
}

function startScreen() {
  const v = run.version || (run.tag ? run.tag.replace(/^v/, "") : "");
  setText("run-head", runHead());
  setText("run-sub", S.run.sub);
  setText("run-note", "");
  setStep("files", "now", run.fromFolder ? S.run.files.nowFolder : `${S.run.files.now} ${v}`, "");
  setStep("ipod", "todo", S.run.ipod.now, "");
  setStep("prepare", "todo", S.run.prepare.now, "");
  stepEl("prepare").hidden = true;
  setStep("copy", "todo", S.run.copy(v), "");
  setStep("check", "todo", S.run.check, "");
  setStep("eject", "todo", per(S.run.eject), "");
  const stop = $("stop");
  stop.textContent = S.run.stop;
  stop.disabled = false;
  screen("run");
}

async function start(args) {
  if (run || bringing) return;
  note = "";
  run = {
    tag: args.tag || null,
    folder: args.folder || null,
    // the switch's choice for this iPod; Continue and Try Again keep the run's
    games: "games" in args ? args.games : gamesChoice(),
    finishing: !!args.finishing,
    checkOnly: !!args.checkOnly,
    afterFda: !!args.afterFda,
    fromFolder: !!args.folder,
    version: null,
  };
  startScreen();
  try {
    await invoke("start_install", {
      tag: run.tag,
      folder: run.folder,
      games: run.games,
      checkOnly: run.checkOnly,
      afterFda: run.afterFda,
    });
  } catch (e) {
    failScreen({ step: "files", code: "generic", detail: String(e), can_continue: false, report: String(e) });
  }
}

function onEvent(e) {
  if (!run) return;
  const v = run.version || "";
  switch (e.kind) {
    case "begin":
      run.version = e.version;
      setText("run-head", runHead());
      setStep("copy", null, S.run.copy(e.version));
      break;
    case "step":
      if (e.step === "files" && e.state === "done") {
        setStep("files", "done", run.fromFolder ? S.run.files.doneFolder : S.run.files.done, "");
      } else if (e.step === "ipod") {
        if (e.state === "now") setStep("ipod", "now", S.run.ipod.now, per(S.run.ipod.nowNote));
        else setStep("ipod", "done", S.run.ipod.done, S.run.ipod.doneNote);
      } else if (e.step === "prepare") {
        if (e.state === "now") {
          setStep("ipod", "done", null, S.run.ipod.doneNoteFirst);
          setStep("prepare", "now", S.run.prepare.now, per(S.run.prepare.nowNote));
        } else {
          setStep("prepare", "done", S.run.prepare.done, S.run.prepare.doneNote);
        }
      } else if (e.step === "copy") {
        setStep("copy", e.state, S.run.copy(v));
      } else if (e.step === "check") {
        setStep("check", e.state, S.run.check);
      } else if (e.step === "eject") {
        setStep("eject", e.state, per(S.run.eject));
        $("stop").disabled = true;
      }
      break;
    case "progress": {
      const frac = e.total ? e.done / e.total : 0;
      setBar(e.step, frac);
      const li = stepEl(e.step).querySelector(".m");
      if (e.step === "files") li.textContent = e.total ? S.run.mbOf(mb(e.done), mb(e.total)) : "";
      else li.textContent = S.run.filesOf(e.files_done, e.files_total);
      break;
    }
    case "done":
      doneScreen(e);
      break;
    case "cancelled":
      endRun();
      note = S.cancelledNote;
      screen("main");
      refresh(true);
      break;
    case "needs_full_disk_access":
      fdaScreen(endRun());
      break;
    case "stopped":
      stoppedScreen(e);
      break;
    case "failed":
      failScreen(e);
      break;
  }
}

function endRun() {
  const r = run;
  run = null;
  return r;
}

function doneScreen(e) {
  endRun();
  // the choice is on the iPod now: the switch reads it from there
  games = null;
  setText("done-head", S.done.head(e.version));
  const ej = e.ejected;
  setText(
    "done-sub",
    ej.kind === "ejected" ? per(S.done.ejected) : ej.kind === "busy" ? per(S.done.busy)(ej.by) : per(S.done.notEjected)
  );
  const extra = [];
  if (e.first_install) {
    show("done-next", false);
    const ol = $("done-steps");
    ol.replaceChildren(
      ...per(S.done.firstSteps).map((t) => {
        const li = document.createElement("li");
        li.textContent = t;
        return li;
      })
    );
    show("done-steps", true);
    extra.push(S.done.firstNote);
  } else {
    show("done-next", true);
    show("done-steps", false);
    setText("done-next", S.done.next(e.version));
  }
  if (e.games_missing) extra.push(S.done.gamesMissing);
  if (e.rewritten > 0) extra.push(S.done.rewritten(e.rewritten));
  show("done-extra", extra.length > 0);
  setText("done-extra", extra.join(" "));
  setText("done-ok", S.done.button);
  screen("done");
}

// The error screen; Continue starts the same run again (only the check, when
// that is what failed)
function failScreen(e) {
  const r = endRun() || {};
  lastFailure = { e, run: r };
  const t = S.errors[e.code] || S.errors.generic;
  setText("err-head", val(t.head, e));
  setText("err-text", val(t.text, e));
  setText("err-details-label", S.details);
  setText("err-detail", e.detail || "");
  show("err-details", !!e.detail);
  const copy = $("err-copy");
  copy.textContent = S.copyReport;
  copy.disabled = !e.report;
  setText("err-back", S.back);
  show("err-continue", !!e.can_continue);
  setText("err-continue", S.continueButton);
  screen("error");
}

function stoppedScreen(e) {
  const r = endRun() || {};
  lastFailure = { e: { can_continue: e.unfinished, step: e.step }, run: r };
  setText("err-head", S.stopped.head);
  setText("err-text", e.unfinished ? S.stopped.text : S.stopped.textEarly);
  show("err-details", false);
  $("err-copy").disabled = true;
  setText("err-copy", S.copyReport);
  setText("err-back", S.back);
  show("err-continue", !!e.unfinished);
  setText("err-continue", S.finishButton);
  screen("error");
}

function fdaScreen(fromRun) {
  fdaRun = fromRun;
  setText("fda-head", S.fda.head);
  setText("fda-text", S.fda.text);
  const ol = $("fda-steps");
  ol.replaceChildren(
    ...S.fda.steps.map((s) => {
      const li = document.createElement("li");
      li.textContent = s;
      return li;
    })
  );
  setText("fda-note", S.fda.note);
  setText("fda-open", S.fda.open);
  setText("fda-again", S.fda.again);
  setText("fda-back", S.back);
  screen("fda");
}

async function copyReport() {
  const text = lastFailure && lastFailure.e && lastFailure.e.report;
  if (!text) return;
  let ok = false;
  try {
    await navigator.clipboard.writeText(text);
    ok = true;
  } catch {
    // older WebViews: a selected text area and the copy command
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.append(ta);
    ta.select();
    ok = document.execCommand("copy");
    ta.remove();
  }
  if (ok) {
    const b = $("err-copy");
    b.textContent = S.copied;
    setTimeout(() => (b.textContent = S.copyReport), 1500);
  }
}

function backToMain() {
  lastFailure = null;
  screen("main");
  refresh(true);
}

async function fromFolder() {
  if (run || busy || bringing) return;
  show("options", false);
  let folder = null;
  try {
    folder = await invoke("pick_folder");
  } catch {
    folder = null;
  }
  if (folder) start({ folder });
}

async function showAbout() {
  setText("about-title", S.aboutText.title);
  setText("about-licence", S.aboutText.licence);
  setText("about-network", S.aboutText.network);
  setText("about-close", S.aboutText.close);
  try {
    const a = await invoke("about");
    setText("about-version", `${S.aboutText.version(a.version)} · ${a.system}`);
  } catch {
    setText("about-version", "");
  }
  show("about", true);
}

// ---------------------------------------------------------------- wiring

setText("foot-right", S.footChecks);
setText("check", S.checkButton);
setText("from-folder", S.fromFolder);
setText("options-open", S.optionsLink);
setText("about-open", S.about);
$("check").addEventListener("click", () => check(false));
$("from-folder").addEventListener("click", fromFolder);
$("go").addEventListener("click", () => {
  const go = view && view.state.kind === "one" ? goFor(view.offer) : null;
  if (go && !busy) start(go[1]);
});
$("stop").addEventListener("click", async () => {
  $("stop").disabled = true;
  setText("run-note", S.run.stopping);
  try {
    await invoke("stop_install");
  } catch {
    // the run ends by itself
  }
});
$("done-ok").addEventListener("click", backToMain);
$("err-back").addEventListener("click", backToMain);
$("err-copy").addEventListener("click", copyReport);
$("err-continue").addEventListener("click", () => {
  const f = lastFailure;
  if (!f || !f.run) return backToMain();
  const r = f.run;
  const pastFiles = f.e && ["copy", "check"].includes(f.e.step);
  start({
    tag: r.tag,
    folder: r.folder,
    games: r.games ?? null,
    finishing: r.finishing || pastFiles,
    checkOnly: !!(f.e && f.e.check_only),
  });
});
$("fda-back").addEventListener("click", backToMain);
$("fda-again").addEventListener("click", () => {
  const r = fdaRun;
  fdaRun = null;
  if (r) {
    start({ tag: r.tag, folder: r.folder, games: r.games ?? null, finishing: r.finishing, afterFda: true });
  } else {
    screen("main");
    check(true);
  }
});
$("fda-open").addEventListener("click", () => invoke("open_privacy_settings").catch(() => {}));
$("about-open").addEventListener("click", showAbout);
$("options-open").addEventListener("click", openOptions);
$("options-done").addEventListener("click", closeOptions);
$("options").addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeOptions();
});
$("games-switch").addEventListener("click", toggleGames);
$("folders-go").addEventListener("click", bringFolders);
$("folders-open").addEventListener("click", () => invoke("open_privacy_settings", { pane: "automation" }).catch(() => {}));
$("message-link").addEventListener("click", () => invoke("open_help", { topic: "mac_format" }).catch(() => {}));
$("about-close").addEventListener("click", () => show("about", false));

listen("install", (ev) => onEvent(ev.payload));
window.addEventListener("resize", markOverflow);
// a Details opened or closed changes the height
document.addEventListener("toggle", markOverflow, true);
deviceCard(null);
message(S.searching, "");
screen("main");
refresh(false);
loadLatest();
setInterval(() => {
  if (!busy && !run && document.visibilityState === "visible") refresh(false);
}, POLL_MS);
window.addEventListener("focus", () => {
  if (!busy && !run) refresh(false);
});

"use strict";

// The rail, the palette, the purpose line and the settings this browser keeps,
// driven by Node over a DOM small enough to fit in this file. Run by
// `tests/viewer.rs`, with the page as its one argument.
//
// What it holds the page to is what the redesign decided and what a browser
// would otherwise be the only witness of: a hash in front of every channel
// name, pinned channels first in the order this browser keeps them, unread
// carried by weight as well as by a badge, a closed channel marked with the
// struck hash and never with a padlock, a palette that filters the list the
// page is already holding, and a purpose edited in place against PATCH.
//
// The script is taken out of the page and run as it ships. Nothing here
// renders anything: an element is a bag of properties, and what is asserted is
// the HTML the page puts into them and the requests it makes.

const assert = require("assert");
const fs = require("fs");
const vm = require("vm");

const ME = "surdy@web";

const page = fs.readFileSync(process.argv[2], "utf8");
// The page's own script is the last one in it: there is a small script in the
// head too, which paints the theme before the stylesheet is read.
const open = page.lastIndexOf("<script>");
const script = page.slice(open + "<script>".length, page.indexOf("</script>", open));

/// The channels this world serves, with the unread the page draws a badge
/// from: `newest_id` less `read_cursor`, as `GET /channels?as=` carries them.
//
// `present` is the count of participants that have not left, which is what a
// quiet channel has none of, and `joins` is how many joins the transcript
// holds, of which a quiet channel has at least two: `still-heron` is a handoff
// that has been taken and left by both sides, `lone-heron` is one posted and
// not yet taken — one join, nobody present, and the case ADR-0012 keeps in
// view — and `madari-relay` is minted and joined by nobody, which is the case
// the fold must not swallow either.
const CHANNELS = [
  { name: "xlaptop-1", state: "open", purpose: "cross-laptop wake test", newest_id: 6, read_cursor: 6, present: 2, joins: 2 },
  { name: "ops", state: "open", purpose: "backup failures land here", newest_id: 13, read_cursor: 1, present: 1, joins: 3 },
  { name: "brisk-otter", state: "open", purpose: "the auth refactor", newest_id: 4, read_cursor: 1, present: 2, joins: 2 },
  { name: "madari-relay", state: "open", purpose: null, newest_id: 0, read_cursor: 0, present: 0, joins: 0 },
  { name: "notes-method", state: "closed", purpose: "how the vault gets written", newest_id: 1, read_cursor: 0, present: 0, joins: 1 },
  { name: "deploy-quadhost", state: "open", purpose: "rolling it out", newest_id: 0, read_cursor: 0, present: 1, joins: 1 },
  { name: "still-heron", state: "open", purpose: "handoff: the importer", newest_id: 6, read_cursor: 6, present: 0, joins: 2 },
  { name: "lone-heron", state: "open", purpose: "handoff: the exporter", newest_id: 3, read_cursor: 3, present: 0, joins: 1 }
];

function element(id) {
  const node = {
    id,
    value: "",
    textContent: "",
    title: "",
    innerHTML: "",
    hidden: false,
    disabled: false,
    dataset: {},
    style: {},
    scrollTop: 0,
    scrollHeight: 1000,
    clientHeight: 500,
    classes: new Set(),
    classList: {
      toggle: (name, on) => (on ? node.classes.add(name) : node.classes.delete(name)),
      add: (name) => node.classes.add(name),
      remove: (name) => node.classes.delete(name),
      contains: (name) => node.classes.has(name)
    },
    listeners: {},
    addEventListener(type, fn) {
      (node.listeners[type] = node.listeners[type] || []).push(fn);
    },
    fire(type, event) {
      for (const fn of node.listeners[type] || []) fn(event);
    },
    querySelectorAll: (selector) => (node.groups && node.groups[selector]) || [],
    // One stub per selector, kept, so a handler the page attaches to something
    // it found can be invoked by a test. The page checks the HTML it wrote
    // before it looks, so a stub for a selector that matched nothing is never
    // reached by anything but a test that went looking for it.
    querySelector(selector) {
      node.found = node.found || {};
      if (!node.found[selector]) node.found[selector] = element(selector);
      return node.found[selector];
    },
    getBoundingClientRect: () => ({ top: 0, bottom: 0, left: 0, right: 0, width: 0, height: 0 }),
    scrollIntoView() {},
    attributes: {},
    setAttribute(name, value) { node.attributes[name] = value; },
    append() {},
    remove() {},
    showModal() {},
    close() {},
    select() {},
    focus() {}
  };
  return node;
}

function world(options) {
  options = options || {};
  const elements = new Map();
  const requests = [];
  const byId = (id) => {
    if (!elements.has(id)) elements.set(id, element(id));
    return elements.get(id);
  };

  const document = {
    hidden: false,
    title: "",
    listeners: {},
    activeElement: null,
    getElementById: byId,
    // What the theme is stamped on, before the stylesheet is read.
    documentElement: { dataset: {}, style: {} },
    querySelector: () => null,
    // The row menu is built with createElement and appended to a body that
    // keeps nothing, so the last one made is held here: it is the only handle
    // a test has on a popup the page owns.
    createElement: () => (document.made = element("made")),
    made: null,
    body: { append() {} },
    addEventListener(type, fn) {
      (document.listeners[type] = document.listeners[type] || []).push(fn);
    }
  };

  const json = (body) => Promise.resolve({
    ok: true,
    status: 200,
    text: () => Promise.resolve(JSON.stringify(body))
  });

  const about = (url) => (url.match(/^\/channels\/([^/?]+)/) || [])[1];
  const held = () => new Promise(() => {});

  function fetch(url, init) {
    requests.push({ url, init });
    if (url.split("?")[0] === "/channels") return json({ channels: channels });
    const leaving = url.match(/^\/channels\/([^/]+)\/participants\/([^/]+)\/leave$/);
    if (leaving) {
      return json({
        channel: leaving[1],
        identity: decodeURIComponent(leaving[2]),
        left: true,
        channel_state: "open",
        participant: { identity: decodeURIComponent(leaving[2]), away: true }
      });
    }
    if (/\/messages\?.*hold=/.test(url)) return held();
    if (/\/messages\?/.test(url)) return json({ messages: options.messages || [] });
    if (/\/participants$/.test(url)) {
      // Nobody has joined yet is the state every channel starts in.
      if (options.joined === false) return json({ participants: [] });
      if (options.participants) return json({ participants: options.participants, overdue: options.overdue });
      return json({
        participants: [{
          identity: ME, name: "surdy", host: "web", harness: "web",
          cwd: null, away: false, read_cursor: 0, joined_at: "2026-09-06T09:00:00Z"
        }]
      });
    }
    if (/^\/channels\/[^/]+$/.test(url) && (!init || (init.method || "GET") === "GET")) {
      const found = channels.find((channel) => channel.name === about(url));
      return json({ channel: found });
    }
    // The purpose being set: the one PATCH the page makes.
    if (/^\/channels\/[^/]+$/.test(url) && init.method === "PATCH") {
      const sent = JSON.parse(init.body);
      const found = channels.find((channel) => channel.name === about(url));
      return json(Object.assign({}, found, { purpose: sent.purpose }));
    }
    throw new Error("the page asked for " + url + ", which this DOM knows nothing about");
  }

  // The channels this world serves. A case can hand it none, or a set nobody
  // has joined — both are states the page is in on somebody's first visit and
  // neither was covered until a shipped bug lived in one.
  const channels = options.channels || CHANNELS;

  const kept = { "saneha.pins": JSON.stringify(options.pins || []) };
  // Both folding groups are shut unless a test says otherwise, which is how a
  // browser meets them.
  if (options.showClosed) kept["saneha.closed"] = "open";
  if (options.showQuiet) kept["saneha.quiet"] = "open";
  if (options.name !== null) kept["saneha.name"] = "surdy";
  if (options.theme) kept["saneha.theme"] = options.theme;

  // The settings sheet asks the dialog for its segments by attribute, so the
  // dialog is the one element here that answers a querySelectorAll.
  const segment = (attribute, value) => {
    const node = element(attribute + ":" + value);
    node.dataset[attribute === "data-theme-pick" ? "themePick" : "rowsPick"] = value;
    node.setAttribute = (name, on) => { node.pressed = on; };
    return node;
  };
  // The handle on every row, one per channel this world serves. The rail
  // attaches the menu to these after it draws, and without them the row menu
  // — where pinning, copying, leaving and closing all live — is unreachable
  // from a test, which is why nothing had ever driven it.
  byId("channelList").groups = {
    ".more2": channels.map((channel) => {
      const node = element("more2:" + channel.name);
      node.dataset.menu = channel.name;
      return node;
    })
  };

  byId("settingsDialog").groups = {
    "[data-theme-pick]": ["system", "light", "dark"].map((v) => segment("data-theme-pick", v)),
    "[data-rows-pick]": ["purpose", "name"].map((v) => segment("data-rows-pick", v))
  };

  // What the machine is asking for, and somebody able to change its mind.
  const watchers = [];
  const media = {
    matches: false,
    addEventListener: (type, fn) => watchers.push(fn)
  };
  const beats = [];
  const sandbox = {
    document,
    // The menu is placed against the handle and pulled back inside the window,
    // so the window has to have a size for the arithmetic to mean anything.
    window: { addEventListener() {}, matchMedia: () => media, innerWidth: 1280, innerHeight: 900 },
    location: { pathname: options.at ? "/c/" + options.at : "/", reload() {} },
    history: { pushState() {} },
    localStorage: {
      getItem: (key) => {
        if (options.refuseStorage) throw new Error("storage is not available here");
        return key in kept ? kept[key] : null;
      },
      setItem: (key, value) => {
        if (options.refuseStorage) throw new Error("storage is not available here");
        kept[key] = value;
      },
      removeItem: (key) => {
        if (options.refuseStorage) throw new Error("storage is not available here");
        delete kept[key];
      }
    },
    matchMedia: () => media,
    fetch,
    AbortController,
    confirm: () => true,
    console,
    CSS: { escape: (text) => text },
    navigator: {},
    crypto,
    setTimeout,
    clearTimeout,
    setInterval: (fn) => beats.push(fn),
    clearInterval() {}
  };
  sandbox.window.document = document;

  return {
    sandbox,
    kept,
    requests,
    /// The timer the page refreshes the channel list on, going off.
    async beat() {
      for (const fn of beats) fn();
      await this.settle();
    },
    el: byId,
    rail: () => byId("channelList").innerHTML,
    /// One row's handle, clicked: the menu the page then builds is the last
    /// element it made.
    openMenu(name) {
      const handle = byId("channelList").groups[".more2"].find((node) => node.dataset.menu === name);
      assert.ok(handle && handle.onclick, "the row for " + name + " has a handle to click");
      handle.onclick({ stopPropagation() {} });
      assert.ok(document.made, "a menu was built");
      return document.made;
    },

    /// One item of the menu now open, by what it does.
    menuItem(what) {
      assert.ok(document.made, "no menu is open");
      return document.made.found && document.made.found['[data-do="' + what + '"]'];
    },

    /// The quiet group's heading, clicked.
    foldQuiet() {
      const button = byId("channelList").found && byId("channelList").found["#qg"];
      assert.ok(button && button.onclick, "the quiet heading is there to click");
      button.onclick();
    },

    /// The closed group's heading, clicked.
    foldClosed() {
      const button = byId("channelList").found && byId("channelList").found["#cg"];
      assert.ok(button && button.onclick, "the closed heading is there to click");
      button.onclick();
    },
    /// One segment of one settings control, clicked.
    pick(which, value) {
      const key = which === "theme" ? "[data-theme-pick]" : "[data-rows-pick]";
      const found = byId("settingsDialog").groups[key]
        .find((node) => node.dataset[which === "theme" ? "themePick" : "rowsPick"] === value);
      assert.ok(found, "there is a " + value + " segment");
      found.onclick();
    },
    /// The machine changing its mind about the theme, which is what an
    /// evening is.
    systemGoesDark() {
      media.matches = true;
      for (const fn of watchers) fn();
    },
    async settle() {
      for (let turn = 0; turn < 20; turn += 1) {
        await new Promise((done) => setTimeout(done, 0));
      }
    }
  };
}

async function run(options) {
  const it = world(options);
  vm.createContext(it.sandbox);
  vm.runInContext(script, it.sandbox);
  await it.settle();
  return it;
}

/// The rows of the rail, in order, each as its name and the classes on it.
function rows(html) {
  const found = [];
  const pattern = /<div class="(ch[^"]*)" data-channel="([^"]+)"/g;
  let match;
  while ((match = pattern.exec(html))) found.push({ name: match[2], classes: match[1].split(" ") });
  return found;
}

/// The group headings, in order.
function groups(html) {
  return [...html.matchAll(/<(?:div|button)[^>]*class="grp"[^>]*>.*?<span>([^<]+)<\/span>/g)].map(
    (match) => match[1]
  );
}

(async () => {
  // ---- every channel is a hash and a name -------------------------------
  {
    const it = await run({ showClosed: true });
    const html = it.rail();
    assert.ok(
      html.includes('<span class="hs">#</span><span class="cc">'),
      "an open channel is drawn as a hash and then its name"
    );
    assert.ok(!/padlock|#lk/.test(html), "the padlock is gone from the rail");
    assert.ok(
      html.includes('href="#sk"'),
      "a closed channel carries the struck hash"
    );
  }

  // ---- unread is weight and a badge, and only for open channels ---------
  {
    const it = await run({ showClosed: true });
    const by = new Map(rows(it.rail()).map((row) => [row.name, row.classes]));
    assert.ok(by.get("ops").includes("un"), "a channel with unread messages is marked unread");
    assert.ok(by.get("brisk-otter").includes("un"), "and so is the other one");
    assert.ok(!by.get("xlaptop-1").includes("un"), "a channel read to the end is not");
    assert.ok(!by.get("madari-relay").includes("un"), "and neither is an empty one");
    assert.ok(
      by.get("notes-method").includes("cl") && !by.get("notes-method").includes("un"),
      "a closed channel is closed and never unread: there is nothing more coming"
    );
    assert.ok(it.rail().includes('<span class="bdg">12</span>'), "the count is what is behind");
  }

  // ---- with no pins, the order is the one it always was ------------------
  {
    const it = await run({ showClosed: true });
    assert.deepStrictEqual(
      rows(it.rail()).map((row) => row.name),
      ["brisk-otter", "deploy-quadhost", "lone-heron", "madari-relay", "ops", "xlaptop-1", "notes-method"],
      "open first and then by name, with the closed ones under their heading"
    );
    assert.deepStrictEqual(groups(it.rail()), ["Quiet", "Closed"], "and no headings above them");
  }

  // ---- the closed group folds, and is shut when nobody has said ---------
  {
    const it = await run({});
    const html = it.rail();
    assert.deepStrictEqual(
      rows(html).map((row) => row.name),
      ["brisk-otter", "deploy-quadhost", "lone-heron", "madari-relay", "ops", "xlaptop-1"],
      "the closed one is not drawn until it is asked for"
    );
    assert.ok(html.includes('aria-expanded="false"'), "and the heading says so: " + html);
    assert.ok(
      html.includes('<span class="ct">1</span>'),
      "the count stands in for the names: " + html
    );
  }

  // ---- clicking it unfolds it, and the browser keeps that ---------------
  {
    const it = await run({});
    it.foldClosed();
    assert.ok(
      rows(it.rail()).some((row) => row.name === "notes-method"),
      "the closed one is drawn after the heading is clicked"
    );
    assert.ok(it.rail().includes('aria-expanded="true"'));
    assert.strictEqual(it.kept["saneha.closed"], "open", "and the browser keeps it");

    it.foldClosed();
    assert.ok(
      !rows(it.rail()).some((row) => row.name === "notes-method"),
      "clicking again folds it back"
    );
    assert.ok(
      !("saneha.closed" in it.kept),
      "and shut is the absence of a preference rather than a second value"
    );
  }

  // ---- a channel nobody is in folds away under Quiet --------------------
  //
  // This is what a taken handoff looks like the moment it is taken: both
  // sides have left, the taker's join is the second one, nothing is closed,
  // and the rail stops showing it. The
  // row is otherwise an ordinary open one — no struck hash, no state — since
  // one join brings it straight back.
  {
    const it = await run({});
    assert.ok(
      !rows(it.rail()).some((row) => row.name === "still-heron"),
      "a channel every participant has left is not drawn until it is asked for"
    );
    assert.ok(
      groups(it.rail()).includes("Quiet"),
      "but its heading is, with the count on it: " + it.rail()
    );

    const shown = await run({ showQuiet: true });
    const row = rows(shown.rail()).find((each) => each.name === "still-heron");
    assert.ok(row, "and unfolding draws it");
    assert.ok(
      !row.classes.includes("cl"),
      "a quiet channel is open: it carries no closed mark, because nothing was closed"
    );
  }

  // ---- a channel nobody has joined yet is not quiet ----------------------
  //
  // The guard on the fold. `madari-relay` has been minted and joined by
  // nobody, so it has nobody present — and folding it would take a channel
  // away from the person who just made it, which is the opposite of the point.
  {
    const it = await run({});
    assert.ok(
      rows(it.rail()).some((row) => row.name === "madari-relay"),
      "a channel with no transcript stays where the person who minted it is looking"
    );
  }

  // ---- a handoff nobody has taken is not quiet either --------------------
  //
  // The other guard, ADR-0012's. `lone-heron` has a transcript and nobody
  // present, exactly as `still-heron` does — but only one join, so nobody
  // has arrived since it was written. It is waiting, and the person waiting
  // on it is looking under Open.
  {
    const it = await run({});
    assert.ok(
      rows(it.rail()).some((row) => row.name === "lone-heron"),
      "a handoff posted and not yet taken stays in view: " + it.rail()
    );
    assert.ok(
      it.rail().includes('<span class="ct">1</span>'),
      "and the quiet count is the taken one alone: " + it.rail()
    );
  }

  // ---- the two folds are kept apart from each other ---------------------
  {
    const it = await run({});
    it.foldQuiet();
    assert.ok(
      rows(it.rail()).some((row) => row.name === "still-heron"),
      "the quiet one is drawn after its own heading is clicked"
    );
    assert.ok(
      !rows(it.rail()).some((row) => row.name === "notes-method"),
      "and the closed pile stays shut: wanting one is not wanting the other"
    );
    assert.strictEqual(it.kept["saneha.quiet"], "open", "the browser keeps them separately");
    assert.ok(!("saneha.closed" in it.kept));

    it.foldQuiet();
    assert.ok(
      !("saneha.quiet" in it.kept),
      "and shut is the absence of a preference rather than a second value"
    );
  }

  // ---- a quiet channel being read does not vanish under its own group ---
  {
    const it = await run({ at: "still-heron" });
    assert.ok(
      rows(it.rail()).some((row) => row.name === "still-heron"),
      "the channel on screen is in the rail even with the group shut"
    );
  }

  // ---- leaving from the rail is how a person makes a channel quiet ------
  //
  // The row menu had never been driven by a test at all; these are the first,
  // and the reason is that leaving is the one thing in it that a person could
  // not do from the viewer before.
  {
    const it = await run({});
    const menu = it.openMenu("ops");
    assert.ok(
      menu.innerHTML.includes('data-do="leave"'),
      "an open channel this browser has posted in offers to leave it: " + menu.innerHTML
    );
    assert.ok(
      menu.innerHTML.indexOf('data-do="leave"') < menu.innerHTML.indexOf('data-do="close"'),
      "above close, which is the one-way half of the pair"
    );

    it.menuItem("leave").onclick();
    await it.settle();
    const asked = it.requests.filter((request) => /\/leave$/.test(request.url));
    assert.strictEqual(asked.length, 1, "one leave, for this identity in this channel");
    assert.strictEqual(asked[0].url, "/channels/ops/participants/surdy%40web/leave");
    assert.strictEqual(asked[0].init.method, "POST");
    assert.ok(!asked[0].init.body, "the identity is in the path, so there is no body to send");
  }

  // ---- nothing to leave where this browser has never posted -------------
  //
  // A read cursor is in the listing only for an identity that has joined, and
  // the viewer joins on its first message rather than on being opened — so
  // reading a channel here never puts the item in the menu.
  {
    const it = await run({
      channels: [{ name: "xlaptop-1", state: "open", purpose: "the wake test", newest_id: 6, present: 1, joins: 2 }]
    });
    const menu = it.openMenu("xlaptop-1");
    assert.ok(
      !menu.innerHTML.includes('data-do="leave"'),
      "a channel with no cursor for this browser has nothing to leave: " + menu.innerHTML
    );
    assert.ok(menu.innerHTML.includes('data-do="close"'), "and closing, which takes no participant, stays");
  }

  // ---- a closed channel is not left, because a leave is a message -------
  {
    const it = await run({ showClosed: true });
    const menu = it.openMenu("notes-method");
    assert.ok(!menu.innerHTML.includes('data-do="leave"'));
    assert.ok(!menu.innerHTML.includes('data-do="close"'), "nor closed twice");
  }

  // ---- a closed channel being read does not vanish under its own group --
  {
    const it = await run({ at: "notes-method" });
    assert.ok(
      rows(it.rail()).some((row) => row.name === "notes-method"),
      "the channel on screen is in the rail even with the group shut"
    );
    assert.ok(
      it.rail().includes('aria-expanded="true"'),
      "the heading admits it is open rather than lying about the fold"
    );
  }

  // ---- pinned channels come first, in the order they were pinned --------
  {
    const it = await run({ pins: ["ops", "xlaptop-1"], showClosed: true });
    assert.deepStrictEqual(
      rows(it.rail()).map((row) => row.name),
      ["ops", "xlaptop-1", "brisk-otter", "deploy-quadhost", "lone-heron", "madari-relay", "notes-method"],
      "the pinned two are first, in their kept order and not sorted"
    );
    assert.deepStrictEqual(groups(it.rail()), ["Pinned", "Open", "Quiet", "Closed"]);
  }

  // ---- a pin naming a channel that is gone holds no place ---------------
  {
    const it = await run({ pins: ["deleted-elsewhere", "ops"] });
    assert.deepStrictEqual(
      rows(it.rail()).map((row) => row.name)[0],
      "ops",
      "a pin on a channel that no longer exists is skipped rather than drawn"
    );
    assert.ok(!it.rail().includes("deleted-elsewhere"));
  }

  // ---- storage that is not a list of names leaves the rail unpinned -----
  {
    const it = await run({});
    it.kept["saneha.pins"] = "{not json";
    const again = await run({});
    assert.deepStrictEqual(groups(again.rail()), ["Quiet", "Closed"], "nothing is pinned and nothing is broken");
  }

  // ---- the head of an open channel ---------------------------------------
  {
    const it = await run({ at: "xlaptop-1" });
    assert.ok(
      it.el("channelName").innerHTML.includes('<span class="hs">#</span>xlaptop-1'),
      "the head is a hash and the name too"
    );
    assert.strictEqual(it.el("channelPurpose").textContent, "cross-laptop wake test");
    assert.strictEqual(it.el("channelPurpose").disabled, false, "an open channel's purpose is editable");
  }

  // ---- a channel with no purpose asks for one ---------------------------
  {
    const it = await run({ at: "madari-relay" });
    assert.strictEqual(
      it.el("channelPurpose").textContent,
      "say what this channel is for",
      "an empty purpose invites the line rather than leaving a gap"
    );
    assert.ok(it.el("channelPurpose").classes.has("none"));
  }

  // ---- a closed channel keeps the purpose it had, uneditable ------------
  {
    const it = await run({ at: "notes-method" });
    assert.strictEqual(it.el("channelPurpose").textContent, "how the vault gets written");
    assert.strictEqual(
      it.el("channelPurpose").disabled,
      true,
      "a closed channel is the record of a conversation that is over"
    );
    assert.strictEqual(it.el("purposeEditBtn").hidden, true);
  }

  // ---- editing the purpose sends one PATCH, as this person --------------
  {
    const it = await run({ at: "xlaptop-1" });
    it.el("channelPurpose").onclick();
    assert.strictEqual(it.el("purposeEdit").hidden, false, "the line becomes an input");
    assert.strictEqual(it.el("purposeInput").value, "cross-laptop wake test", "carrying what was there");

    it.el("purposeInput").value = "cross-laptop wake test, rung one";
    it.el("purposeInput").fire("keydown", { key: "Enter", preventDefault() {} });
    await it.settle();

    const patches = it.requests.filter((request) => request.init && request.init.method === "PATCH");
    assert.strictEqual(patches.length, 1, "one PATCH, and only one");
    assert.strictEqual(patches[0].url, "/channels/xlaptop-1");
    assert.deepStrictEqual(JSON.parse(patches[0].init.body), {
      by: ME,
      purpose: "cross-laptop wake test, rung one"
    });
    assert.strictEqual(it.el("purposeEdit").hidden, true, "and the input goes away again");
    assert.ok(
      it.rail().includes("cross-laptop wake test, rung one"),
      "the rail shows the new line without waiting for the next listing"
    );
  }

  // ---- a purpose that did not change is not sent ------------------------
  {
    const it = await run({ at: "xlaptop-1" });
    it.el("channelPurpose").onclick();
    it.el("purposeInput").fire("keydown", { key: "Enter", preventDefault() {} });
    await it.settle();
    assert.strictEqual(
      it.requests.filter((request) => request.init && request.init.method === "PATCH").length,
      0,
      "enter over an untouched line asks the server nothing"
    );
  }

  // ---- escape puts the line back, unchanged -----------------------------
  {
    const it = await run({ at: "xlaptop-1" });
    it.el("channelPurpose").onclick();
    it.el("purposeInput").value = "something else";
    it.el("purposeInput").fire("keydown", { key: "Escape", preventDefault() {} });
    await it.settle();
    assert.strictEqual(
      it.requests.filter((request) => request.init && request.init.method === "PATCH").length,
      0
    );
    assert.strictEqual(it.el("channelPurpose").textContent, "cross-laptop wake test");
  }

  // ---- the palette filters what the page is already holding -------------
  {
    const it = await run({});
    it.el("jump").onclick();
    assert.strictEqual(it.el("palette").hidden, false);

    it.el("paletteInput").value = "ot";
    it.el("paletteInput").fire("input");
    const listed = [...it.el("paletteList").innerHTML.matchAll(/data-open="([^"]+)"/g)].map((m) => m[1]);
    assert.deepStrictEqual(listed, ["brisk-otter", "notes-method"], "on the name, closed ones included");
    assert.ok(
      it.el("paletteList").innerHTML.includes("<mark>ot</mark>"),
      "with the run that matched marked in it"
    );

    it.el("paletteInput").value = "vault";
    it.el("paletteInput").fire("input");
    assert.deepStrictEqual(
      [...it.el("paletteList").innerHTML.matchAll(/data-open="([^"]+)"/g)].map((m) => m[1]),
      ["notes-method"],
      "and on the purpose, which is how a minted name is found"
    );

    it.el("paletteInput").value = "nothing matches this";
    it.el("paletteInput").fire("input");
    assert.ok(it.el("paletteList").innerHTML.includes("No channel matches that"));

    // Nothing was asked of the server for any of it.
    assert.strictEqual(
      it.requests.filter((request) => /search|filter/.test(request.url)).length,
      0,
      "the palette is a filter over what is in hand, not a question for the server"
    );
  }

  // ---- the states a page is in before anything has happened -------------

  // A server with nothing on it, which is what the first visit meets.
  {
    const it = await run({ channels: [] });
    assert.ok(
      it.rail().includes("No channels yet"),
      "an empty server says so rather than drawing an empty rail"
    );
    assert.deepStrictEqual(rows(it.rail()), [], "and there is nothing to draw");
    // With no channel open the head is never drawn, so what shows is what the
    // markup says — asserted there, since nothing here parses markup.
    assert.ok(
      page.includes('<span id="channelName">no channel</span>'),
      "the head says so until a channel is opened"
    );
    assert.ok(
      it.el("transcript").innerHTML.includes("Pick a channel") ||
        page.includes("Pick a channel, or create one."),
      "and the transcript invites one"
    );
  }

  // A channel nobody has joined: there is no read cursor, so there is nothing
  // honest to say about what is unread, and the page says nothing.
  {
    const it = await run({
      at: "xlaptop-1",
      joined: false,
      channels: [{ name: "xlaptop-1", state: "open", purpose: "the wake test", newest_id: 6, present: 1, joins: 2 }]
    });
    const [row] = rows(it.rail());
    assert.strictEqual(row.name, "xlaptop-1");
    assert.ok(
      !row.classes.includes("un"),
      "a channel with no cursor is not unread: nobody knows how much of it was read"
    );
    assert.ok(!it.rail().includes('class="bdg"'), "and it carries no badge");
    assert.ok(
      !it.el("transcript").innerHTML.includes("newRule"),
      "nor a new rule, which is drawn from a cursor there is none of"
    );
  }

  // A closed channel opened: it keeps everything except the way in.
  {
    const it = await run({ at: "notes-method" });
    assert.strictEqual(it.el("channelState").textContent, "closed");
    assert.strictEqual(it.el("compose").hidden, true, "a closed channel takes no more messages");
    assert.strictEqual(it.el("banner").hidden, false, "and says so above the transcript");
    assert.strictEqual(it.el("closeChannel").hidden, true, "there is nothing left to close");
  }

  // ---- the settings are reachable, named or not -------------------------

  // The first version of this gated the gear on having a name, so somebody
  // who went looking for the settings found a button that said "set a name"
  // and led somewhere else. Settings are a fixed place or they are not
  // findable.
  {
    for (const name of [undefined, null]) {
      const it = await run({ name: name });
      const who = it.el("who");
      assert.ok(
        who.innerHTML.includes('href="#gr"'),
        "the top bar carries the gear whether or not a name is set (name: " + name + ")"
      );
    }
    // The label is on the markup rather than drawn, so it is asserted there.
    assert.ok(
      /<button id="who" class="btn ic"[^>]*aria-label="Settings"[^>]*title="Settings"/.test(page),
      "the button says what it is, to a screen reader and on hover"
    );

    // Without one, the chip says so and the way to fix it is the first row
    // inside the settings rather than the button in the bar.
    const fresh = await run({ name: null });
    assert.strictEqual(fresh.el("whoId").textContent, "no name yet");
    assert.strictEqual(fresh.el("settingsId").textContent, "no name yet");
    assert.ok(fresh.el("settingsName").innerHTML.includes("set a name"));
    assert.ok(
      fresh.el("settingsName").classes.has("pri"),
      "and it is the one thing in the sheet drawn as an action to take"
    );
  }

  // ---- the settings this browser keeps ----------------------------------

  // The theme follows the machine unless it was told otherwise, and "system"
  // is the absence of a preference rather than a third value to store.
  {
    const it = await run({});
    assert.strictEqual(it.el("settingsDialog").dataset.opened, undefined);
    assert.strictEqual(
      it.sandbox.document.documentElement.dataset.theme,
      "light",
      "this DOM says the machine is not dark, so the page is light"
    );

    it.pick("theme", "dark");
    assert.strictEqual(it.sandbox.document.documentElement.dataset.theme, "dark");
    assert.strictEqual(it.sandbox.document.documentElement.style.colorScheme, "dark",
      "the browser's own furniture is told as well as the page");
    assert.strictEqual(it.kept["saneha.theme"], "dark");

    it.pick("theme", "system");
    assert.strictEqual(
      "saneha.theme" in it.kept,
      false,
      "back on the machine's answer, nothing is kept: system is the default"
    );
    assert.strictEqual(it.sandbox.document.documentElement.dataset.theme, "light");
  }

  // A theme that was kept is in force before anything is clicked.
  {
    const it = await run({ theme: "dark" });
    assert.strictEqual(it.sandbox.document.documentElement.dataset.theme, "dark");
  }

  // "system" follows the machine while the page is open, without a reload.
  {
    const it = await run({});
    it.systemGoesDark();
    assert.strictEqual(
      it.sandbox.document.documentElement.dataset.theme,
      "dark",
      "the sun going down turns the page over too"
    );

    it.pick("theme", "light");
    it.systemGoesDark();
    assert.strictEqual(
      it.sandbox.document.documentElement.dataset.theme,
      "light",
      "but not once this browser has been told which one it wants"
    );
  }

  // The rail rows lever, which is the one setting that changes the rail.
  {
    const it = await run({});
    assert.ok(it.rail().includes("cross-laptop wake test"), "the purpose is under the name");
    it.pick("rows", "name");
    assert.strictEqual(it.sandbox.document.documentElement.dataset.rows, "name");
    assert.strictEqual(it.kept["saneha.rows"], "name");
    it.pick("rows", "purpose");
    assert.strictEqual(
      it.sandbox.document.documentElement.dataset.rows,
      undefined,
      "and back off again, keeping nothing"
    );
  }

  // Storage that refuses everything leaves the page working on its defaults.
  {
    const it = await run({ refuseStorage: true });
    assert.strictEqual(it.sandbox.document.documentElement.dataset.theme, "light");
    assert.deepStrictEqual(groups(it.rail()), ["Quiet", "Closed"], "nothing pinned, nothing broken");
    it.pick("theme", "dark");
    assert.strictEqual(
      it.sandbox.document.documentElement.dataset.theme,
      "dark",
      "a private window still gets the theme it asks for, just not kept"
    );
  }

  // Every agent in a channel is a colour of its own, whoever was there first
  // keeps theirs when the next arrives, and a channel whose agents run in
  // more than one harness draws the harness on the tile.
  {
    const agent = (name, harness, host) => ({
      identity: name + "@" + (host || "macbookpro"), name, host: host || "macbookpro", harness,
      cwd: null, away: false, read_cursor: 0, joined_at: "2026-09-25T09:00:00Z"
    });
    // Three sessions on one laptop, which the old hash drew as one colour.
    const claude = [
      agent("madari-dev", "claude"),
      agent("madari-surface-parity-closeout", "claude"),
      agent("madari-1413", "claude"),
      agent("surdy", "web", "web")
    ];
    const tiles = (html) => [...html.matchAll(/class="av md (h\d)"[^>]*title="([^"]+)"[^>]*>(.*?)<\/span>/g)]
      .map((m) => ({ slot: m[1], title: m[2], face: m[3] }));
    const same = await run({ at: "xlaptop-1", participants: claude });
    const one = tiles(same.el("peopleList").innerHTML);
    assert.strictEqual(one.length, 4, "one tile per participant: " + same.el("peopleList").innerHTML);
    const agents = one.slice(0, 3).map((t) => t.slot);
    assert.strictEqual(new Set(agents).size, 3, "three agents on one laptop are three colours: " + agents);
    assert.ok(!agents.includes("h0"), "and none of them is the browser's: " + agents);
    assert.strictEqual(one[3].slot, "h0", "the person at the browser is always the first pair");
    assert.ok(one.every((t) => !t.face.includes("<svg")), "one harness throughout, so the letters stay");
    assert.strictEqual(one[0].title, "madari-dev@macbookpro · Claude Code", "the tile names the harness on hover");

    // A Copilot joins after them: the three keep their colours, and every
    // tile now carries its harness.
    const mixed = await run({ at: "xlaptop-1", participants: claude.concat([agent("surdy-copilot", "copilot")]) });
    const two = tiles(mixed.el("peopleList").innerHTML);
    assert.deepStrictEqual(two.slice(0, 3).map((t) => t.slot), agents, "an arrival recolours nobody");
    assert.strictEqual(new Set(two.map((t) => t.slot)).size, 5, "and takes a colour of its own");
    assert.ok(two[0].face.includes('href="#hclaude"'), "a Claude Code tile wears its glyph: " + two[0].face);
    assert.ok(two[4].face.includes('href="#hcopilot"'), "and the Copilot its own: " + two[4].face);
    assert.ok(two[3].face.includes('href="#hweb"'), "the browser's too, so the tiles read as one set");
    // The head shows four and counts the rest, so the Copilot is the +1 there.
    assert.ok(
      mixed.el("headAvatars").innerHTML.includes('href="#hclaude"'),
      "the channel head's row of tiles says it too: " + mixed.el("headAvatars").innerHTML
    );
  }

  // An overdue message says who has not read it and for how long, somebody
  // away on a line apart, and a message that is not overdue says nothing. The
  // server says who and up to where; the page only finds the messages.
  {
    const now = Date.now();
    const said = (id, recipients, minutes, body) => ({
      channel: "xlaptop-1", id, kind: "message", from: "lead@macbookpro", recipients,
      body: body || "hello", created_at: new Date(now - minutes * 60000).toISOString(), attachments: []
    });
    const messages = [
      said(1, ["receiver@aurora"], 200),
      said(2, ["receiver@aurora", "gone@aurora", "lead@macbookpro"], 154),
      said(3, [], 100),
      said(4, ["receiver@aurora"], 34),
      said(5, ["receiver@aurora"], 5)
    ];
    const who = (identity, read_cursor, away) => ({
      identity, name: identity.split("@")[0], host: identity.split("@")[1], harness: "claude",
      cwd: null, away: !!away, read_cursor, joined_at: "2026-12-23T09:00:00Z"
    });
    const participants = [who("lead@macbookpro", 5), who("receiver@aurora", 1), who("gone@aurora", 0, true)];
    const overdue = [
      { recipient: "receiver@aurora", away: false, read_cursor: 1, count: 2, oldest: 2, newest: 4 },
      { recipient: "gone@aurora", away: true, read_cursor: 0, count: 1, oldest: 2, newest: 2 }
    ];
    // Each message's own HTML, by the id in its stamp.
    const marks = (it) => it.el("transcript").innerHTML.split('<div class="r').slice(1).map((row) => ({
      id: Number(row.match(/· #(\d+)</)[1]),
      marks: [...row.matchAll(/<div class="(od[^"]*)" title="([^"]*)">.*?<span>(.*?)<\/span>/g)].map((m) => m.slice(1))
    }));
    const it = await run({ at: "xlaptop-1", participants, messages, overdue });
    assert.deepStrictEqual(marks(it), [
      { id: 1, marks: [] },
      { id: 2, marks: [
        ["od", "receiver@aurora", "unread for 2h by receiver"],
        ["od aw", "gone@aurora", "unread for 2h by gone (away)"]
      ] },
      { id: 3, marks: [] },
      { id: 4, marks: [["od", "receiver@aurora", "unread for 34m by receiver"]] },
      { id: 5, marks: [] }
    ]);

    // The server leaves the field out when there is nothing, as a closed
    // channel always does.
    const none = await run({ at: "xlaptop-1", participants, messages });
    assert.ok(marks(none).every((row) => !row.marks.length), "nothing overdue, nothing marked");
  }

  // A channel where something is overdue carries a clock, which is neither the
  // weight nor the badge of an unread one, and says so in the words of the
  // button that opens it. It goes on the list's own beat.
  {
    const base = { state: "open", purpose: null, newest_id: 4, read_cursor: 4, present: 2, joins: 2 };
    const channels = [
      { ...base, name: "both", read_cursor: 1, overdue: true },
      { ...base, name: "calm" },
      { ...base, name: "due", overdue: true },
      { ...base, name: "over", state: "closed", overdue: true }
    ];
    const marks = (it) => it.rail().split('data-channel="').slice(1).map((row) => {
      const button = row.match(/<button type="button" class="op".*?<\/button>/)[0];
      return [
        row.slice(0, row.indexOf('"')),
        /<span class="due" title="[^"]*overdue[^"]*"><svg[^>]*><use href="#ck">/.test(row),
        /<span class="vh">[^<]*overdue/.test(button),
        row.includes('class="bdg"')
      ];
    });
    const it = await run({ channels, showClosed: true });
    assert.deepStrictEqual(marks(it), [
      ["both", true, true, true],
      ["calm", false, false, false],
      ["due", true, true, false],
      ["over", false, false, false]
    ]);
    assert.ok(!rows(it.rail()).find((row) => row.name === "due").classes.includes("un"));

    delete channels[2].overdue;
    await it.beat();
    assert.deepStrictEqual(marks(it)[2], ["due", false, false, false], "read, and so gone without a reload");
  }

  console.log("the rail, the palette, the purpose line and the settings hold");
})().catch((failure) => {
  console.error(failure);
  process.exit(1);
});

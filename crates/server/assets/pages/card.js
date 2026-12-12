// One card's page: /cards/view/{kind}/{account}/{season}[/{ref}]. The card turns in the pack
// opener's 3D viewer (`/pack/b/card-view.js`, loaded only here and on /packs: their policies
// alone allow it); under reduced motion, without WebGL, or when the card's face does not load,
// its plain picture (or none: never the opener's stand-in card). Beside it, its facts as labels
// and numbers (`/cards/api/view/...`, the same path tail), a moment's source, and a moment's clip:
// muted, inline, looping by itself (under reduced motion: started from its controls) with an Unmute button once rendered, "Clip coming" while it
// waits, nothing when there is none.
(function () {
  const { el, getJson, setNotice, errorLabel, charName, stageName } = AB;
  const $ = (id) => document.getElementById(id);
  const KIND = { player: "Player", move: "Move", whiff: "Whiff", moment: "Moment" };
  const RARITY = { common: "Common", rare: "Rare", ultra: "Ultra", secret: "Secret" };
  // What each kind of card means: stubs until the owner approves the wording.
  const MEANS = {player: "", move: "", whiff: "", moment: ""};
  // The catalog's fighter keys (`movecards::CHARACTERS`), by external character id (`charName`).
  const FIGHTERS = ["falcon", "dk", "fox", "gw", "kirby", "bowser", "link", "luigi", "mario", "marth", "mewtwo", "ness", "peach", "pikachu", "ics", "jigglypuff", "samus", "yoshi", "zelda", "sheik", "falco", "younglink", "drmario", "roy", "pichu", "ganon"];
  const still = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

  const fighterName = (key) => (FIGHTERS.indexOf(key) >= 0 ? charName(FIGHTERS.indexOf(key)) : key);
  // The time into the game of `frame` (games start at frame −123), as m:ss.
  function clock(frame) {
    const s = Math.max(0, Math.floor((frame + 123) / 60));
    return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  }
  // A path on this site: `/x`, never `//host` or `/\host` (browsers read a backslash as a slash).
  const sameSite = (href) => typeof href === "string" && href[0] === "/" && href[1] !== "/" && href[1] !== "\\";

  // One fact: a label and its value (text, or an element such as a link).
  function fact(label, value) {
    const box = el("div", "cv-fact");
    const dd = el("dd", "ld-num");
    if (value instanceof Node) dd.append(value);
    else dd.textContent = String(value);
    box.append(el("dt", "t-label", label), dd);
    return box;
  }
  function link(text, href) {
    const a = el("a", "", text);
    a.href = href;
    return a;
  }

  function facts(c) {
    const out = [fact("Kind", KIND[c.kind] || c.kind)];
    if (c.fighter) out.push(fact("Fighter", fighterName(c.fighter)));
    if (c.move) out.push(fact("Move", c.move));   // a move card's name (its title) heads the page
    out.push(fact("Rarity", RARITY[c.rarity] || c.rarity), fact("Foil", c.foil ? "Yes" : "No"));
    if (c.owned !== null && c.owned !== undefined) out.push(fact("Owned", c.owned));
    out.push(fact("Season", c.season_name || c.season_no));
    const s = c.source;
    if (s) {
      out.push(fact("Set", link("#" + s.set, "/ladder/sets/" + encodeURIComponent(s.set))));
      out.push(fact("Game", s.game_no === null || s.game_no === undefined ? "–" : s.game_no));
      out.push(fact("Stage", stageName(s.stage)));
      out.push(fact("Time", clock(s.frame)));
      if (s.opponent) {
        out.push(fact("Opponent", link(s.opponent.name || "–", "/ladder/players/" + encodeURIComponent(s.opponent.account))));
      }
    }
    if (c.player) {
      out.push(fact("Rank", c.player.rank === null || c.player.rank === undefined ? "–" : "#" + c.player.rank));
      out.push(fact("Rating", c.player.rating === null || c.player.rating === undefined ? "–" : Math.round(c.player.rating)));
      out.push(fact("Player", link(c.name || "–", "/ladder/players/" + encodeURIComponent(c.account))));
    }
    $("cv-facts").append(...out);
    if (s && sameSite(s.recap)) {
      const a = el("a", "btn", "Recap ▸");
      a.href = s.recap;
      $("cv-links").append(a);
      $("cv-links").hidden = false;
    }
  }

  // The card's plain picture; when it has no face or the face does not load (no art pack on the
  // server), its label in a card-shaped box, never an empty stage.
  function picture(c) {
    const noFace = () => {
      const box = el("div", "cv-img cv-noface pk-r-" + (c.rarity || "common"));
      box.append(el("b", null, c.title ? (c.name || "–") + " · " + c.title : c.name || "–"));
      return box;
    };
    if (!c.face) {
      $("cv-stage").append(noFace());
      return;
    }
    const img = el("img", "cv-img");
    img.alt = c.name || "";
    img.addEventListener("error", () => img.replaceWith(noFace()));
    img.src = c.face;
    $("cv-stage").append(img);
  }

  async function card3d(c) {
    if (still() || !c.face) return picture(c);
    try {
      const mod = await import("/pack/b/card-view.js");
      // requireFace: a face that does not load throws, so the opener's stand-in card never shows.
      await mod.viewCard($("cv-stage"), { face: c.face, rarity: c.rarity, foil: c.foil }, { requireFace: true });
      $("cv-stage").classList.add("cv-3d");
    } catch (e) {
      picture(c);
    }
  }

  function clip(c) {
    const state = c.clip && c.clip.state;
    if (state === "queued") {
      $("cv-coming").hidden = false;
      return;
    }
    if (state !== "ready" || !sameSite(c.clip.url)) return;
    const v = el("video", "cv-video");
    // Muted, so the browser lets it play by itself; inline on phones; looping. Under reduced motion
    // it never starts by itself (owner, Dec 8): the player's own controls start it.
    for (const a of ["muted", "playsinline", "loop"]) v.setAttribute(a, "");
    if (still()) v.setAttribute("controls", "");
    else v.setAttribute("autoplay", "");
    v.muted = true;
    v.preload = "metadata";
    // A clip that will not load (a late opt-out answers 404) takes its block with it.
    v.addEventListener("error", () => { $("cv-clip").hidden = true; });
    v.src = c.clip.url;
    $("cv-frame").append(v);
    $("cv-unmute").addEventListener("click", () => {
      v.muted = false;
      v.play().catch(() => {});
      $("cv-unmute").hidden = true;
    });
    $("cv-clip").hidden = false;
  }

  const tail = location.pathname.slice("/cards/view".length);
  getJson("/cards/api/view" + tail).then((c) => {
    // Only a same-site face is drawn; any other counts as none.
    if (!sameSite(c.face)) c.face = null;
    $("cv-kind").textContent = KIND[c.kind] || c.kind;
    $("cv-name").textContent = c.name || "–";
    if (c.title) {
      $("cv-title").textContent = c.title;
      $("cv-title").hidden = false;
    }
    facts(c);
    const means = MEANS[c.kind] || "";
    $("cv-means").textContent = means;
    $("cv-means").hidden = !means;
    clip(c);
    $("main").removeAttribute("aria-busy");
    return card3d(c);
  }).catch((e) => {
    $("main").removeAttribute("aria-busy");
    setNotice("status", errorLabel(e));
  });
})();

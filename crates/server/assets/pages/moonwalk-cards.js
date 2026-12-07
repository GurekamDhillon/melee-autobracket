// Moonwalk's cards: the year cover in the four approved styles (A magazine cover, B power list,
// C tour poster, D holo card) and the "Moonwalk <year>" pack's highlight faces, drawn in this
// browser and never uploaded. Ahead of moonwalk.js in the page's one script.
//
// A card is markup on the card styles (the `mwc:begin`…`mwc:end` block of the page's stylesheet,
// moonwalk-cards.css), drawn through an SVG image into a canvas: the same canvas becomes a pack
// face, the cover shown, and the 1080 × 1350 PNG saved or shared.
//
// Requests (all to this server, none carrying anything of the visitor's): the site's five font
// files (`FONT_FILES`, read once so the SVG image carries them), and the pack opener's modules
// under `/pack/` (`PACK_MODULE`). Character pictures come from the page
// (moonwalk.js hands over the art route's images); the server's test holds this file to that.
const MoonwalkCards = (function () {
  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  // Sheik's portrait in the art pack is upside down: never a hero image (her stock icon is used).
  const SHEIK = 19;
  const STYLES = ["a", "b", "c", "d"];
  const CREDIT = "Character renders and stock icons: Melee CSProject";
  const FONT_FILES = [
    ["Barlow Condensed", 700, "/assets/fonts/barlow-condensed-700.woff2"],
    ["Hasklig", 400, "/assets/fonts/hasklig-400.woff2"],
    ["Hasklig", 500, "/assets/fonts/hasklig-500.woff2"],
    ["Inter", 400, "/assets/fonts/inter-400.woff2"],
    ["Inter", 600, "/assets/fonts/inter-600.woff2"],
  ];
  const PACK_MODULE = "/pack/b/open-pack.js";
  // Font stacks for measuring (the cards' own styles name theirs).
  const stack = (...names) => names.join(", ");
  const DISPLAY = stack('"Barlow Condensed"', "sans-serif");
  const MONO = stack("Hasklig", "monospace");
  const SANS = stack("Inter", "sans-serif");

  // ---- the numbers ----------------------------------------------------------------------------

  const num = (n) => Number(n).toLocaleString("en-US");
  const decided = (r) => r.wins + r.losses;
  const rateOf = (r) => (decided(r) ? Math.round((100 * r.wins) / decided(r)) + "%" : "–");
  const recordOf = (r) => num(r.wins) + "–" + num(r.losses);
  const hoursOf = (s) => (s < 36000 ? (s / 3600).toFixed(1) : num(Math.round(s / 3600)));
  const clockOf = (s) => {
    s = Math.max(0, Math.floor(Number(s) || 0));
    return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  };
  // "2026-05-13…" → "May 13" (the date the parser put in the player's own clock).
  function dateOf(at) {
    const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(at || "");
    return m && m[2] >= "01" && m[2] <= "12" ? MONTHS[Number(m[2]) - 1] + " " + Number(m[3]) : "–";
  }
  const monthOf = (k) => MONTHS[Number(String(k).slice(5, 7)) - 1] || "–";

  // The year's summary (`mw_summary`) as the cards show it: labels and numbers, every list cut to
  // what a card holds, every gap a dash. `year` 0 is all time. Pure (no page needed).
  function model(d, year, charName, stageName) {
    d = d || {};
    const chars = (d.characters || []).slice(0, 5).map((c) => ({
      id: c.id, costume: c.costume || 0, name: charName(c.id),
      games: num(c.games), rate: rateOf(c), record: recordOf(c),
    }));
    const stages = (d.stages || []).slice(0, 6).map((s) => ({
      id: s.id, name: stageName(s.id), games: num(s.games), rate: rateOf(s), record: recordOf(s),
    }));
    const bm = d.busiestMonth && d.busiestMonth.games ? d.busiestMonth : null;
    // Twelve months: the year's (the parser gives all twelve), or all time's last twelve.
    const months = (d.months || []).slice(-12).map((m) => ({
      key: m.month, label: monthOf(m.month), games: num(m.games), zero: !m.games, hot: !!bm && m.month === bm.month,
    }));
    const st = d.bestStreak && d.bestStreak.wins ? d.bestStreak : null;
    const lg = d.longest && d.longest.seconds ? d.longest : null;
    return {
      code: d.code || "–",
      year: year ? String(year) : "All time",
      games: num(d.games || 0),
      rate: rateOf({ wins: d.wins || 0, losses: d.losses || 0 }),
      record: recordOf({ wins: d.wins || 0, losses: d.losses || 0 }),
      hours: hoursOf(d.seconds || 0),
      chars,
      stages,
      months,
      busiest: bm ? { label: monthOf(bm.month), games: num(bm.games) } : null,
      streak: st ? { wins: num(st.wins), date: dateOf(st.from) } : null,
      longest: lg ? { clock: clockOf(lg.seconds), stage: stageName(lg.stage), stageId: lg.stage, date: dateOf(lg.startAt), id: lg.character, costume: lg.costume || 0 } : null,
    };
  }

  // ---- text that fits -------------------------------------------------------------------------

  // (Control characters XML forbids are dropped: one in a code would stop the card's image.)
  const esc = (s) => String(s).replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F]/g, "")
    .replace(/[&<>\x22\x27]/g, (c) => "&#" + c.charCodeAt(0) + ";");
  let measurer = null;
  // The width of `text` in `font` at `size` px, with `ls` em of letter spacing.
  function widthOf(text, size, o) {
    measurer = measurer || document.createElement("canvas").getContext("2d");
    measurer.font = (o.italic ? "italic " : "") + (o.weight || 700) + " " + size + "px " + (o.family || DISPLAY);
    return measurer.measureText(text).width + (o.ls || 0) * size * text.length;
  }
  // The largest size up to `max` at which `text` fits `w` px (never below `min`).
  function fit(text, max, w, o) {
    o = o || {};
    const at = widthOf(String(text), max, o);
    return at <= w ? max : Math.max(o.min || 12, Math.floor((max * w) / at));
  }
  // `text` on one line, or on two split at a space when one line would shrink it under `two`
  // px: { size, lines }.
  function fitLines(text, max, w, o) {
    o = o || {};
    text = String(text);
    const one = fit(text, max, w, o);
    const words = text.split(" ");
    if (one >= (o.two || max * 0.7) || words.length < 2) return { size: one, lines: [text] };
    let best = null;
    for (let i = 1; i < words.length; i++) {
      const pair = [words.slice(0, i).join(" "), words.slice(i).join(" ")];
      const wide = Math.max(widthOf(pair[0], 100, o), widthOf(pair[1], 100, o));
      if (!best || wide < best.wide) best = { pair, wide };
    }
    const size = Math.min(o.twoMax || max, fit(best.pair[0].length > best.pair[1].length ? best.pair[0] : best.pair[1], max, w, o),
      Math.floor((100 * w) / best.wide));
    return size > one ? { size, lines: best.pair } : { size: one, lines: [text] };
  }
  // " k" when `on`: a class added to a class list.
  const also = (on, k) => (on ? " " + k : "");
  const px = (s) => ' style="font-size:' + s + 'px"';
  const lines = (f) => f.lines.map((l) => "<span>" + esc(l) + "</span>").join("");

  // ---- pictures -------------------------------------------------------------------------------

  // A picture as a data: URL (so the SVG image carries it), from an image of the page's.
  async function dataUrl(img) {
    if (!img) return null;
    try {
      const src = img.getAttribute("src") || "";
      if (/^data:image\/(png|webp);base64,/.test(src)) return src;
      if (!img.complete || !img.naturalWidth) await img.decode();
      if (!img.naturalWidth) return null;
      const c = document.createElement("canvas");
      c.width = img.naturalWidth;
      c.height = img.naturalHeight;
      c.getContext("2d").drawImage(img, 0, 0);
      return c.toDataURL("image/png");
    } catch (_) {
      return null;
    }
  }

  // The cards' pictures for `vm`: `artImg(id, costume, kind)` is the page's (an image or null).
  // `css` is null for Sheik (upside down in the pack); a card without either falls back to type.
  // `stageImg(id, kind)` ("card" or "full"), when given, is the page's stage picture: the top
  // stage's and the longest game's (null without one: the card keeps the stage's name as type).
  async function pictures(vm, artImg, stageImg) {
    const stage = async (id) => {
      if (!stageImg || id === undefined || id === null) return { card: null, full: null };
      const [card, full] = await Promise.all([dataUrl(stageImg(id, "card")), dataUrl(stageImg(id, "full"))]);
      return { card, full };
    };
    const one = async (id, costume) => {
      const [css, stock] = await Promise.all([id === SHEIK ? null : dataUrl(artImg(id, costume, "css")), dataUrl(artImg(id, costume, "stock"))]);
      return { css, stock };
    };
    const [chars, longest, topStage, longestStage] = await Promise.all([
      Promise.all(vm.chars.map((c) => one(c.id, c.costume))),
      vm.longest ? one(vm.longest.id, vm.longest.costume) : { css: null, stock: null },
      stage(vm.stages[0] && vm.stages[0].id),
      stage(vm.longest && vm.longest.stageId),
    ]);
    return { chars, longest, stages: { top: topStage, longest: longestStage } };
  }
  // The credit names the character art's source: a card with stage pictures alone needs none.
  const anyArt = (html) => /<img(?![^>]*\bmwc-stage\b)/.test(html);
  const credit = (html) => (anyArt(html) ? '<span class="mwc-credit">' + esc(CREDIT) + "</span>" : "");
  const img = (src, cls) => '<img class="' + cls + '" src="' + src + '" alt=""/>';
  // The stage pictures of `p` (none when the page has no stage art).
  const stagePic = (p, which) => (p && p.stages && p.stages[which]) || { card: null, full: null };
  // A stage picture behind a card's stage text: `cls` names the style's treatment.
  const stageBg = (src, cls) => (src ? img(src, "mwc-stage " + cls) : "");

  // ---- the four covers (1080 × 1350) ----------------------------------------------------------

  const yearUp = (vm) => vm.year.toUpperCase();
  const top = (vm) => vm.chars[0] || null;
  const pic = (p, i) => (p.chars[i] || { css: null, stock: null });

  function coverA(vm, p) {
    const c = top(vm), pc = pic(p, 0);
    const name = c ? c.name.toUpperCase() : "–";
    // The render keeps to the right column (a wide one is scaled down, never under the panel).
    const hero = pc.css ? '<div class="ca-art">' + img(pc.css, "ca-hero") + "</div>" : pc.stock ? '<div class="ca-medal">' + img(pc.stock, "") + "</div>" : "";
    // The numbers sit on the solid panel at the left: its inner width.
    const room = 380;
    const nameF = fitLines(name, 124, room, { ls: -0.01, min: 44, two: 84, twoMax: 104 });
    const st = vm.stages[0], sk = vm.streak, lg = vm.longest;
    const emW = (t) => widthOf(t, 18, { weight: 500, family: MONO }) + 14;
    const cell = (label, value, em, w, bg) => {
      const s = fit(value, 44, w - (em ? emW(em) : 0) - 4, { min: 22 });
      return "<div" + (bg ? ' class="ca-stage"' : "") + ">" + (bg || "") + "<small>" + label + "</small><strong" + px(s) + ">" + esc(value) + (em ? "<em>" + esc(em) + "</em>" : "") + "</strong></div>";
    };
    const html = '<div class="mwc ca"><div class="ca-bg"></div><div class="ca-dots"></div>' +
      '<header class="ca-strip"><span>MELEE.RS</span><i></i><span>' + esc(yearUp(vm)) + "</span></header>" +
      '<svg xmlns="http://www.w3.org/2000/svg" class="ca-mast" viewBox="0 0 1000 240"><text class="sh" x="0" y="246" textLength="1000" lengthAdjust="spacingAndGlyphs">MOONWALK</text>' +
      '<text x="0" y="240" textLength="1000" lengthAdjust="spacingAndGlyphs">MOONWALK</text></svg>' + hero +
      '<div class="ca-panel"><div class="ca-top"><span class="ca-tag">TOP CHARACTER</span><b' + px(nameF.size) + ">" + lines(nameF) + "</b>" +
      '<span class="ca-of">' + (c ? esc(c.games + " · " + c.rate) : "–") + "</span></div>" +
      '<div class="ca-games"><b' + px(fit(vm.games, 270, room, { ls: -0.035, min: 80 })) + ">" + esc(vm.games) + '</b><span class="ca-tag">GAMES</span>' +
      '<div class="ca-sub"><div><small>RECORD</small><strong' + px(fit(vm.record, 56, room - 150, { min: 26 })) + ">" + esc(vm.record) + "</strong></div>" +
      "<div><small>HOURS</small><strong" + px(fit(vm.hours, 56, 120, { min: 26 })) + ">" + esc(vm.hours) + "</strong></div></div></div></div>" +
      '<div class="ca-burst"><div><b' + px(fit(vm.rate, 124, 200, { ls: -0.02, min: 60 })) + ">" + esc(vm.rate) + "</b><i>WIN RATE</i></div></div>" +
      '<div class="ca-band"><p class="ca-name"' + px(fit(vm.code, 152, 700, { ls: -0.01, min: 60 })) + ">" + esc(vm.code) + "</p>" +
      '<div class="ca-code"><div class="bars"></div><span><b>' + esc(vm.year === "All time" ? "–" : vm.year) + "</b><b>" + esc(vm.games) + "</b></span></div>" +
      '<div class="ca-cells">' +
      cell("TOP STAGE", st ? st.name : "–", st ? st.games + " · " + st.rate : "", 393, stageBg(stagePic(p, "top").card, "ca-sp")) +
      cell("BEST STREAK", sk ? sk.wins : "0", sk ? sk.date : "", 181) +
      cell("LONGEST GAME", lg ? lg.clock : "–", lg ? lg.stage : "", 358) +
      "</div></div>" + '<div class="ca-gloss"></div><div class="grain"></div>';
    return html + credit(html) + "</div>";
  }

  function coverB(vm, p) {
    const c = top(vm), pc = pic(p, 0);
    const yearS = fit(yearUp(vm), 196, 400, { ls: -0.03, min: 90 });
    const yearW = widthOf(yearUp(vm), yearS, { ls: -0.03 });
    const kpis = [["GAMES", vm.games, "g"], ["WIN RATE", vm.rate, ""], ["RECORD", vm.record, ""], ["HOURS", vm.hours, ""]];
    const room = 956 - yearW - 24;
    const labelW = (l) => widthOf(l, 16, { weight: 500, family: MONO, ls: 0.12 });
    const total = (s) => kpis.reduce((a, [l, v], i) => a + Math.max(labelW(l), widthOf(v, s, {})) + 26 + (i ? 22 : 0), 0);
    let ks = 56;
    while (ks > 26 && total(ks) > room) ks -= 2;
    const art = pc.css ? img(pc.css, "") : pc.stock ? '<div class="cb-medal">' + img(pc.stock, "") + "</div>" : "";
    const name = c ? fitLines(c.name.toUpperCase(), 196, 440, { ls: -0.02, min: 56, two: 120, twoMax: 140 }) : { size: 196, lines: ["–"] };
    const cellS = (v, w, max) => px(fit(v, max, w, { min: 26 }));
    const plates = [1, 2, 3, 4].map((i) => {
      const x = vm.chars[i];
      if (!x) {
        return '<div class="cb-plate none" style="--a:.06"><span class="cb-coin">' + (i + 1) + '</span><span class="cb-face"></span><b>–</b><span class="g">–</span><span class="r">–</span></div>';
      }
      const face = pic(p, i).stock ? img(pic(p, i).stock, "") : "";
      return '<div class="cb-plate" style="--a:' + [0.26, 0.2, 0.15, 0.11][i - 1] + '"><span class="cb-coin">' + (i + 1) + '</span><span class="cb-face">' + face + "</span>" +
        "<b" + px(fit(x.name.toUpperCase(), 54, 500, { min: 26 })) + ">" + esc(x.name.toUpperCase()) + "</b>" +
        '<span class="g"' + px(fit(x.games, 54, 132, { min: 26 })) + ">" + esc(x.games) + '</span><span class="r">' + esc(x.rate) + "</span></div>";
    });
    const topSrc = stagePic(p, "top").card;
    const stageRow = (i) => {
      const s = vm.stages[i];
      if (i === 0 && s && topSrc) {
        const gw = widthOf(s.games, 32, {});
        return '<div class="cb-sr cb-sr1">' + stageBg(topSrc, "cb-sp") + '<span class="n">1</span><b' + px(fit(s.name, 32, 454 - 20 - 28 - 62 - 34 - gw, { min: 16 })) + ">" + esc(s.name) + "</b>" +
          '<span class="g">' + esc(s.games) + '</span><span class="r">' + esc(s.rate) + "</span></div>";
      }
      if (!s) return '<div class="cb-sr none"><span class="n">' + (i + 1) + "</span><b>–</b><span class=\"g\">–</span><span class=\"r\">–</span></div>";
      const gw = widthOf(s.games, 32, {});
      return '<div class="cb-sr"><span class="n">' + (i + 1) + "</span><b" + px(fit(s.name, 32, 454 - 20 - 28 - 62 - 34 - gw, { min: 16 })) + ">" + esc(s.name) + "</b>" +
        '<span class="g">' + esc(s.games) + '</span><span class="r">' + esc(s.rate) + "</span></div>";
    };
    const html = '<div class="mwc cb"><div class="cb-bg"></div><div class="cb-velvet"></div><div class="cb-guil"></div><div class="cb-frame"><i></i><i></i><i></i><i></i></div>' +
      '<header class="cb-top"><span>MOONWALK</span><span>' + esc(vm.code) + "</span></header>" +
      '<div class="cb-hr" style="top:80px"></div><div class="cb-head"><div class="cb-year foil-gold"' + px(yearS) + ">" + esc(yearUp(vm)) + "</div>" +
      '<div class="cb-kpis">' + kpis.map(([l, v, g]) => "<div" + (g ? ' class="g"' : "") + "><small>" + l + "</small><strong" + px(ks) + ">" + esc(v) + "</strong></div>").join("") + "</div></div>" +
      '<div class="cb-hr" style="top:254px"></div>' +
      '<section class="cb-one"><div class="cb-art"><div class="cb-big1 foil-gold">1</div>' + art + "</div>" +
      '<div class="cb-info"><div><div class="cb-no">No. 1</div><h3' + px(name.size) + ">" + lines(name) + "</h3></div>" +
      '<div class="cb-cells"><div class="g"><small>GAMES</small><strong class="foil-gold"' + cellS(c ? c.games : "–", 100, 64) + ">" + esc(c ? c.games : "–") + "</strong></div>" +
      "<div><small>WIN RATE</small><strong" + cellS(c ? c.rate : "–", 100, 56) + ">" + esc(c ? c.rate : "–") + "</strong></div>" +
      "<div><small>RECORD</small><strong" + cellS(c ? c.record : "–", 134, 56) + ">" + esc(c ? c.record : "–") + "</strong></div></div></div></section>" +
      '<div class="cb-list"><div class="cb-lh"><span>TOP CHARACTER</span><span>GAMES</span><span>WIN RATE</span></div>' + plates.join("") + "</div>" +
      '<div class="cb-stages"><div class="cb-lh"><span>TOP STAGE</span><span>GAMES · WIN RATE</span></div><div class="cb-sg"><div>' +
      [0, 1, 2].map(stageRow).join("") + "</div><div>" + [3, 4, 5].map(stageRow).join("") + "</div></div></div>" +
      '<div class="grain"></div><span class="cb-mark">MELEE.RS</span>';
    return html + credit(html) + "</div>";
  }

  function coverC(vm, p) {
    const c = top(vm), pc = pic(p, 0);
    const src = pc.css || pc.stock;
    // The render stands in the disc with its head over the top; a stock icon sits inside it.
    const pos = pc.css ? "--hx:160px;--hy:262px;--hh:1000px" : "--hx:250px;--hy:360px;--hh:580px";
    const art = src ? '<div class="cc-art" style="' + pos + '"><div class="plate-o"><div class="ht">' + img(src, "") + '<i></i></div></div>' +
      img(src, "cc-duo") + '<div class="plate-k"><div class="ht">' + img(src, "") + "<i></i></div></div></div>" : "";
    const side = (label, f, em, bg) => "<div" + (bg ? ' class="cc-stage"' : "") + ">" + (bg || "") + "<small>" + label + "</small><strong" + px(f.size) + ">" + lines(f) + "</strong>" +
      (em ? "<em" + px(fit(em, 20, 236, { weight: 500, family: MONO, min: 12 })) + ">" + esc(em) + "</em>" : "") + "</div>";
    const two = (t, cap) => fitLines(String(t).toUpperCase(), 48, 236, { min: 22, two: 40, twoMax: cap || 44 });
    const st = vm.stages[0], sk = vm.streak, lg = vm.longest;
    let cName = two(c ? c.name : "–"), sName = two(st ? st.name : "–");
    const both = cName.lines.length > 1 && sName.lines.length > 1;
    if (both) {
      cName = two(c ? c.name : "–", 36);
      sName = two(st ? st.name : "–", 36);
    }
    const month = (m) => '<div class="cc-m' + also(m.hot, "hot") + also(m.zero, "zero") + '"><b>' + esc(m.label.toUpperCase()) + "</b><i></i><span>" + esc(m.games) + "</span></div>";
    const ms = vm.months.length ? vm.months : MONTHS.map((l) => ({ label: l, games: "0", zero: true, hot: false }));
    const half = Math.ceil(ms.length / 2);
    const tot = (label, v) => {
      const lw = widthOf(label, 17, { weight: 500, family: MONO, ls: 0.12 });
      return '<div class="cc-m"><small>' + label + "</small><i></i><strong" + px(fit(v, 36, 272 - lw - 24, { min: 18 })) + ">" + esc(v) + "</strong></div>";
    };
    const html = '<div class="mwc cc"><header class="cc-strip"><span>MELEE.RS</span><span>' + esc(yearUp(vm)) + '</span></header><div class="cc-bar"></div>' +
      '<svg xmlns="http://www.w3.org/2000/svg" class="cc-title" viewBox="0 0 984 210"><text class="o" x="6" y="215" textLength="984" lengthAdjust="spacingAndGlyphs">MOONWALK</text>' +
      '<text class="k" x="0" y="210" textLength="984" lengthAdjust="spacingAndGlyphs">MOONWALK</text></svg>' +
      '<div class="cc-disc"></div>' + art +
      '<p class="cc-vert cc-who"' + px(fit(vm.code, 104, 420, { ls: 0.01, min: 40 })) + ">" + esc(vm.code) + "</p>" +
      '<p class="cc-vert cc-yr"' + px(fit(yearUp(vm), 140, 420, { min: 50 })) + ">" + esc(yearUp(vm)) + "</p>" +
      '<div class="cc-side cc-l">' +
      side("TOP CHARACTER", cName, c ? c.games + " · " + c.rate : "") +
      side("TOP STAGE", sName, st ? st.games + " · " + st.rate : "", stageBg(stagePic(p, "top").card, "cc-sp")) + "</div>" +
      '<div class="cc-side cc-r">' + side("BEST STREAK", { size: 48, lines: [sk ? sk.wins : "0"] }, sk ? sk.date : "") +
      side("LONGEST GAME", { size: 48, lines: [lg ? lg.clock : "–"] }, lg ? lg.stage : "") + "</div>" +
      '<div class="cc-dates"><div class="cc-col">' + ms.slice(0, half).map(month).join("") + '</div><div class="cc-col">' + ms.slice(half).map(month).join("") + "</div>" +
      '<div class="cc-tot"><small>GAMES</small><strong' + px(fit(vm.games, 112, 244, { ls: -0.02, min: 40 })) + ">" + esc(vm.games) + "</strong>" +
      tot("WIN RATE", vm.rate) + tot("RECORD", vm.record) + tot("HOURS", vm.hours) + "</div></div>" +
      '<div class="cc-age"></div><div class="grain"></div>';
    return html + credit(html) + "</div>";
  }

  function coverD(vm, p) {
    const c = top(vm), pc = pic(p, 0);
    const name = c ? c.name : "–";
    // no picture: the character's name, or (no character) the year, set large in the window
    const winText = c ? name.toUpperCase() : yearUp(vm);
    const win = pc.css ? img(pc.css, "") : pc.stock ? img(pc.stock, "stock") : "<b" + px(fit(winText, 200, 640, { min: 50 })) + ">" + esc(winText) + "</b>";
    const gS = fit(vm.games, 74, 230, { italic: true, min: 36 });
    const gW = widthOf(vm.games, gS, { italic: true }) + widthOf("GAMES", 18, { weight: 500, family: MONO, ls: 0.12 }) + 10;
    const typeNum = c ? c.games + " · " + c.rate : "–";
    const typeW = widthOf(typeNum, 26, { weight: 500, family: MONO }) + (pc.stock ? 58 : 0) + 60;
    const footLine = "MOONWALK " + yearUp(vm);
    const footW = widthOf(footLine, 20, { weight: 500, family: MONO, ls: 0.12 }) + 26 + widthOf("RECORD", 18, { weight: 500, family: MONO, ls: 0.12 }) + 14 + 24;
    const st = vm.stages[0], sk = vm.streak, lg = vm.longest, bm = vm.busiest;
    // the label, the value, and the value's note on a line of its own (cut with an ellipsis)
    const cell = (label, v, em, acc, bg) => "<div" + (acc ? ' class="acc"' : bg ? ' class="cd-stage"' : "") + ">" + (bg || "") + "<p>" + label + "</p><strong" + px(fit(v, 44, 324, { min: 22 })) + ">" + esc(v) + "</strong>" +
      "<em>" + (em ? esc(em) : "") + "</em></div>";
    const sparks = [[52, 150, 64], [962, 96, 84], [990, 1000, 56], [30, 1120, 72]]
      .map(([x, y, z]) => '<i class="cd-spark" style="--x:' + x + "px;--y:" + y + "px;--z:" + z + 'px"></i>').join("");
    const html = '<div class="mwc cd"><div class="cd-bg"></div><div class="cd-rays"></div><div class="cd-table"><div class="tcx"><div class="tcx-glare"></div><div class="tcx-face">' +
      '<div class="tcx-head"><b' + px(fit(vm.code, 74, 728 - gW - 16, { ls: 0.01, min: 30 })) + ">" + esc(vm.code) + "</b><span>GAMES<strong" + px(gS) + ">" + esc(vm.games) + "</strong></span></div>" +
      '<div class="tcx-win">' + win + "</div>" +
      '<div class="tcx-type"><span>' + (pc.stock ? img(pc.stock, "") : "") + "<span" + px(fit(name, 32, 700 - typeW, { weight: 600, family: SANS, min: 18 })) + ">" + esc(name) + "</span></span>" +
      '<span class="num">' + esc(typeNum) + "</span></div>" +
      '<div class="tcx-panel">' + cell("WIN RATE", vm.rate, "", true) + cell("HOURS", vm.hours, "") +
      cell("TOP STAGE", st ? st.name : "–", st ? st.games + " · " + st.rate : "", false, stageBg(stagePic(p, "top").card, "cd-sp")) + cell("BEST STREAK", sk ? sk.wins : "0", sk ? sk.date : "") +
      cell("LONGEST GAME", lg ? lg.clock : "–", lg ? lg.stage : "") + cell("BUSIEST MONTH", bm ? bm.label : "–", bm ? bm.games : "") + "</div>" +
      '<div class="tcx-foot"><b' + px(fit(vm.record, 104, 728 - footW - 30, { italic: true, min: 36 })) + ">" + esc(vm.record) + "<small>RECORD</small></b>" +
      "<span><i></i>" + esc(footLine) + "</span></div></div></div></div>" + sparks +
      '<footer class="cd-foot"><span>MELEE.RS</span></footer><div class="grain"></div>';
    return html + credit(html) + "</div>";
  }

  const COVERS = { a: coverA, b: coverB, c: coverC, d: coverD };

  // ---- the pack's highlight faces (800 × 1120) ------------------------------------------------

  function face(vm, head, no, win, rest, plain) {
    const html = '<div class="mwc hl' + also(plain, "plain") + '"><div class="hl-face"><div class="hl-head"><span>' + head + "</span>" + (no ? "<b>" + no + "</b>" : "") + "</div>" +
      win + rest + '<div class="hl-foot"><span><i></i>MOONWALK ' + esc(yearUp(vm)) + "</span><span>MELEE.RS</span></div></div>" +
      '<div class="grain"></div>';
    return html + credit(html) + "</div>";
  }
  const cells = (list) => '<div class="hl-cells" style="--n:' + list.length + '">' + list.map(([l, v, acc]) =>
    "<div" + (acc ? ' class="acc"' : "") + "><small>" + l + "</small><strong" + px(fit(v, 58, 700 / list.length - 44, { min: 24 })) + ">" + esc(v) + "</strong></div>").join("") + "</div>";
  const big = (text, small, max) => {
    const f = fitLines(String(text).toUpperCase(), max, 660, { ls: -0.03, min: 70, two: max * 0.5, twoMax: Math.min(max, 200) });
    return '<div class="hl-big"><b' + px(f.size) + ">" + lines(f) + "</b>" + (small ? "<small>" + esc(small) + "</small>" : "") + "</div>";
  };

  function highlightChar(vm, p, i) {
    const c = vm.chars[i], pc = pic(p, i);
    const art = pc.css ? img(pc.css, "css") : pc.stock ? img(pc.stock, "stock") : big(c.name, "", 260);
    const n = fitLines(c.name.toUpperCase(), 110, 700, { ls: -0.01, min: 50, two: 76, twoMax: 84 });
    return face(vm, "TOP CHARACTER", "No. " + (i + 1), '<div class="hl-win">' + art + "</div>",
      '<div class="hl-name"' + px(n.size) + ">" + lines(n) + "</div>" + cells([["GAMES", c.games], ["WIN RATE", c.rate, true], ["RECORD", c.record]]));
  }
  function highlightStage(vm, p) {
    const s = vm.stages[0], src = stagePic(p, "top").card;
    if (src) {
      // the picture fills the window; the name under it, as a character's card has it
      const n = fitLines(s.name.toUpperCase(), 110, 700, { ls: -0.01, min: 46, two: 76, twoMax: 84 });
      return face(vm, "TOP STAGE", "No. 1", '<div class="hl-win cool hl-stagewin">' + img(src, "mwc-stage hl-sp") + "</div>",
        '<div class="hl-name"' + px(n.size) + ">" + lines(n) + "</div>" + cells([["GAMES", s.games], ["WIN RATE", s.rate, true], ["RECORD", s.record]]), true);
    }
    return face(vm, "TOP STAGE", "No. 1", '<div class="hl-win cool">' + big(s.name, "", 220) + "</div>",
      cells([["GAMES", s.games], ["WIN RATE", s.rate, true], ["RECORD", s.record]]), true);
  }
  function highlightStreak(vm) {
    // the streak and the day it began (like the longest game's card): no year totals under it
    const n = fitLines(vm.streak.date.toUpperCase(), 110, 700, { ls: -0.01, min: 46, two: 76, twoMax: 84 });
    return face(vm, "BEST STREAK", "", '<div class="hl-win">' + big(vm.streak.wins, "", 420) + "</div>",
      '<div class="hl-name"' + px(n.size) + ">" + lines(n) + "</div>");
  }
  function highlightLongest(vm, p) {
    const lg = vm.longest;
    const icon = p.longest.stock ? img(p.longest.stock, "hl-icon") : "";
    const n = fitLines(lg.stage.toUpperCase(), 110, 700, { ls: -0.01, min: 46, two: 76, twoMax: 84 });
    // the stage's picture, dimmed, behind the clock
    const bg = stageBg(stagePic(p, "longest").card, "hl-sp dim");
    return face(vm, "LONGEST GAME", "", '<div class="hl-win cool">' + bg + big(lg.clock, lg.date, 360) + icon + "</div>",
      '<div class="hl-name"' + px(n.size) + ">" + lines(n) + "</div>", true);
  }

  // The highlights in reveal order: top characters (up to 3), top stage, best streak, longest
  // game. Each { html, kind }. A highlight the year has nothing for is left out.
  function highlights(vm, p) {
    const out = [];
    for (let i = 0; i < Math.min(3, vm.chars.length); i++) out.push({ kind: "char", html: highlightChar(vm, p, i) });
    if (vm.stages.length) out.push({ kind: "stage", html: highlightStage(vm, p) });
    if (vm.streak) out.push({ kind: "streak", html: highlightStreak(vm) });
    if (vm.longest) out.push({ kind: "longest", html: highlightLongest(vm, p) });
    return out;
  }

  // ---- drawing --------------------------------------------------------------------------------

  // The card styles, lifted from the page's stylesheet (the `mwc:` block).
  let cardCss = null;
  function stylesheet() {
    if (cardCss !== null) return cardCss;
    const all = Array.from(document.querySelectorAll("style")).map((s) => s.textContent).join(String.fromCharCode(10));
    const a = all.indexOf("/* mwc:begin */"), b = all.indexOf("/* mwc:end */");
    cardCss = a >= 0 && b > a ? all.slice(a, b) : "";
    return cardCss;
  }

  const asDataUrl = (blob) => new Promise((res, rej) => {
    const r = new FileReader();
    r.onload = () => res(r.result);
    r.onerror = () => rej(r.error);
    r.readAsDataURL(blob);
  });

  // The site's fonts as @font-face rules with data: URLs (an SVG image loads nothing itself).
  let fontsLoading = null;
  function fontCss() {
    if (!fontsLoading) {
      fontsLoading = Promise.all(FONT_FILES.map(async ([family, weight, path]) => {
        const res = await fetch(path);
        // one font failing fails the lot, so the next card asks again (no short set kept)
        if (!res.ok) throw new Error(path + ": " + res.status);
        const url = await asDataUrl(await res.blob());
        return '@font-face{font-family:"' + family + '";font-weight:' + weight + ";src:url(" + url + ') format("woff2");}';
      })).then((rules) => rules.join(""), () => {
        fontsLoading = null;
        return "";
      });
    }
    return fontsLoading;
  }
  // The page's own copies, for measuring.
  const pageFonts = () => Promise.all(FONT_FILES.map(([family, weight]) =>
    document.fonts.load(weight + ' 40px "' + family + '"').catch(() => null)));

  const SHARP = '<defs><filter id="sharp" color-interpolation-filters="sRGB"><feConvolveMatrix order="3" kernelMatrix="0 -0.55 0 -0.55 3.2 -0.55 0 -0.55 0" preserveAlpha="true"/></filter></defs>';

  // (The tag named apart, so the page's one inline style block stays its only one.)
  const STYLE = "style";
  // One card's markup drawn into a new w × h canvas (`scale` times its CSS size).
  async function draw(html, w, h, scale) {
    scale = scale || 1;
    const css = (await fontCss()) + "\n" + stylesheet();
    const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="' + w * scale + '" height="' + h * scale + '" viewBox="0 0 ' + w + " " + h + '">' + SHARP +
      '<foreignObject x="0" y="0" width="' + w + '" height="' + h + '"><div xmlns="http://www.w3.org/1999/xhtml"><' + STYLE + "><![CDATA[" + css + "]]></" + STYLE + ">" + html + "</div></foreignObject></svg>";
    const pic = new Image();
    pic.decoding = "sync";
    pic.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
    await pic.decode();
    const cv = document.createElement("canvas");
    cv.width = w * scale;
    cv.height = h * scale;
    cv.getContext("2d").drawImage(pic, 0, 0, cv.width, cv.height);
    return cv;
  }

  async function ready() {
    await Promise.all([pageFonts(), fontCss()]);
  }

  // Cover `style` ("a"…"d") as a 1080 × 1350 canvas.
  async function cover(style, vm, p) {
    await ready();
    return draw((COVERS[style] || coverA)(vm, p), 1080, 1350);
  }

  // The highlight faces as 800 × 1120 canvases, in reveal order.
  async function faces(vm, p) {
    await ready();
    const out = [];
    for (const h of highlights(vm, p)) out.push({ kind: h.kind, canvas: await draw(h.html, 800, 1120) });
    return out;
  }

  // The rare's face: the cover, in the same foil frame as the highlights.
  function coverFace(coverCanvas, vm) {
    const W = 800, H = 1120, cv = document.createElement("canvas");
    cv.width = W;
    cv.height = H;
    const g = cv.getContext("2d");
    const round = (x, y, w, h, r) => {
      g.beginPath();
      g.moveTo(x + r, y);
      g.arcTo(x + w, y, x + w, y + h, r);
      g.arcTo(x + w, y + h, x, y + h, r);
      g.arcTo(x, y + h, x, y, r);
      g.arcTo(x, y, x + w, y, r);
      g.closePath();
    };
    const foil = g.createLinearGradient(0, 0, W, H);
    [["#fff3c4", 0], ["#ff5a36", 0.18], ["#7a2412", 0.38], ["#ffd879", 0.52], ["#b33a1e", 0.7], ["#fff6d0", 0.86], ["#8c2c16", 1]]
      .forEach(([c, s]) => foil.addColorStop(s, c));
    round(0, 0, W, H, 40);
    g.fillStyle = foil;
    g.fill();
    round(26, 26, W - 52, H - 52, 18);
    g.fillStyle = "#0d1014";
    g.fill();
    const iw = W - 52 - 40, ih = Math.round((iw * 1350) / 1080);
    const ix = 46, iy = 100;
    g.drawImage(coverCanvas, ix, iy, iw, ih);
    g.strokeStyle = "rgba(255,255,255,.82)";
    g.lineWidth = 4;
    g.strokeRect(ix - 2, iy - 2, iw + 4, ih + 4);
    g.textBaseline = "alphabetic";
    g.fillStyle = "#8a93a6";
    g.font = "500 26px " + MONO;
    if ("letterSpacing" in g) g.letterSpacing = "4px";
    g.textAlign = "left";
    g.fillText("MOONWALK", 56, 76);
    g.textAlign = "right";
    g.fillStyle = "#ff5a36";
    g.font = "700 44px " + DISPLAY;
    if ("letterSpacing" in g) g.letterSpacing = "0px";
    g.fillText(yearUp(vm), W - 56, 80);
    g.textAlign = "center";
    g.fillStyle = "#8a93a6";
    g.font = "500 24px " + MONO;
    if ("letterSpacing" in g) g.letterSpacing = "5px";
    g.fillText("MELEE.RS", W / 2, iy + ih + 52);
    return cv;
  }

  // Where the rare's foil goes: the frame in full, the cover barely (it stays readable).
  function coverMask() {
    const W = 800, H = 1120, cv = document.createElement("canvas");
    cv.width = W;
    cv.height = H;
    const g = cv.getContext("2d");
    g.fillStyle = "#fff";
    g.fillRect(0, 0, W, H);
    g.fillStyle = "#1a1a1a";
    g.fillRect(26, 26, W - 52, H - 52);
    return cv;
  }

  // ---- saving and sharing ---------------------------------------------------------------------

  // The PNG, or null (a canvas the browser will not encode).
  const blobOf = (cv) => new Promise((res) => {
    try {
      cv.toBlob(res, "image/png");
    } catch (_) {
      res(null);
    }
  });
  const fileName = (vm, style) => "moonwalk-" + (vm.code || "replays").replace(/[^A-Za-z0-9]+/g, "-") + "-" +
    vm.year.replace(/[^A-Za-z0-9]+/g, "-").toLowerCase() + "-" + style + ".png";

  async function download(cv, vm, style) {
    save(await blobOf(cv), vm, style);
  }
  function save(blob, vm, style) {
    if (!blob) return;
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = fileName(vm, style);
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 10000);
  }

  // On phones and tablets (a coarse pointer): the system's share sheet with the PNG where the
  // browser has one for files. On a computer, or without one: a plain download (owner, Dec 6).
  async function share(cv, vm, style) {
    const blob = await blobOf(cv);
    if (!blob) return;
    const file = new File([blob], fileName(vm, style), { type: "image/png" });
    const touch = typeof matchMedia === "function" && matchMedia("(pointer: coarse)").matches;
    if (touch && navigator.canShare && navigator.canShare({ files: [file] })) {
      try {
        await navigator.share({ files: [file] });
        return;
      } catch (e) {
        if (e && e.name === "AbortError") return;
      }
    }
    save(blob, vm, style);
  }

  // ---- the reveal's flow (pure; moonwalk.js asks) ---------------------------------------------

  // What the sealed pack does once the folder is read: "open" (the year has games), "end" (no
  // game read: back to the page), "" (no sealed pack up).
  const afterRead = (stage, games) => (stage !== "sealed" ? "" : games > 0 ? "open" : "end");
  // The sealed pack's handle once it is up: the one still loading (`r.sealing`) is waited for,
  // so a quick read never finds it missing. null when it failed, or none was asked for.
  async function sealedNow(r) {
    if (!r.sealed && r.sealing) await Promise.resolve(r.sealing).catch(() => null);
    return r.sealed || null;
  }

  // ---- the pack -------------------------------------------------------------------------------

  // The Moonwalk pack's style: its own wrapper (the `moonwalk` layout: a moon, the word and the
  // year), night and accent colours, a slow last card.
  function packStyle(year) {
    return {
      name: "Moonwalk",
      art: {
        layout: "moonwalk", title: ["MOONWALK", String(year).toUpperCase()], tagline: "", label: "MELEE.RS", count: "",
        background: ["#07080c", "#121620", "#2a1209"], backBackground: ["#0a0c0e", "#2a1209"],
        backLines: ["MELEE.RS"], titleFill: ["#fff6ea", "#ffd2bd", "#ff8664"],
        accent: "#ff5a36", border: "#ffb59f", badge: "#ff5a36",
        crimp: ["#8a93a6", "#f3efe2", "#3a4250"],
        cardBack: ["#3b130a", "#0a0c0e", "#ff5a36"], cardBackStar: "#ff5a36",
      },
      pacing: { peelTurnsPerSec: 1.2, reveal: 1.4, slide: 0.45, finalSlide: 1.8, fan: 0.8, flash: 1.4, burst: 1.4 },
      effects: {
        bloom: { strength: 0.45, radius: 0.45, threshold: 1.25 },
        burst: { kind: "ring", scale: 1.0 },
        wrapper: { foil: 0.9, sparkle: 0.55, tint: [1.0, 0.82, 0.7], holo: 0.35 },
        glint: 0.8, revealBeams: true,
      },
    };
  }

  let packLoading = null;
  const packModule = () => {
    if (!packLoading) packLoading = import(PACK_MODULE).catch((e) => { packLoading = null; throw e; });
    return packLoading;
  };

  // The sealed pack, shimmering and still: no peel, no input (`guard` covers it), a slow sway.
  async function sealed(container, year) {
    const [mod] = await Promise.all([packModule(), pageFonts()]);
    const h = await mod.openPack(container, [], { seed: 2026, packStyle: packStyle(year), keys: false, autoPeel: false });
    const c = h.canvas;
    c.classList.add("mw-pack-canvas");
    let raf = 0;
    const t0 = performance.now();
    const sway = (now) => {
      const t = (now - t0) / 1000, r = c.getBoundingClientRect();
      // A pointer moving without a press only tilts the pack (the opener's input).
      c.dispatchEvent(new PointerEvent("pointermove", {
        clientX: r.left + r.width * (0.5 + 0.16 * Math.sin(t * 0.9)), clientY: r.top + r.height * (0.5 + 0.08 * Math.sin(t * 1.3)),
      }));
      raf = requestAnimationFrame(sway);
    };
    raf = requestAnimationFrame(sway);
    return {
      canvas: c,
      destroy() {
        cancelAnimationFrame(raf);
        h.destroy();
      },
    };
  }

  // The pack opened: `faces` (canvases, reveal order; the last is the rare) peel out of it.
  // `onReady` once it draws, `onDone` after the last card.
  async function open(container, faces, year, onReady, onDone) {
    const mod = await packModule();
    const last = faces.length - 1;
    const cards = faces.map((cv, i) => ({
      face: cv, rarity: i === last ? "secret" : "common", foil: i === 0 || i === last, foilMask: i === last ? coverMask() : null,
    }));
    const h = await mod.openPack(container, cards, {
      seed: 2026, packStyle: packStyle(year), keys: false, autoPeel: true,
      onReady: () => onReady && onReady(), onDone: () => onDone && onDone(),
    });
    h.canvas.classList.add("mw-pack-canvas");
    return h;
  }

  return { STYLES, model, pictures, cover, faces, coverFace, download, share, sealed, open, dateOf, fitLines, highlights, COVERS,
    afterRead, sealedNow, esc, clockOf };
})();

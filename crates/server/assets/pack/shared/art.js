// Procedural, original pack art ("NOVA DRIFT"). No external assets, no real brands.
// packArt(seed) -> { width: 1024, height: 1024, data: Uint8Array RGBA }
//   u horizontal (front face on u ∈ [0,0.5], back on [0.5,1]), row 0 = v = 1 (top).
//   Alpha channel = foil mask (255 foil, 0 matte). Colour and mask are drawn on separate
//   canvases and merged byte by byte, so premultiplied alpha never eats the colour.
// Colours and words come from the pack style's `art` (web/shared/styles.js); the default is the
// approved spike look.

const FACE_W = 740, FACE_H = 1200, TEX = 1024;

const paint = (mask, color, foil) => (mask ? (foil ? '#fff' : '#000') : color);

function star(ctx, cx, cy, r1, r2, n, rot = -Math.PI / 2) {
  ctx.beginPath();
  for (let i = 0; i < n * 2; i++) {
    const r = i % 2 ? r2 : r1, a = rot + (i * Math.PI) / n;
    ctx.lineTo(cx + Math.cos(a) * r, cy + Math.sin(a) * r);
  }
  ctx.closePath();
}

import { STYLES } from './styles.js';
let A = STYLES.nova.art;   // art params of the pack being drawn (set by packArt)

// ---- measured text fitting (melee.rs local addition, see README.md)
// A pack's words come from data (an event's name, a season's), so no layout may assume their
// length. `font` is a CSS font with `{px}` where the size goes. fitText shrinks `text` from `size`
// until it is at most `max` wide, not below `min` (for one line) unless it can neither fit there
// nor wrap; with `lines: 2` (two lines start from `size2`, default `size`) a text that does not fit at `min` on one line is split at the word
// break that balances the two lines, which then shrink to fit as one block. Never clipped: a
// single word too long for `min` keeps shrinking. Returns { size, lines } and leaves ctx.font set.
const fontAt = (font, px) => font.replace('{px}', `${px}px`);
function widest(ctx, font, px, lines) {
  ctx.font = fontAt(font, px);
  return Math.max(...lines.map((l) => ctx.measureText(l).width));
}
// the largest whole size ≤ size at which every line is at most max wide (down to 1 px)
function shrink(ctx, font, lines, size, max) {
  const w = widest(ctx, font, size, lines);
  if (w <= max) return size;
  let px = Math.max(1, Math.floor(size * max / w));   // width is near-linear in size: one guess,
  while (px > 1 && widest(ctx, font, px, lines) > max) px--;   // then a few steps to be exact
  return px;
}
// the split of words into two lines with the narrower longest line (null for one word)
function balanced(ctx, font, words) {
  if (words.length < 2) return null;
  ctx.font = fontAt(font, 100);
  let best = null, bestW = Infinity;
  for (let i = 1; i < words.length; i++) {
    const pair = [words.slice(0, i).join(' '), words.slice(i).join(' ')];
    const w = Math.max(...pair.map((l) => ctx.measureText(l).width));
    if (w < bestW) { bestW = w; best = pair; }
  }
  return best;
}
function fitText(ctx, font, text, { size, min = size, max, lines = 1, size2 = size }) {
  text = String(text ?? '');
  const one = shrink(ctx, font, [text], size, max);
  if (one >= min || lines < 2) { ctx.font = fontAt(font, one); return { size: one, lines: [text] }; }
  const pair = balanced(ctx, font, text.split(/\s+/).filter(Boolean));
  if (!pair) { ctx.font = fontAt(font, one); return { size: one, lines: [text] }; }
  const two = shrink(ctx, font, pair, size2, max);   // two lines start at size2 (what fits the box)
  if (two <= one) { ctx.font = fontAt(font, one); return { size: one, lines: [text] }; }
  ctx.font = fontAt(font, two);
  return { size: two, lines: pair };
}
// Baselines for fitted lines around `y` (the one-line baseline), `lh` × size apart.
const baselines = (fit, y, lh = 1.08) =>
  fit.lines.map((_, i) => y + (i - (fit.lines.length - 1) / 2) * lh * fit.size);
// A two-word title (the layouts' big stacked words): the caller's two lines if they fit at
// `size`, else whichever of one line or a balanced two-line split of all its words is largest.
function fitTitle(ctx, font, title, size, max) {
  const given = (title || []).map((t) => String(t ?? '')).filter(Boolean);
  if (!given.length) return { size, lines: [] };
  if (widest(ctx, font, size, given) <= max) { ctx.font = fontAt(font, size); return { size, lines: given }; }
  const words = given.join(' ').split(/\s+/).filter(Boolean);
  const options = [[words.join(' ')], given];
  const pair = balanced(ctx, font, words);
  if (pair) options.push(pair);
  let best = null;
  for (const lines of options) {
    const px = shrink(ctx, font, lines, size, max);
    // two lines at the same size read as the design's stacked title: prefer them on a tie
    if (!best || px > best.size || (px === best.size && lines.length > best.lines.length)) best = { size: px, lines };
  }
  ctx.font = fontAt(font, best.size);
  return best;
}

function crimpBands(ctx, mask) {
  const band = 80;
  for (const y0 of [0, FACE_H - band]) {
    const g = ctx.createLinearGradient(0, y0, 0, y0 + band);
    g.addColorStop(0, A.crimp[0]); g.addColorStop(0.5, A.crimp[1]); g.addColorStop(1, A.crimp[2]);
    ctx.fillStyle = paint(mask, g, true); ctx.fillRect(0, y0, FACE_W, band);
  }
}

function drawFront(ctx, mask) {
  const w = FACE_W, h = FACE_H;
  if (mask) { ctx.fillStyle = '#000'; ctx.fillRect(0, 0, w, h); } else {
    const g = ctx.createLinearGradient(0, 0, 0, h);
    g.addColorStop(0, A.background[0]); g.addColorStop(0.45, A.background[1]); g.addColorStop(1, A.background[2]);
    ctx.fillStyle = g; ctx.fillRect(0, 0, w, h);
  }
  ctx.save(); ctx.translate(370, 600);
  for (let i = 0; i < 36; i++) {
    ctx.rotate((Math.PI * 2) / 36);
    ctx.beginPath(); ctx.moveTo(0, 0); ctx.lineTo(-40, -900); ctx.lineTo(40, -900); ctx.closePath();
    ctx.fillStyle = paint(mask, i % 2 ? 'rgba(255,255,255,0.06)' : 'rgba(120,220,255,0.10)', i % 2 === 0);
    ctx.fill();
  }
  ctx.restore();
  const og = ctx.createRadialGradient(330, 540, 20, 370, 600, 230);
  og.addColorStop(0, A.emblem[0]); og.addColorStop(0.35, A.emblem[1]); og.addColorStop(1, A.emblem[2]);
  ctx.beginPath(); ctx.arc(370, 600, 220, 0, Math.PI * 2); ctx.fillStyle = paint(mask, og, false); ctx.fill();
  ctx.lineWidth = 16; ctx.strokeStyle = paint(mask, A.accent, true); ctx.stroke();
  star(ctx, 370, 600, 130, 52, 5); ctx.fillStyle = paint(mask, '#fff3c4', true); ctx.fill();
  ctx.lineWidth = 6; ctx.strokeStyle = paint(mask, '#ff9a2e', true); ctx.stroke();
  for (let i = 0; i < 4; i++) {
    ctx.beginPath(); ctx.moveTo(470 + i * 30, 470 - i * 12); ctx.lineTo(680, 320 - i * 40);
    ctx.lineWidth = 10 - i * 2; ctx.strokeStyle = paint(mask, '#ffe7a0', true); ctx.stroke();
  }
  ctx.textAlign = 'center';
  // the stacked title, two lines 130 apart at 150 px (baselines 255 and 385), fitted inside the
  // border (stroke included) and kept centred on the same middle when it shrinks
  const title = fitTitle(ctx, 'italic 900 {px} "Arial Black", Impact, sans-serif', A.title, 150, w - 48 - 2 * 30);
  const tg = ctx.createLinearGradient(0, 150, 0, 360);
  tg.addColorStop(0, A.titleFill[0]); tg.addColorStop(0.5, A.titleFill[1]); tg.addColorStop(1, A.titleFill[2]);
  baselines(title, 320, 130 / 150).forEach((y, i) => {
    const txt = title.lines[i];
    ctx.lineWidth = 18; ctx.strokeStyle = paint(mask, '#1a0830', false); ctx.strokeText(txt, 370, y);
    ctx.fillStyle = paint(mask, tg, true); ctx.fillText(txt, 370, y);
  });
  fitText(ctx, 'bold {px} system-ui, sans-serif', A.tagline, { size: 34, min: 20, max: w - 120 });
  ctx.fillStyle = paint(mask, '#e8ddff', false); ctx.fillText(A.tagline, 370, 445);
  ctx.fillStyle = paint(mask, '#140a28', false); ctx.fillRect(60, 920, 620, 110);
  ctx.lineWidth = 6; ctx.strokeStyle = paint(mask, A.accent, true); ctx.strokeRect(60, 920, 620, 110);
  // the label box: one line at up to 56 px, else two lines (the box holds two at ≤ 40 px)
  const label = fitText(ctx, '900 {px} "Arial Black", sans-serif', A.label, { size: 56, min: 34, max: 580, lines: 2, size2: 40 });
  ctx.fillStyle = paint(mask, '#ffffff', false);
  baselines(label, 975 + label.size * 0.36).forEach((y, i) => ctx.fillText(label.lines[i], 370, y));
  ctx.beginPath(); ctx.arc(600, 840, 62, 0, Math.PI * 2); ctx.fillStyle = paint(mask, A.badge, false); ctx.fill();
  ctx.lineWidth = 6; ctx.strokeStyle = paint(mask, '#fff', true); ctx.stroke();
  fitText(ctx, '900 {px} "Arial Black", sans-serif', A.count, { size: 40, max: 100 });
  ctx.fillStyle = paint(mask, '#fff', false); ctx.fillText(A.count, 600, 842);
  ctx.font = 'bold 20px system-ui'; ctx.fillText('CARDS', 600, 870);
  ctx.lineWidth = 10; ctx.strokeStyle = paint(mask, A.border, true); ctx.strokeRect(24, 100, w - 48, h - 200);
  crimpBands(ctx, mask);
}

function drawBack(ctx, mask) {
  const w = FACE_W, h = FACE_H;
  const g = ctx.createLinearGradient(0, 0, w, h);
  g.addColorStop(0, A.backBackground[0]); g.addColorStop(1, A.backBackground[1]);
  ctx.fillStyle = paint(mask, g, false); ctx.fillRect(0, 0, w, h);
  for (let y = 120; y < h - 120; y += 70) for (let x = 40 + ((y / 70) % 2) * 35; x < w; x += 70) {
    star(ctx, x, y, 12, 5, 4, 0); ctx.fillStyle = paint(mask, 'rgba(180,160,255,0.35)', true); ctx.fill();
  }
  ctx.fillStyle = paint(mask, '#0d0620', false); ctx.fillRect(110, 420, 520, 380);
  ctx.textAlign = 'center'; ctx.fillStyle = paint(mask, '#ddd', false);
  fitText(ctx, '900 {px} "Arial Black", sans-serif', `${A.title[0]} ${A.title[1]}`, { size: 54, max: 480 });
  ctx.fillText(`${A.title[0]} ${A.title[1]}`, 370, 500);
  ctx.font = '24px system-ui';
  ['Each pack contains 10 random cards.', 'At least one Rare or better.', 'Collect them all.'].forEach((s, i) => ctx.fillText(s, 370, 560 + i * 40));
  for (let i = 0; i < 46; i++) { ctx.fillStyle = paint(mask, '#fff', false); ctx.fillRect(250 + i * 5, 700, ((i * 7) % 3) + 1, 70); }
  crimpBands(ctx, mask);
}

// ---- style layouts (all original; words and colours come from the style's `art`)

// Broadcast: event colours in slanted bands, heavy skewed type, a lower-third bar.
function drawFrontBroadcast(ctx, mask) {
  const w = FACE_W, h = FACE_H, [c0, c1, c2] = A.background;
  ctx.fillStyle = paint(mask, c0, false); ctx.fillRect(0, 0, w, h);
  ctx.save(); ctx.translate(w / 2, h / 2); ctx.rotate(-0.26);
  const bands = [[-520, 120, c1, true], [-360, 40, A.accent, true], [-250, 240, c2, false], [40, 26, A.accent, true], [120, 160, c1, false], [330, 60, c2, true]];
  for (const [y, hh, col, foil] of bands) { ctx.fillStyle = paint(mask, col, foil); ctx.fillRect(-900, y, 1800, hh); }
  for (let i = 0; i < 26; i++) { ctx.fillStyle = paint(mask, 'rgba(255,255,255,0.08)', false); ctx.fillRect(-900, -600 + i * 48, 1800, 3); }
  ctx.restore();
  ctx.save(); ctx.transform(1, 0, -0.22, 1, 0, 0);   // slanted heavy type
  // two lines 130 apart at 132 px (baselines 330 and 460); the slant moves the lower line left,
  // so the width allows for it and the strokes
  ctx.textAlign = 'center';
  const title = fitTitle(ctx, 'italic 900 {px} "Arial Black", Impact, sans-serif', A.title, 132, 620);
  const tg = ctx.createLinearGradient(0, 220, 0, 470);
  tg.addColorStop(0, A.titleFill[0]); tg.addColorStop(0.55, A.titleFill[1]); tg.addColorStop(1, A.titleFill[2]);
  baselines(title, 395, 130 / 132).forEach((y, i) => {
    const txt = title.lines[i];
    ctx.lineWidth = 22; ctx.strokeStyle = paint(mask, '#0b0b14', false); ctx.strokeText(txt, 450, y);
    ctx.lineWidth = 6; ctx.strokeStyle = paint(mask, A.accent, true); ctx.strokeText(txt, 450, y);
    ctx.fillStyle = paint(mask, tg, false); ctx.fillText(txt, 450, y);
  });
  ctx.restore();
  // lower third
  ctx.fillStyle = paint(mask, '#0b0b14', false); ctx.fillRect(0, 760, w, 120);
  ctx.fillStyle = paint(mask, A.badge, false); ctx.fillRect(0, 760, 210, 120);
  ctx.textAlign = 'center'; ctx.fillStyle = paint(mask, '#fff', false);
  fitText(ctx, '900 {px} "Arial Black", sans-serif', A.tag, { size: 54, max: 180 });
  ctx.fillText(A.tag, 105, 840);
  ctx.textAlign = 'left';
  fitText(ctx, 'bold {px} system-ui, sans-serif', A.tagline, { size: 40, max: w - 270 });
  ctx.fillText(A.tagline, 240, 812);
  const label = fitText(ctx, '{px} system-ui, sans-serif', A.label, { size: 28, min: 22, max: w - 270, lines: 2, size2: 20 });
  ctx.fillStyle = paint(mask, '#c8c8d8', false);
  baselines(label, label.lines.length > 1 ? 851 : 855).forEach((y, i) => ctx.fillText(label.lines[i], 240, y));
  ctx.fillStyle = paint(mask, A.accent, true); ctx.fillRect(0, 880, w, 8);
  ctx.textAlign = 'right'; ctx.fillStyle = paint(mask, A.accent, true);
  fitText(ctx, 'italic 900 {px} "Arial Black", sans-serif', `${A.count} CARDS`, { size: 64, max: w - 100 });
  ctx.fillText(`${A.count} CARDS`, w - 50, 1010);
  crimpBands(ctx, mask);
}

// Season: black and gold, art-deco sunburst, an embossed season number.
function drawFrontSeason(ctx, mask) {
  const w = FACE_W, h = FACE_H;
  const g = ctx.createLinearGradient(0, 0, 0, h);
  g.addColorStop(0, A.background[0]); g.addColorStop(0.5, A.background[1]); g.addColorStop(1, A.background[2]);
  ctx.fillStyle = paint(mask, g, false); ctx.fillRect(0, 0, w, h);
  // fine gold weave over the whole face: a light foil layer everywhere (heavier foil look)
  if (mask) { ctx.fillStyle = 'rgb(34,34,34)'; ctx.fillRect(0, 0, w, h); }
  for (let y = 100; y < h - 100; y += 14) { ctx.fillStyle = paint(mask, 'rgba(210,170,90,0.07)', true); ctx.fillRect(0, y, w, 2); }
  ctx.save(); ctx.translate(w / 2, 560);
  for (let i = 0; i < 48; i++) {
    ctx.rotate((Math.PI * 2) / 48);
    ctx.fillStyle = paint(mask, i % 2 ? 'rgba(220,180,90,0.10)' : 'rgba(220,180,90,0.22)', true);
    ctx.beginPath(); ctx.moveTo(0, 0); ctx.lineTo(-8, -760); ctx.lineTo(8, -760); ctx.closePath(); ctx.fill();
  }
  ctx.restore();
  // double gold border with deco corners
  ctx.lineWidth = 10; ctx.strokeStyle = paint(mask, A.accent, true); ctx.strokeRect(34, 110, w - 68, h - 220);
  ctx.lineWidth = 3; ctx.strokeRect(54, 130, w - 108, h - 260);
  for (const [x, y] of [[54, 130], [w - 54, 130], [54, h - 130], [w - 54, h - 130]]) {
    ctx.beginPath(); ctx.arc(x, y, 26, 0, Math.PI * 2); ctx.fillStyle = paint(mask, '#0a0806', false); ctx.fill();
    ctx.lineWidth = 4; ctx.strokeStyle = paint(mask, A.accent, true); ctx.stroke();
  }
  // embossed season number: shadow below-right, highlight above-left, gold body
  ctx.textAlign = 'center';
  const num = A.number, y = 680;
  fitText(ctx, '900 {px} Georgia, "Times New Roman", serif', num, { size: 360, max: w - 160 });
  ctx.fillStyle = paint(mask, 'rgba(0,0,0,0.85)', false); ctx.fillText(num, w / 2 + 9, y + 9);
  ctx.fillStyle = paint(mask, 'rgba(255,246,214,0.95)', true); ctx.fillText(num, w / 2 - 5, y - 5);
  const ng = ctx.createLinearGradient(0, y - 300, 0, y);
  ng.addColorStop(0, A.titleFill[0]); ng.addColorStop(0.5, A.titleFill[1]); ng.addColorStop(1, A.titleFill[2]);
  ctx.fillStyle = paint(mask, ng, true); ctx.fillText(num, w / 2, y);
  // letter-spaced wordmark
  const mark = A.title.join(' ').split('').join(' ');
  fitText(ctx, '600 {px} Georgia, serif', mark, { size: 44, max: w - 160 });
  ctx.fillStyle = paint(mask, A.accent, true); ctx.fillText(mark, w / 2, 280);
  const tagline = fitText(ctx, '{px} Georgia, serif', A.tagline, { size: 26, min: 20, max: w - 160, lines: 2 });
  ctx.fillStyle = paint(mask, '#d9c9a0', false);
  baselines(tagline, tagline.lines.length > 1 ? 776 : 790).forEach((yy, i) => ctx.fillText(tagline.lines[i], w / 2, yy));
  ctx.fillStyle = paint(mask, A.accent, true); ctx.fillRect(w / 2 - 120, 820, 240, 3);
  const label = fitText(ctx, '600 {px} Georgia, serif', A.label, { size: 30, min: 22, max: w - 160, lines: 2 });
  ctx.fillStyle = paint(mask, '#efe3c0', false);
  baselines(label, label.lines.length > 1 ? 910 : 900).forEach((yy, i) => ctx.fillText(label.lines[i], w / 2, yy));
  crimpBands(ctx, mask);
}

// Plain: a cheap single-colour foil bag with one band and a small sticker label.
function drawFrontPlain(ctx, mask) {
  const w = FACE_W, h = FACE_H;
  ctx.fillStyle = paint(mask, A.background[0], false); ctx.fillRect(0, 0, w, h);
  if (mask) { ctx.fillStyle = 'rgb(110,110,110)'; ctx.fillRect(0, 0, w, h); }   // thin all-over foil
  ctx.fillStyle = paint(mask, A.background[1], false); ctx.fillRect(0, 430, w, 260);
  ctx.fillStyle = paint(mask, '#f4f4f0', false); ctx.fillRect(130, 480, 480, 160);
  ctx.lineWidth = 3; ctx.strokeStyle = paint(mask, A.background[2], false); ctx.strokeRect(140, 490, 460, 140);
  ctx.textAlign = 'center'; ctx.fillStyle = paint(mask, '#222', false);
  // the sticker (inner rule 460 wide): title and tagline fitted inside it
  fitText(ctx, 'bold {px} system-ui, sans-serif', A.title.join(' '), { size: 46, max: 420 });
  ctx.fillText(A.title.join(' '), w / 2, 555);
  fitText(ctx, '{px} system-ui, sans-serif', A.tagline, { size: 28, max: 420 });
  ctx.fillText(A.tagline, w / 2, 605);
  const label = fitText(ctx, 'bold {px} system-ui, sans-serif', A.label, { size: 30, min: 22, max: w - 120, lines: 2 });
  ctx.fillStyle = paint(mask, A.background[2], false);
  baselines(label, 960).forEach((y, i) => ctx.fillText(label.lines[i], w / 2, y));
  crimpBands(ctx, mask);
}

// Shared back for the style layouts: style background, a quiet pattern, the title and a code.
function drawBackStyled(ctx, mask) {
  const w = FACE_W, h = FACE_H;
  const g = ctx.createLinearGradient(0, 0, w, h);
  g.addColorStop(0, A.backBackground[0]); g.addColorStop(1, A.backBackground[1]);
  ctx.fillStyle = paint(mask, g, false); ctx.fillRect(0, 0, w, h);
  for (let y = 140; y < h - 120; y += 60) for (let x = 40 + ((y / 60) % 2) * 30; x < w; x += 60) {
    ctx.beginPath(); ctx.arc(x, y, 4, 0, Math.PI * 2); ctx.fillStyle = paint(mask, A.accent, true); ctx.fill();
  }
  ctx.fillStyle = paint(mask, 'rgba(0,0,0,0.55)', false); ctx.fillRect(110, 440, 520, 300);
  ctx.textAlign = 'center'; ctx.fillStyle = paint(mask, '#eee', false);
  // the panel is 520 wide: the title on one line, else two above the same lines
  const title = fitText(ctx, '900 {px} "Arial Black", sans-serif', A.title.filter(Boolean).join(' '), { size: 48, min: 34, max: 480, lines: 2, size2: 40 });
  baselines(title, title.lines.length > 1 ? 498 : 520).forEach((y, i) => ctx.fillText(title.lines[i], 370, y));
  (A.backLines || []).forEach((t, i) => {
    fitText(ctx, '{px} system-ui, sans-serif', t, { size: 24, max: 480 });
    ctx.fillText(t, 370, 580 + i * 40);
  });
  for (let i = 0; i < 46; i++) { ctx.fillStyle = paint(mask, '#fff', false); ctx.fillRect(250 + i * 5, 680, ((i * 7) % 3) + 1, 46); }
  crimpBands(ctx, mask);
}

// Moonwalk (melee.rs local addition, see README.md): a night sky, a big moon disc in the site's
// accent with an orbit ring, the word MOONWALK across the top and the year under the moon.
// Words come from the style's art: title [word, year], label (the site's name). All original.
function drawFrontMoonwalk(ctx, mask) {
  const w = FACE_W, h = FACE_H;
  const g = ctx.createLinearGradient(0, 0, 0, h);
  g.addColorStop(0, A.background[0]); g.addColorStop(0.55, A.background[1]); g.addColorStop(1, A.background[2]);
  ctx.fillStyle = paint(mask, g, false); ctx.fillRect(0, 0, w, h);
  // stars: a fixed scatter (seeded), foil
  const rnd = prng(20261206);
  for (let i = 0; i < 140; i++) {
    const x = rnd() * w, y = 90 + rnd() * (h - 180), r = rnd() < 0.12 ? 3 : 1.4;
    ctx.beginPath(); ctx.arc(x, y, r, 0, Math.PI * 2); ctx.fillStyle = paint(mask, 'rgba(255,240,225,0.75)', true); ctx.fill();
  }
  // the moon: a lit disc, a soft terminator, plain craters
  const cx = 370, cy = 610, R = 250;
  const halo = ctx.createRadialGradient(cx, cy, R * 0.9, cx, cy, R * 1.5);
  halo.addColorStop(0, 'rgba(255,90,54,0.45)'); halo.addColorStop(1, 'rgba(255,90,54,0)');
  ctx.fillStyle = paint(mask, halo, false); ctx.fillRect(0, cy - R * 1.6, w, R * 3.2);
  const mg = ctx.createRadialGradient(cx - 80, cy - 90, 30, cx, cy, R);
  mg.addColorStop(0, '#ffd2bd'); mg.addColorStop(0.35, A.accent); mg.addColorStop(1, '#7a2412');
  ctx.beginPath(); ctx.arc(cx, cy, R, 0, Math.PI * 2); ctx.fillStyle = paint(mask, mg, false); ctx.fill();
  for (const [x, y, r] of [[-90, -60, 46], [70, 40, 64], [-30, 120, 30], [110, -110, 26], [-140, 70, 22], [20, -150, 18]]) {
    ctx.beginPath(); ctx.arc(cx + x, cy + y, r, 0, Math.PI * 2);
    ctx.fillStyle = paint(mask, 'rgba(90,20,6,0.28)', false); ctx.fill();
    ctx.lineWidth = 3; ctx.strokeStyle = paint(mask, 'rgba(255,214,190,0.35)', true); ctx.stroke();
  }
  // the orbit ring, foil, passing in front of the moon's lower half
  ctx.save(); ctx.translate(cx, cy + 20); ctx.rotate(-0.18); ctx.scale(1, 0.24);
  ctx.beginPath(); ctx.arc(0, 0, R * 1.32, 0, Math.PI * 2);
  ctx.lineWidth = 34; ctx.strokeStyle = paint(mask, A.border, true); ctx.stroke();
  ctx.restore();
  // the title across the top, fitted to the face
  const fitFont = (text, size, max, family) => {
    ctx.font = `700 ${size}px ${family}`;
    while (size > 20 && ctx.measureText(text).width > max) { size -= 4; ctx.font = `700 ${size}px ${family}`; }
    return size;
  };
  const DISPLAY = '"Barlow Condensed", "Arial Narrow", Impact, sans-serif';
  ctx.textAlign = 'center'; ctx.textBaseline = 'alphabetic';
  fitFont(A.title[0], 210, w - 90, DISPLAY);
  const tg = ctx.createLinearGradient(0, 160, 0, 320);
  tg.addColorStop(0, A.titleFill[0]); tg.addColorStop(0.55, A.titleFill[1]); tg.addColorStop(1, A.titleFill[2]);
  ctx.fillStyle = paint(mask, 'rgba(0,0,0,0.55)', false); ctx.fillText(A.title[0], w / 2 + 6, 306);
  ctx.fillStyle = paint(mask, tg, true); ctx.fillText(A.title[0], w / 2, 300);
  // the year under the moon, big
  fitFont(A.title[1], 230, w - 120, DISPLAY);
  ctx.fillStyle = paint(mask, 'rgba(0,0,0,0.6)', false); ctx.fillText(A.title[1], w / 2 + 6, 1046);
  ctx.fillStyle = paint(mask, A.titleFill[0], true); ctx.fillText(A.title[1], w / 2, 1040);
  // the site's name, small, and a thin frame
  ctx.font = '500 30px Hasklig, ui-monospace, monospace';
  ctx.fillStyle = paint(mask, '#e9edf5', false); ctx.fillText(A.label.split('').join(' '), w / 2, 372);
  ctx.lineWidth = 6; ctx.strokeStyle = paint(mask, A.accent, true); ctx.strokeRect(30, 104, w - 60, h - 208);
  crimpBands(ctx, mask);
}

const LAYOUTS = {
  moonwalk: [drawFrontMoonwalk, drawBackStyled],
  nova: [drawFront, drawBack],
  broadcast: [drawFrontBroadcast, drawBackStyled],
  season: [drawFrontSeason, drawBackStyled],
  plain: [drawFrontPlain, drawBackStyled],
};

function canvas2d(w, h) {
  const c = document.createElement('canvas'); c.width = w; c.height = h;
  return [c, c.getContext('2d', { willReadFrequently: true })];
}

// Warp each flat face onto its half of the cylinder-parameterised texture: column u maps to
// x/W = -cos(2πu)/2 on the pack, so the art keeps true proportions on the pouch.
function warped(mask) {
  const [out, octx] = canvas2d(TEX, TEX);
  const [front, backDraw] = LAYOUTS[A.layout] || LAYOUTS.nova;
  for (const [draw, back] of [[front, false], [backDraw, true]]) {
    const [src, sctx] = canvas2d(FACE_W, FACE_H);
    draw(sctx, mask);
    for (let px = 0; px < TEX / 2; px++) {
      const u = (px + 0.5 + (back ? TEX / 2 : 0)) / TEX;
      const xn = -Math.cos(2 * Math.PI * u) / 2;
      const sx = back ? 0.5 - xn : xn + 0.5;
      const col = Math.min(FACE_W - 1, Math.max(0, Math.floor(sx * FACE_W)));
      octx.drawImage(src, col, 0, 1, FACE_H, px + (back ? TEX / 2 : 0), 0, 1, TEX);
    }
  }
  return octx.getImageData(0, 0, TEX, TEX).data;
}

export function packArt(_seed = 1, art = STYLES.nova.art) {
  A = { ...STYLES.nova.art, ...art };
  const colour = warped(false), mask = warped(true);
  const data = new Uint8Array(TEX * TEX * 4);
  for (let i = 0; i < TEX * TEX; i++) {
    data[i * 4] = colour[i * 4]; data[i * 4 + 1] = colour[i * 4 + 1]; data[i * 4 + 2] = colour[i * 4 + 2];
    data[i * 4 + 3] = mask[i * 4];
  }
  return { width: TEX, height: TEX, data };
}

// The page's web fonts the layouts draw with (the system ones need no load): canvas text drawn
// before a web font has loaded is measured and drawn in the fallback, and never redrawn. Resolves
// once they are loaded or failed, or after `ms` at most, so a slow font never holds the pack.
const WEB_FONTS = ['700 100px "Barlow Condensed"', '500 30px Hasklig'];
export function packFontsReady(ms = 2000) {
  if (typeof document === 'undefined' || !document.fonts) return Promise.resolve();
  const load = Promise.all(WEB_FONTS.map((f) => document.fonts.load(f).catch(() => null))).then(() => document.fonts.ready);
  return Promise.race([load, new Promise((r) => setTimeout(r, ms))]).then(() => undefined);
}

// One flat face of a pack's wrapper (740×1200, before the warp onto the pouch) as a canvas: what
// the layouts draw, for checking that their words fit (melee.rs local addition, see README.md).
export function packFace(art = STYLES.nova.art, back = false) {
  A = { ...STYLES.nova.art, ...art };
  const [front, backDraw] = LAYOUTS[A.layout] || LAYOUTS.nova;
  const [c, ctx] = canvas2d(FACE_W, FACE_H);
  (back ? backDraw : front)(ctx, false);
  return c;
}

// ---------------------------------------------------------------- cards
// cardAtlas(entries, seed) -> { width: 2000, height: 1680, data, cols: 5, rows: 3, cellW: 400, cellH: 560 }
//   5×3 cells of 400×560; cell i = atlas slot i (i < 14), cell 14 = the card back. Row 0 = top.
//   entries[i] = { rarity: 0..3, face?: drawable (decoded image / bitmap / canvas), foil: bool,
//                  foilMask?: drawable }.
//   With a face: the face fills the cell; alpha = foil mask (none when foil is off, a light
//   ≈40 % layer over the whole face when foil is on and no mask is given, else the mask's
//   luminance: white = full foil).
//   Without a face: an original procedural NOVA DRIFT card. Foil areas follow the plan (Rare: the
//   art box; Ultra and Secret: the whole frame too), all off when foil is off.
export const CARD_W = 400, CARD_H = 560, ATLAS_COLS = 5, ATLAS_ROWS = 3, BACK_CELL = 14;
// Foil on a supplied face with no mask: a light holo layer over the whole face (≈ 40 %), so the
// face stays readable. A white mask area gives full-strength foil.
const FACE_FOIL = 'rgb(102,102,102)';

const SYL = ['zor', 'va', 'lim', 'ka', 'thel', 'mi', 'ro', 'quen', 'sa', 'dru', 'nyx', 'ae', 'tor', 'bel', 'cy', 'fen', 'gol', 'iru'];
const KIND = ['Golem', 'Wisp', 'Ray', 'Fox', 'Wyrm', 'Moth', 'Sentinel', 'Drake', 'Seer', 'Lynx', 'Crab', 'Owl'];
const RAR_SYM = ['●', '◆', '★', '✦'];
const RAR_NAME = ['COMMON', 'RARE', 'ULTRA RARE', 'SECRET RARE'];

// tiny seeded PRNG (mulberry32): same seed, same card
function prng(seed) {
  let a = seed >>> 0;
  return () => { a = (a + 0x6d2b79f5) >>> 0; let t = a; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
}

export function cardInfo(seed, slot, rarity) {
  const rnd = prng(seed * 7919 + slot * 104729 + 17);
  const pick = (a) => a[Math.floor(rnd() * a.length)];
  const w = pick(SYL) + pick(SYL);
  return { name: w[0].toUpperCase() + w.slice(1) + ' ' + pick(KIND), hue: Math.floor(rnd() * 360), rarity, number: 1 + Math.floor(rnd() * 120) };
}

function drawProceduralCard(ctx, c, mask, foilOn) {
  const W = CARD_W, H = CARD_H, r = c.rarity;
  const P = (col, foil) => paint(mask, col, foil && foilOn);
  const frame = ['#8a8f99', '#4aa3ff', '#c46bff', '#ffcc4a'][r];
  const fullFoil = r >= 2;
  ctx.fillStyle = P(frame, fullFoil); ctx.fillRect(0, 0, W, H);
  ctx.fillStyle = P('#15121f', false); ctx.fillRect(16, 16, W - 32, H - 32);
  ctx.fillStyle = P(`hsl(${c.hue},45%,82%)`, fullFoil); ctx.fillRect(22, 22, W - 44, 46);
  ctx.fillStyle = P('#111', false); ctx.font = 'bold 26px system-ui, sans-serif'; ctx.textAlign = 'left';
  ctx.fillText(c.name, 34, 54, W - 120);
  ctx.textAlign = 'right'; ctx.fillText(RAR_SYM[r], W - 34, 54);
  const ax = 30, ay = 78, aw = W - 60, ah = 250;
  const g = ctx.createLinearGradient(0, ay, 0, ay + ah);
  g.addColorStop(0, `hsl(${c.hue},70%,30%)`); g.addColorStop(1, `hsl(${(c.hue + 60) % 360},80%,60%)`);
  ctx.fillStyle = P(g, r >= 1); ctx.fillRect(ax, ay, aw, ah);
  ctx.save(); ctx.beginPath(); ctx.rect(ax, ay, aw, ah); ctx.clip();
  ctx.fillStyle = P(`hsl(${(c.hue + 30) % 360},90%,75%)`, r >= 1);
  ctx.beginPath(); ctx.arc(ax + aw * 0.7, ay + 70, 40, 0, Math.PI * 2); ctx.fill();
  ctx.fillStyle = P(`hsl(${c.hue},40%,16%)`, false);
  ctx.beginPath(); ctx.moveTo(ax, ay + ah); ctx.lineTo(ax + 90, ay + 120); ctx.lineTo(ax + 170, ay + 190); ctx.lineTo(ax + 260, ay + 100); ctx.lineTo(ax + aw, ay + 200); ctx.lineTo(ax + aw, ay + ah); ctx.fill();
  ctx.fillStyle = P(`hsl(${(c.hue + 180) % 360},80%,70%)`, false);
  star(ctx, ax + aw * 0.45, ay + 150, 46, 18, 6); ctx.fill();
  ctx.restore();
  ctx.lineWidth = 4; ctx.strokeStyle = P(frame, fullFoil); ctx.strokeRect(ax, ay, aw, ah);
  ctx.fillStyle = P('#efe9dc', false); ctx.fillRect(30, 342, W - 60, 170);
  ctx.fillStyle = P('#333', false); ctx.font = '18px system-ui, sans-serif'; ctx.textAlign = 'left';
  ['When this card enters play,', 'draw a card. Its holo shines', 'brighter under starlight.'].forEach((s, i) => ctx.fillText(s, 44, 374 + i * 28));
  ctx.font = 'bold 22px system-ui, sans-serif'; ctx.textAlign = 'right'; ctx.fillText(`${3 + r * 2} / ${2 + r * 2}`, W - 44, 494);
  ctx.fillStyle = P('#ccc', false); ctx.font = '14px system-ui, sans-serif'; ctx.textAlign = 'center';
  ctx.fillText(`${RAR_NAME[r]} · ND-${String(c.number).padStart(3, '0')}`, W / 2, H - 26);
}

// Card back in the pack style's colours and words (default: the NOVA DRIFT back).
function drawCardBack(ctx, mask, art) {
  const W = CARD_W, H = CARD_H, b = art.cardBack || ['#5b2bb5', '#120830', '#2a1a55'];
  const g = ctx.createRadialGradient(W / 2, H / 2, 20, W / 2, H / 2, 360);
  g.addColorStop(0, b[0]); g.addColorStop(1, b[1]);
  ctx.fillStyle = paint(mask, g, false); ctx.fillRect(0, 0, W, H);
  ctx.lineWidth = 14; ctx.strokeStyle = paint(mask, b[2], false); ctx.strokeRect(7, 7, W - 14, H - 14);
  star(ctx, W / 2, H / 2, 120, 50, 8, 0); ctx.fillStyle = paint(mask, art.cardBackStar || '#ffcc55', true); ctx.fill();
  ctx.font = 'italic 900 52px "Arial Black", sans-serif'; ctx.textAlign = 'center';
  const [t0, t1] = art.title || ['NOVA', 'DRIFT'];
  ctx.fillStyle = paint(mask, '#fff', true);
  ctx.fillText(t0, W / 2, H / 2 - 150, W - 40); ctx.fillText(t1, W / 2, H / 2 + 190, W - 40);
}

export function cardAtlas(entries, seed = 1, art = STYLES.nova.art) {
  const AW = CARD_W * ATLAS_COLS, AH = CARD_H * ATLAS_ROWS;
  const [col, cctx] = canvas2d(AW, AH), [msk, mctx] = canvas2d(AW, AH);
  mctx.fillStyle = '#000'; mctx.fillRect(0, 0, AW, AH);
  const cell = (i, ctx, draw) => {
    ctx.save(); ctx.translate((i % ATLAS_COLS) * CARD_W, Math.floor(i / ATLAS_COLS) * CARD_H);
    ctx.beginPath(); ctx.rect(0, 0, CARD_W, CARD_H); ctx.clip();
    draw(ctx); ctx.restore();
  };
  entries.slice(0, BACK_CELL).forEach((e, i) => {
    const foil = !!e.foil;
    if (e.face) {
      cell(i, cctx, (ctx) => ctx.drawImage(e.face, 0, 0, CARD_W, CARD_H));
      cell(i, mctx, (ctx) => {
        if (!foil) return;
        if (e.foilMask) ctx.drawImage(e.foilMask, 0, 0, CARD_W, CARD_H);
        else { ctx.fillStyle = FACE_FOIL; ctx.fillRect(0, 0, CARD_W, CARD_H); }
      });
    } else {
      const info = cardInfo(seed, i, e.rarity | 0);
      cell(i, cctx, (ctx) => drawProceduralCard(ctx, info, false, foil));
      cell(i, mctx, (ctx) => drawProceduralCard(ctx, info, true, foil));
    }
  });
  cell(BACK_CELL, cctx, (ctx) => drawCardBack(ctx, false, art));
  cell(BACK_CELL, mctx, (ctx) => drawCardBack(ctx, true, art));
  const c = cctx.getImageData(0, 0, AW, AH).data, m = mctx.getImageData(0, 0, AW, AH).data;
  const data = new Uint8Array(AW * AH * 4);
  for (let i = 0; i < AW * AH; i++) {
    data[i * 4] = c[i * 4]; data[i * 4 + 1] = c[i * 4 + 1]; data[i * 4 + 2] = c[i * 4 + 2];
    // mask luminance (a supplied mask may be coloured)
    data[i * 4 + 3] = Math.round(0.299 * m[i * 4] + 0.587 * m[i * 4 + 1] + 0.114 * m[i * 4 + 2]);
  }
  return { width: AW, height: AH, data, cols: ATLAS_COLS, rows: ATLAS_ROWS, cellW: CARD_W, cellH: CARD_H };
}

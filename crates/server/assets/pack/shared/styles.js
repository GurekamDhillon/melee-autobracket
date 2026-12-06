// Pack styles: everything that differs between kinds of pack is data here, not code.
// openPack(container, cards, { packStyle: 'nova' | { ...overrides } }).
// A style object:
//   art:     wrapper art (palette and words for the procedural packArt; all original)
//   pacing:  auto-peel speed (turns/s, ≤ 2), reveal / slide / fan seconds, glow multiplier,
//            burst seconds (sent to the core with Bridge.set_pacing)
//   pacing.finalSlide: seconds of the slide that uncovers the last (rarest) card (slow motion)
//   effects: bloom (strength, radius, threshold); burst { kind: ring | confetti | beams, scale }
//            (0 = off); wrapper { foil (mask multiplier), sparkle (density), tint (foil metal),
//            holo (rainbow film vs plain metal, 0.6 = the approved look) };
//            glint (gold sweep over the top card, 0 = off); revealBeams (light beams while the
//            cards rise)
// The peel physics is locked (owner-approved); a style changes only its pace (peelTurnsPerSec).
export const STYLES = {
  nova: {
    name: 'NOVA DRIFT (default)',
    art: {
      layout: 'nova',
      title: ['NOVA', 'DRIFT'],
      tagline: 'TRADING CARD GAME',
      label: 'BOOSTER PACK',
      count: '10',
      background: ['#22104a', '#4a1f8c', '#0c5a78'],
      backBackground: ['#160a30', '#0a2f48'],
      titleFill: ['#fff6c8', '#ffc53a', '#ff7b1c'],
      emblem: ['#ffe9a8', '#ff7a3d', '#5a0f4a'],
      accent: '#ffd76a',
      border: '#c9b6ff',
      badge: '#e0245e',
      crimp: ['#b9b2d6', '#f2efff', '#8f86b8'],
    },
    pacing: { peelTurnsPerSec: 1.0, reveal: 1.2, slide: 0.45, finalSlide: 0.45, fan: 0.6, flash: 1.0, burst: 0.8 },
    effects: {
      bloom: { strength: 0.35, radius: 0.35, threshold: 1.4 },
      burst: { kind: 'ring', scale: 1.0 },
      wrapper: { foil: 1.0, sparkle: 0.35, tint: [1, 1, 1], holo: 0.6 },
      glint: 0, revealBeams: false,
    },
  },

  // Event: broadcast look in the event's colours; quick and punchy, confetti, gold glint.
  event: {
    name: 'Event',
    art: {
      layout: 'broadcast',
      title: ['SPRING', 'CLASH'],
      tag: 'LIVE',
      tagline: 'EVENT PACK',
      label: 'Finals weekend edition',
      count: '10',
      background: ['#0d1030', '#13c8b4', '#ff3d7f'],
      backBackground: ['#0d1030', '#271052'],
      backLines: ['Event pack · 10 cards', 'Winner’s card inside'],
      titleFill: ['#ffffff', '#e6fffb', '#9ff3ea'],
      accent: '#ffd34d',
      badge: '#ff3d7f',
      crimp: ['#9fe9df', '#f3fffd', '#5fbfb3'],
      cardBack: ['#ff3d7f', '#0d1030', '#13c8b4'], cardBackStar: '#ffd34d',
    },
    pacing: { peelTurnsPerSec: 2.0, reveal: 0.7, slide: 0.3, finalSlide: 0.4, fan: 0.4, flash: 1.2, burst: 0.9 },
    effects: {
      bloom: { strength: 0.45, radius: 0.35, threshold: 1.3 },
      burst: { kind: 'confetti', scale: 1.0 },
      wrapper: { foil: 1.0, sparkle: 0.35, tint: [1, 1, 1] },
      glint: 1.0, revealBeams: false,
    },
  },

  // Season: premium black and gold, heavier foil, embossed number; slow and ceremonial.
  season: {
    name: 'Season',
    art: {
      layout: 'season',
      title: ['SEASON', 'THREE'],
      number: '3',
      tagline: 'LADDER SEASON PACK',
      label: 'Limited season edition',
      count: '10',
      background: ['#151008', '#050403', '#120d06'],
      backBackground: ['#0a0806', '#1d150a'],
      backLines: ['Season pack · 10 cards', 'Rarest card revealed last'],
      titleFill: ['#fff4cf', '#e6b955', '#9a6a1c'],
      accent: '#e0b65a',
      crimp: ['#b08a3e', '#ffe9a8', '#7a5a22'],
      cardBack: ['#2a2010', '#050403', '#8a6a2a'], cardBackStar: '#e0b65a',
    },
    pacing: { peelTurnsPerSec: 0.6, reveal: 2.2, slide: 0.6, finalSlide: 2.4, fan: 1.2, flash: 1.6, burst: 2.0 },
    effects: {
      bloom: { strength: 0.5, radius: 0.5, threshold: 1.2 },
      burst: { kind: 'beams', scale: 1.0 },
      wrapper: { foil: 1.0, sparkle: 0.6, tint: [1.0, 0.8, 0.45], holo: 0.18 },
      glint: 0, revealBeams: true,
    },
  },

  // Collection (weekly): plain, cheaper-feeling foil; fast open, quick flip.
  collection: {
    name: 'Collection',
    art: {
      layout: 'plain',
      title: ['WEEKLY', 'COLLECTION'],
      tagline: '10 cards',
      label: 'No. 49',
      count: '10',
      background: ['#9aa3ad', '#5b6f8a', '#2c3a4f'],
      backBackground: ['#8c949e', '#6d7681'],
      backLines: ['Weekly collection · 10 cards'],
      accent: '#c8d0d8',
      crimp: ['#a7aeb6', '#d9dde2', '#8a929b'],
      cardBack: ['#7d8794', '#3c4655', '#a7aeb6'], cardBackStar: '#dfe4ea',
    },
    pacing: { peelTurnsPerSec: 2.0, reveal: 0.6, slide: 0.25, finalSlide: 0.3, fan: 0.35, flash: 0.6, burst: 0.5 },
    effects: {
      bloom: { strength: 0.25, radius: 0.3, threshold: 1.6 },
      burst: { kind: 'ring', scale: 0.5 },
      wrapper: { foil: 0.45, sparkle: 0.06, tint: [1, 1, 1], holo: 0.45 },
      glint: 0, revealBeams: false,
    },
  },
};

// name or partial object (merged over the default, one level deep per section)
export function resolveStyle(style = 'nova') {
  const base = STYLES.nova;
  if (typeof style === 'string') {
    if (!STYLES[style]) throw new RangeError(`unknown packStyle '${style}' (have: ${Object.keys(STYLES).join(', ')})`);
    return STYLES[style];
  }
  const out = { ...base, ...style };
  for (const k of ['art', 'pacing', 'effects']) out[k] = { ...base[k], ...(style[k] || {}) };
  for (const k of ['bloom', 'burst', 'wrapper']) out.effects[k] = { ...base.effects[k], ...((style.effects || {})[k] || {}) };
  return out;
}

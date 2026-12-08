# Card inspect page with real moment clips: design (2026-12-07)

## Why

The owner, after opening packs during tonight's playtest (Dec 7): there is no way to click a card and inspect it
or read about it; clicking a binder card just opens the player page. The binder also covers the card pictures with
text (`×13`, `Moves`, `Rare`), and some of it repeats what the card already shows. He wants a page per card, with
the card in the 3D (three.js) viewer the pack opening uses, and the details readable beside it. He chose to show the
card's own moment as **real game footage** (option A below).

He also said the cards as a whole need new design choices from scratch. This doc covers only the inspect page and
its clips. The card faces themselves get their own later round, so this page shows whatever face a card has now and
must not depend on the current face layout.

## Goals

- Every card in the binder opens its own page at a shareable address.
- The page shows the card in 3D: drag to turn it, and the foil catches the light. It reuses the pack opening's
  renderer (`assets/pack/b/renderer.js`, vendored three.js).
- Beside the card, its details in text:
  - kind (player, move, whiff, moment), fighter, move, rarity, foil, copies owned;
  - where it came from: set, game, stage and time in the game, with links to the set and its recap;
  - for player cards: the player's season line (rank, rating) and a link to their page.
- The moment that earned the card plays as a short clip of real game footage, rendered by our engine from that
  game's replay on the GPU.
- The binder drops its text labels from the card pictures. The count, set and rarity move to the inspect page; the
  binder may keep a small count mark if the redesign wants one (left to the card redesign).

## Non-goals

- No new card face design. That's the next round with the owner.
- No clips for player cards (they are not one moment). Their page shows the card and the season line.
- No sentences of site copy without the owner's OK: labels and numbers only (standing rule). The "what it means"
  line for each card kind is drafted and shown to him before it ships.
- No CPU or software rendering of clips, ever (standing rule). No rented GPU (Hostinger) until he says so.
- No players running tools: clips appear by themselves.

## Anti-goals

- A page that loads slowly or janks while the 3D card turns.
- A clip that shows the wrong moment, or footage of a game that didn't play back exactly.
- Clips of a player who turned public recaps off, shown to anyone else.

## Approaches considered

- **A. Real footage, pre-rendered on the owner's GPU (chosen).** When a move, whiff or moment card is granted, a
  clip job is queued: a few seconds around the card's frame, rendered from the game's `.slp` by our engine
  (`melee.exe`, the clips pipeline behind `assets-private/clips/render-clip.bat`), encoded with NVENC, uploaded to
  the site and stored with the replay. Looks exactly like the game. Costs a render per card, a job queue and
  storage, and needs the desktop (later the Proxmox GPU VM) running to fill the queue.
- **B. Drawn replay in the browser.** Animate the card's silhouette over the stage outline from the frame data the
  site already serves. Instant and free, but stylised. Not chosen.
- **C. B first, then A.** Not chosen: the owner picked A outright.

## Decided

- Option A, real footage. Until a card's clip exists, its page shows the card and details with a quiet "clip
  coming" state. No drawn substitute.
- The 3D viewer is the pack opening's renderer, not a new one.

## The pieces

1. **Route and page.** `GET /cards/view/{kind}/{…}` (exact keys left to the builder; they must identify one card
   of one collection: `card_kind`, `card_account`, `season_id`, `card_ref`). Public, like the binder. Owner-only
   facts (copies owned) appear only for the signed-in owner.
2. **API.** `GET /cards/api/view/...` returns the card's face URL, kind, rarity, foil, the owner's count (own only),
   its source (set id, game no, stage, frame, opponent) and the clip URL or its state (`queued`, `ready`, `none`).
   For move and whiff cards, the source is the event that granted it; `card_moments` already holds game, side,
   frame and move for moments. Move and whiff grants need the same record (game id, side, frame); add it where the
   grant happens.
3. **Binder.** Clicking a card opens its page instead of the player page. The labels come off the pictures.
4. **Clip jobs.** A table `card_clips` (card key, game id, from/to frame, state, file, sha, created/updated). A job
   is queued when a clip-worthy card is first granted (not per copy). The site exposes a claim/upload API for a
   render worker, authenticated with a worker key (like the ladder client keys, never the organiser key).
5. **Render worker.** Runs on the desktop first (memory: GPU farm local-first), as a gdws-style worker with caps
   `gpu,nvenc`: claim a job, fetch the game's `.slp` from the site, render frames `frame-90 .. frame+90` (about 3 s;
   exact window is the builder's call) at 1280×720 60 fps h264 NVENC, upload, mark ready. Below-normal priority,
   pauses while the owner plays (owner-play lock), like `render-clip.bat`. Refuses to clip a game that doesn't play
   back exactly (the clips pipeline already checks this).
6. **Storage and serving.** Clips stored on the VPS beside the replays (replay retention rule), served same-origin
   with the same visibility as the recap: if a set's player turned public recaps off, only the set's players get the
   clip.

## Constraints

- Staging first (bracket.gsd.sh); production later with the rest.
- Zero game-lag rule doesn't apply to the site, but the worker must never run while the owner is in a match.
- The vanilla ISO stays on the render machine; never uploaded.
- Character pictures on the card itself remain the approved silhouettes (owner, Dec 7); this work adds none.

## Left to the builder

- Exact URL shapes and table columns.
- Clip window, resolution and bitrate within the rules above.
- How the 3D viewer is factored out of the pack opening to be shared.
- Backfill: queue clips for cards granted before this ships.

## Calls made after the builder check (mine, for the owner to check)

- **What a page is.** A card is one fighter-and-move (or player, or moment) card about one player, in one season:
  key `card_kind`, `card_account` (the player the card is about), `season_id`, `card_ref`. The page is the same for
  everyone. "Copies owned" shows only to a signed-in viewer who holds it. Anyone can open any card's page.
  Clips are stored per card key, not per owner.
- **Visibility.** The page is always public. If either player of the source game turned public recaps off, an
  outsider sees no clip and no source block (game, stage, opponent, set links), and the API reports the clip as
  `none` for them. Both of the set's players still see everything. Same rule as `ladder/routes.rs` frames access.
- **Replays and the engine.** The worker fetches the `.slp` the site keeps. If it is gone, or the game does not
  play back exactly, the clip is `none` and is retried once whenever the worker's engine build changes. The worker
  uses a pinned engine build named in its config (the current owner/candidate build), never a lane build.
- **Content.** Game sound effects on, music off. The page autoplays muted with an unmute button. The window starts
  about 1 s before the event and ends about 1.5 s after the last hit of the combo it belongs to (or after the
  move ends, for whiffs), capped at 8 s. 1280×720 60 fps h264 NVENC.
- **Queueing.** A clip job is created when a card first exists for a player in a season (when a pack first grants
  it to anyone), and again when its source event changes (below). Backfill queues moment cards first, then move
  cards, newest season first. Hours or days of "clip coming" on staging are fine.
- **Worker.** A new mode of the game exe's existing clip renderer, driven by a small worker script on the
  workspace side (gdws worker, caps `gpu,nvenc`). Worker keys are a new key kind issued by the admin CLI, like
  ladder client keys. The site side lives in this repo; the worker script in the workspace repo.
- **Cards without a fighter** (`any/<move>`): the page omits the fighter field. "What it means" lines are stubs
  (labels only) until the owner approves wording.
- **Clips are for moment cards only** (owner, Dec 7: "prolly just moment cards"). A moment card is one exact moment
  (`card_moments`: game, side, frame, move), so its clip is that moment. Move and whiff cards get no clip: their page
  shows the card and details only. This supersedes every mention above of clips for move or whiff cards and of
  recording a granting event for move and whiff grants (piece 2's last sentence). Backfill is moment cards only.

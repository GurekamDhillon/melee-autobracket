# melee.rs site structure (design)

**Status:** design, worked out with the owner on 2026-12-08.

**Sources:**
- The audit of the deployed site (bb9bcd6): `E:\Projects\Melee Workspace\scratch\siteaudit\SITEMAP.md`, with its 40 screenshots.
- The owner's decisions: `scratch\siteaudit\DECISIONS.md`. This document carries them.

## Why

The site grew one page at a time, and the owner finds it confusing:
- "Players" opens the card binder.
- A player has three unlinked pages: the binder, the bracket profile and the ladder profile.
- Menu labels don't match page titles.
- Cards are spread over four pages.
- Live sets appear in five places.
- Raw `{"error":"no such route"}` comes back for addresses people will guess.
- There's no home for clips and highlights.

The site is heading for the closed alpha, so it has to read as one product.

## Goals

**1. One structure.** The top menu, left to right:
- **Ladder**: the queue, and set pages with the recap as a tab. `/r/{share}` stays as the share address.
- **Events**: upcoming and past in one list (today's Schedule and History), plus each event's page.
- **Players**: everyone (ladder and bracket), searchable. Each player has one profile.
- **Cards**: the binder (Season / Mine), card pages and packs.
- **Watch**: live sets, the stream page, and Clips (highlights).

**The account menu:** My profile · My cards · Packs · Settings (including the overlay links) · Moonwalk · Admin (admins only) · Sign out.

**The footer:** the sections, History, Privacy and Terms.

**2. One profile per player.** It is keyed to the account and has these sections:
- **Ladder:** rank, sets, recaps.
- **Events:** placings, head to head.
- **Cards:** their collection.
- **Clips:** their moments.

A tag with no account gets a simple profile: events and head to head only.

**3. Tags and identity:**
- **Claiming a tag needs proof.**
  - It is approved automatically when the tag's replays carry the claimant's Slippi connect code.
  - Otherwise the claim goes to the organiser review queue, with the claimant's note.
  - Nobody can take someone else's results.
- **An account can hold several tags:** a main tag, with "also played as …" listed under it.
- **Once a tag is claimed,** its history joins the account's profile, and the tag's old address redirects there.

**4. Aliases.** A player can enter an event under an alias from their own account.
- The public sees only the alias's own simple page.
- The link to the account is visible only to the player and the organisers.
- An alias's results **count toward nothing public** (rank, stats, profile) until the player reveals it.
- Revealing is the player's choice, never automatic. On reveal, the alias joins the profile like a claimed tag.

**5. Clips and highlights:**
- **Watch → Clips:** event highlights, filterable by event, player, character and stage. Each clip links to its set, its players and its moment card (if any).
- **Each profile has a Clips tab.** Signed in, a player may hide their own clips from public view or flag a bad pick. They cannot remove other players' clips.
- **Admin → Highlights:** auto-picked moments queue there after each event. An organiser approves, rejects, re-trims or pins the event's reel.
- **Nothing auto-picked goes public without approval.**
- The clip worker and queue from the card-page work render these too: new job kinds, the same worker, the same GPU/NVENC-only rules.

**6. No dead ends, no raw JSON for people:**
- **A browser request** to an unknown page path gets one "not found" page in the site layout. It still returns HTTP 404.
- **Missing players, events, sets and recaps** get that page too, not HTTP 200 with an empty shell.
- **API paths** (`/v1/`, `/ladder/api/`, `/cards/api/`, `/account/api/`, `/admin/api/`) keep JSON.
- **Common guesses redirect:**
  - `/events` → Events
  - `/live` → Watch
  - `/cards`, `/binder`, `/collection` → Cards
  - `/account/packs` → Packs
  - `/settings` → Settings
  - `/profile`, `/me` → My profile
  - `/login`, `/signin` → sign-in
  - `/brackets`, `/results` → Events
- **Every page links onward:** the live view, the recap and Moonwalk get their way back.

## Non-goals and anti-goals

- **No new copy without the owner's OK.**
  - The section names Cards, Events and Watch are approved.
  - Every other player-facing sentence or label is a placeholder in a list for him.
  - Privacy and Terms text needs his OK before it goes live; until then the pages hold a placeholder he has seen.
- **No visual redesign.** Pages keep the Broadcast look; only structure, navigation and the new features change.
- **Don't break shared links:**
  - every old address keeps working, as a permanent (301) redirect;
  - recap share links (`/r/...`) and overlay URLs are unchanged.
- **No public exposure of an alias owner**, anywhere: API responses, page source, card data, clip pages, search and sitemaps included.
- **Not the game's in-game set flow:** that is a separate project, `2026-12-08-set-flow-screens-design.md` in the workspace repo.

## Constraints

- **The site is staging first:** bracket.gsd.sh, branch site-models. Production deploys are the owner's call.
- **The Discord-membership rule** for the ladder stays.
- **Licensing:** the server and hosted services are AGPL-3.0+.
- **Data:**
  - Bracket entrants are tags (with an optional `player_key`); ladder players are accounts.
  - Claims and aliases need new tables (migrations after the current last, 0029).
  - No existing data is rewritten until a claim or reveal is approved.
- **Replays and connect codes:**
  - Claim proof reads the codes already stored with ladder games and uploaded replays.
  - A tag with no replay carrying a code can only be claimed through organiser approval.
- **Clips:** GPU render only (NVENC), never CPU; the worker skips while the owner plays.

## Approaches considered

- **A. In phases, each one going live on its own (chosen by the owner):**
  1. **Quick fixes:** the 404 page and redirects, menu names, Privacy and Terms pages, the dead-end links, and the signed-out `/packs` sign-in.
  2. **Cards:** `/cards` with the binder, card pages and packs. "Players" stops being the binder. The old paths redirect.
  3. **One profile:** profile, tag claims, several tags per account, private aliases.
  4. **Events:** Schedule and History merged.
  5. **Watch and Clips:** live sets folded into Watch, Watch → Clips, profile Clips tabs, Admin → Highlights, and the new clip job kinds.
- **B. Rebuild the whole shell at once:** rejected. One big review, nothing visible until the end, and too risky before the closed alpha.

## Left to the builder

- The exact URL for a profile: by account, `/players/{tag}` with the tag resolving to its account, or both (with a redirect).
- How search works on Players (client-side over a list or a server query).
- The table layout for claims and aliases, and the review-queue item kinds.
- Highlight scoring: reuse the moment selection, with top N per event.
- How the reel is presented.

## After the builder check (Dec 8)

**The owner's answers:**
- **Aliases are fully hidden.** For an aliased set, the claimant's connect code, Slippi display name and tag never appear publicly. That covers the live view, the stream desk, recaps, moment cards, clips (including what the render shows), overlays, API responses, page source and downloadable replays: the replays are served with the code and name scrubbed. The owner accepts the extra work.
- **First sign-in step.** After the first Discord sign-in, the player picks their tag (shown publicly; no Discord names appear on the site) and types their Slippi connect code once. The typed code is a claim until it is proven. When the player's games show a different code (a ladder broadcast's slippi_uid, the in-game link, or uploaded replays), the system catches it: the player is asked to confirm, and an unresolved mismatch goes to the organiser queue.

**My calls (the owner can override):**
- **What counts as automatic proof:** only verified codes count.
  - Verified means `ladder_links.code`, proven by `slippi_uid`, or the in-game link-code / client-key flow.
  - A self-typed code (`accounts.connect_code`) is never proof.
  - A tag auto-claims when it has at least one replay carrying a code and every coded replay matches one of the claimant's verified codes.
  - Tags already linked through `players.account_id` count as claimed.
- **Aliases are per event, chosen when entering it on the website.**
  - The player's game then plays that event's sets under the alias with no extra step.
  - The ladder (ranked queue) always uses the player's main identity; there are no aliases on the ladder.
  - An alias has its own `players` row, linked privately to the account.
- **Hiding a clip** removes it from the player's own profile only. It stays on the opponent's profile and in the event reel.
- **Flagging a clip** sends it to the organiser queue and doesn't hide it.
- **Privacy and Terms:** phase 1 ships without their links until the owner approves the text. A draft goes to him first.

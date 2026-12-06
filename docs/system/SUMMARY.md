# Design-system pass (syspass-opus)

One of two independent attempts at `_build/agy-reviews/syspass/brief.md`: Material 3's lessons
(roles, one state system, targets, adaptive layout, an inventory) without Material's look.
Branch `syspass-opus` from `a398cc3`. The inventory is `docs/system/components.html`: open it
from disk; it links the real `crates/server/assets/site.css`.

## What changed

| commit | what |
|---|---|
| role tokens over the Signal palette | A role layer over the palette; every rule in site.css names a role. Every role resolves to the value the rule had. |
| one interaction-state system, … | States, one focus ring, button kinds, coarse-pointer targets, named breakpoints, shared parts (notice kinds, empty, loading, field, switch, settings list, card-link, count). |
| plain pages on the shared parts | Settings on the title row + panel + settings list + switch; the queue's code box is the shared field and Verified the success chip; every page's `#status` is the error notice. |
| the label colour meets AA (+ follow-up) | `--c-muted` #6b7480 → #808997. |
| components.html, this file | |

## Tokens

Three layers at the top of `site.css`:

1. **Palette** `--c-*`, defined once (a test pins that): bg, raised, rule, rule-soft, line, text,
   text-2, muted, chart, accent; faces `--f-display`, `--f-mono`, `--f-sans`.
2. **Roles**, what rules use:
   - colour: `--color-surface`, `-surface-raised`, `-surface-sunk`, `-surface-hover`, `-text`,
     `-text-muted`, `-text-subtle`, `-accent`, `-on-accent`, `-accent-face`, `-danger`, `-live`,
     `-live-hover`, `-on-live`, `-success`, `-rule`, `-rule-soft`, `-outline`, `-outline-strong`,
     `-outline-input`, `-outline-hover`, `-focus`, `-discord`, `-discord-hover`, `-scrim`
   - type (font shorthands): `--type-display` (40-64 px), `-headline` (28), `-title` (20),
     `-body` (15/1.5), `-control` (14/600), `-meta` (13 mono), `-label` (11 mono, uppercase);
     sizes `--size-body/-control/-meta/-label`
   - spacing: `--sp-1…7` = 4, 8, 12, 16, 24, 32, 48 px; `--section`, `--gutter`
   - radius: `--radius-xs/sm/md/lg/xl/full` = 4, 6, 8, 12, 16, 999 px
   - elevation: `--elev-0` none, `-1` a 1 px ring, `-2` menus, `-3` a lifted card
   - motion: `--dur-short/medium/long` = 67, 150, 300 ms; `--ease-standard`,
     `--ease-emphasized`; the reduced-motion rule at the end of the file stops all of it
   - states: `--state-hover`, `--state-press` (text-colour layers), `--state-disabled-opacity`,
     `--focus-ring`, `--focus-offset`, `--target` (44 px), `--control-h` (40 px)
3. **Older names** (`--surface`, `--accent`, `--outline`, `--p1`, `--m-hover`, `--ease`…) as
   aliases of a role: live.js reads six of them, page sheets use `--ease` and `--focus`.

Breakpoints, named in the header comment (a custom property cannot sit in a media query):
compact `(max-width: 599px)`, medium `600-1023`, expanded `(min-width: 1024px)`.

## Decisions and why

- **Palette kept, roles added above it.** Tests pin the palette names and scripts read them;
  roles say what a value is for, which is the M3 lesson. The substitution was mechanical, so the
  showcase pages get the same values.
- **`--accent` was not the accent.** It meant "hover, one step up from a panel". Rules now say
  `--color-surface-hover`; the alias stays because live.js reads it.
- **Showcase art keeps its raw values**: trading-card metals, broadcast glows, the split-flap
  board, the big display numbers, and their own 720/860/980/1180 px widths. They are
  compositions, not system. The shell, shared parts and plain pages use tokens only.
- **States are layers, not new colours.** Hover and press lay a veil of the text colour over
  whatever fill a control has (a background-image), so one rule serves outline, filled and Discord
  buttons, segmented toggles, menu items and the switch. Text-only controls dim when pressed.
  Disabled is one opacity everywhere and drops hover.
- **One focus ring**: 2 px of the text colour, 2 px off (inset in the account menu). Some rules
  had 3 px rings, and the bracket strip's discs and Key button had one in the panel-edge colour
  (nearly invisible): fixed. The schedule's paper cards keep their ink ring (light surface).
- **Targets follow the pointer.** `@media (pointer: coarse)` raises nav links, the account button
  and its items, footer links, buttons, fields, selects and toolbar toggles to 44 px; LIVE and the
  switch grow an invisible hit area. A narrow desktop window keeps today's look.
- **Contrast.** Labels were 3.8:1 on a panel; now 5.1:1 (4.7:1 on a hovered row). This is the
  only change on the showcase pages (at most 21/255 per channel). LIVE's and Discord's hovers
  went lighter and dropped white text to 4.0:1; both now darken (5.6:1; Discord's own darker
  blurple). Fields and the switch have a 3:1 edge, which the players page's filter also gets.
- **A success colour**, one green for one job (the Verified chip). Signal is otherwise one hot
  colour; easy to drop.
- **Errors use the accent**: an accent bar at the notice's start and a tinted edge, the word
  always there ("Error 404").
- **Loading is shared**: every page already marks `<main aria-busy="true">` until its data comes;
  a 2 px accent line now runs under the top bar meanwhile. Settings and the queue mark busy too.
- **Breakpoints**: the top bar, the bracket toolbar and the art hero used 640 px; now compact.

## Proof

- Before/after: the base and this branch's flow demo, 1440 and 390 wide (and 390 with touch),
  reduced motion. Showcase pages (ladder, ladder player, packs, Moonwalk): only the label colour
  differs (largest channel change 21/255); the player page also differs in its random overlay
  token, seed data. Plain pages differ where intended (Settings, the queue's field and chip, the
  error notice, the players filter's edge).
- Shots: `E:\Projects\assets-private\mockups\shots\syspass-opus-*` (inventory, crops, diffs).

## Next

- Move the page sheets (`packs.css`, `moonwalk.css`, `recap.css`, `link.css`) onto role names;
  switch live.js's reads to roles; drop the aliases.
- The showcase pages' own controls (`.mw-btn`, `.rc-btn`, `.ink-btn`, `.sc-btn`, `.pl-seg`) on the
  same state layers; a 44 px touch hit area for the small table links (`.ld-go`).
- A lint rule: no hex or px font size outside `:root` and the showcase blocks.
- The empty state where lists can be empty today (latest sets, history).
- A screenshot test of `components.html`, so the inventory cannot drift.

## Words needing owner approval

On the Settings page only; each word exists elsewhere on the site already:

- **Account**: the title row's label (today the page's tab title)
- **Settings**: the title (today the account menu's item)
- **Recaps**: the panel's label

No other visible word was added outside the internal inventory page.

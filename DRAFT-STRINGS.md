# Skins everywhere (site): user-visible strings for the owner's approval

Tasks 1-8 of the plan. Labels and data are not copy; the sentences below (none shipped as prose yet) are DRAFT.
No help sentence is shown anywhere until the owner approves one.

## Shipped as labels (owner-named or plain data, no sentence)

| Where | String | Note |
|---|---|---|
| Account settings page, one new switch (`assets/pages/account.html`) | `Public skin` | A label, in the pattern of "Public recaps" (the no-prose lint refuses a sentence). No help text under it. Off by default. |

## Pending skin placeholder data (stored, not a sentence)

A skin that a client reports before anyone has named it is stored with the title `Nucleus <mod>/<file>`, an empty author and the page link `https://ssbmnucleus.net/post/<mod>`. An admin (or the box, via `melee skins info`) replaces them. They appear only on the admin page.

## Not written yet (Tasks 9-10, not in this batch)

Credit lines (`title · author`), the admin Skins tab's button labels (Approve, Reject, Make default) and filter names, and any help sentence for the "Public skin" switch. Each needs the owner's OK before it ships.

## API error messages (JSON `error` text, for clients and logs, not page copy)

`bad_report`, `not_your_set`, `rate`, `bad_seed`, `bad_state`, `bad_meta`, `not_approved`, `wrong_slot`, `bad_size`, `lease`, `bad_query`. Codes are stable; the English `error` strings are developer-facing.

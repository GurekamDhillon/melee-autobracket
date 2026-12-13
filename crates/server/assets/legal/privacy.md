# Privacy

melee.rs runs a Melee ladder and brackets. It is run by GD. This page says what we keep about you, why, and how to get it removed.

## The short version on replays

**By default, your replays help improve rankings and highlights.** Qualifying replays you upload through Moonwalk and replays of your ladder or bracket games may join our collection, after we strip display names, connect codes and Slippi user ids. You can opt out at any time with **Save my replays** in Settings or **Analyse only, don't upload** in Moonwalk. Opting out stops future collection from every source.

## Signing in

You sign in with Discord. The sign-in runs through our own Zitadel server. We only ask Discord for your basic profile (the `identify` scope), not your email, servers or friends.

From Discord we keep your Discord id, username, display name and avatar. They are refreshed each time you sign in. Zitadel also keeps its own login records: your sessions, with browser type and IP address, and a placeholder email address that receives nothing.

Your Discord name is shown on the site only until you pick a tag. You will be able to pick a tag, and that is what others will see. Your own avatar shows in the top bar and is loaded from Discord's servers.

You must be at least 13 to use the site.

## The ladder and Discord

The ladder is for members of our Discord server. A bot checks the server's member list every few minutes and we store the member ids. If you leave the server you can't queue.

Finished ladder sets are posted to a Discord channel, for example "A beat B 2-1".

## Connect codes and tags

We store your Slippi connect code and the Slippi user id that proves it is yours. Your opponent sees your connect code when you are matched, so you can connect. Your tag, results and rating are public.

## Replays

Your game, or Slippi's broadcast of it, sends us each ladder or bracket game as a .slp replay. We use replays to check results, settle disputes, work out stats and make clips.

**We keep replays.** They are not deleted once a set is on YouTube. They are backed up off the server. Over time they build a collection we will use to train models.

**Collection and sanitization.** Before any uploaded replay is written to disk, the server strips display names, connect codes and Slippi user ids, keeps only a coarse skill band, converts the replay to compressed `.slpz` storage, and discards the original `.slp` from memory. Only a salted key hash is kept to avoid duplicate copies. This is on by default through **Save my replays** in Settings; turning it off stops future collection from both Moonwalk uploads and ladder or bracket replays.

**Moonwalk** reads your replays in your browser to build your year in review. When uploads are on, qualifying 1v1 replays are sent as raw `.slp` files over TLS to our server, sanitized in memory before storage as described above, and added to the collection. Turning off **Save my replays** in Settings starts Moonwalk with **Analyse only, don't upload** ticked, and ticking **Analyse only, don't upload** while signed out is saved in your browser's local storage so replays stay in your browser.

## Stats, recaps, cards and clips

From replays we work out stats and win%. Win% uses a model built from Lunar Melee data. Each rated set gets a recap for each player. **Recaps are public by default.** You can turn them off in Settings. That also hides your clips and game frames from everyone except the two players.

Cards and packs show players' tags, ratings and moments from their games. Clips are short videos rendered from replays on the organisers' own computers, then stored on our server.

## Live relay and streams

During a set, its game data may be relayed live to the site so people can watch. Sets may also be streamed and uploaded as videos to YouTube.

## Aliases

You will be able to enter an event under an alias. Only you and the organisers will be able to see which account it belongs to. Its results will count for nothing public until you choose to reveal it. Replays, clips and pages for that event will have your code and name removed.

## Cookies

We use one sign-in cookie, `_oauth2_proxy`, which keeps you signed in for up to 30 days and renews while you use the site, plus the cookies Zitadel uses during sign-in. There are no ads, tracking or analytics cookies.

## Logs

Our web server and sign-in server log requests, including IP addresses. We use them to keep the site running and stop abuse. Organiser actions and account changes go in an audit log that is kept.

## Where data lives

The site runs on a rented server (a VPS) in Canada. Nightly database backups are kept for 7 nights. Replays are backed up off the server. Replays may later move to Cloudflare R2 storage.

## Deleting your data

A "delete account" button is coming. Until then, email gd@gsd.sh and we'll delete your account by hand.

Deleting your account removes your Discord details, connect code, settings and linked game keys, and purges stored collection replays that only your account uploaded. Your past results stay on the site under an anonymous tag, so brackets and ratings still add up.

Signed-in collection uploads are linked to your account so they can be deleted on request. Signed-out Moonwalk uploads carry no account link and cannot be matched back to you or deleted on request.

## Contact

Email gd@gsd.sh.

## Changes

If this page changes, we'll update it here and post in the Discord server.

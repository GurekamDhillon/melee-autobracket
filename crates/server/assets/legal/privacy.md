# Privacy

melee.rs runs a Melee ladder and brackets. It is run by GD. This page says what we keep about you, why, and how to get it removed.

## The short version on replays

**By default, your replays will help train our models.** Replays you upload and replays of your ladder games may be used to train models, after we strip connect codes and names. You will be able to opt out in Settings. Opting out will stop any future use of your replays for training.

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

**Training.** Before a replay is used for training, we remove connect codes and names and keep only a rough skill level. We will store a compressed copy for this. This will be on by default. To opt out, you will be able to turn it off in Settings.

**Moonwalk** reads your replays in your browser to build your year in review. When you use it, your replays will also be uploaded and added to the training collection (codes and names removed), unless you opt out in Settings or on the Moonwalk page.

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

Deleting your account removes your Discord details, connect code, settings and linked game keys. Your past results stay on the site under an anonymous tag, so brackets and ratings still add up.

## Contact

Email gd@gsd.sh.

## Changes

If this page changes, we'll update it here and post in the Discord server.

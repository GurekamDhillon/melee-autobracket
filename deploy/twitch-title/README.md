# twitch-title

Root-run helper on the VPS that sets the Twitch channel title from the site's
`/overlay/channel/{key}/director.json` (docs/ladder.md, "Channel overlays"). The site server holds
no Twitch secrets; this script does, and nothing else.

- Reads `/etc/autobracket/twitch/client-id`, `/etc/autobracket/twitch/refresh-token` (root, 600; a
  public client, no secret) and `/etc/autobracket/channel-overlay-key`.
- Every 15 s it polls `http://172.17.0.1:8791/...director.json`. When the title is new (a null `title` means the fixed label `melee.rs ladder`, `IDLE_TITLE` at the top of the script, so the channel never keeps a stale "A vs B") it refreshes
  the token (the refresh token rotates and is written back atomically before the access token is
  used) and PATCHes the channel (broadcaster 1618872711). The access token is cached until 5
  minutes before expiry; a 401 refreshes once and retries.
- Never logs tokens, the key or a URL holding it. Errors back off to at most 5 minutes. Exits
  non-zero only when a file is missing.
- `--dry-run`: no token refresh, no PATCH; prints the title it would set.

Install:

    install -d /opt/twitch-title && install -m 755 twitch-title.py /opt/twitch-title/
    install -m 644 twitch-title.service /etc/systemd/system/
    systemctl daemon-reload && systemctl enable --now twitch-title

Test (no network): `python3 -m unittest test_twitch_title` in this folder.

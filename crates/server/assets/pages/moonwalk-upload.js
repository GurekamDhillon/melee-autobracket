// Moonwalk's replay uploads (connected moments spec, "Upload pipeline"): the pure parts, so
// tests/moonwalk_upload.mjs runs them under Node. The page (moonwalk.js) gives them its network
// calls and its storage; nothing here touches either by itself.
//
// - `initialAnalyseOnly(account, storage)`: the "Analyse only, don't upload" box's first state.
//   A signed-in player whose "Save my replays" is off starts with it ticked (owner, Dec 12); a
//   signed-out visitor's own last choice is kept in this browser only.
// - `remember(analyseOnly, signedIn, storage)`: keeps a signed-out choice.
// - `run(games, api, analyseOnly)`: sends the eligible games the server does not have yet, by
//   their identity key, checking `analyseOnly()` before every request. It stops quietly when the
//   collection is full, the account has opted out, or the server says to slow down.
const MoonwalkUpload = (() => {
  const KEY = "moonwalk.analyseOnly";
  const BATCH = 500;

  function initialAnalyseOnly(account, storage) {
    if (account && typeof account.save_replays === "boolean") return !account.save_replays;
    try {
      return storage.getItem(KEY) === "1";
    } catch (_) {
      return false;
    }
  }

  function remember(analyseOnly, signedIn, storage) {
    if (signedIn) return;
    try {
      storage.setItem(KEY, analyseOnly ? "1" : "0");
    } catch (_) { /* storage off: the choice lasts this visit */ }
  }

  // `games`: [{key, eligible, body: () => Promise<Blob|Uint8Array>}]. `api.keys(keys)` answers
  // `{have, full, upload}` or null; `api.game(key, body)` answers the HTTP status (0: no answer).
  // Resolves `{sent, known, stopped}`; `stopped` is null when every game was offered.
  async function run(games, api, analyseOnly) {
    const out = { sent: 0, known: 0, stopped: null };
    const seen = new Set();
    const todo = games.filter((g) => g.eligible && g.key && !seen.has(g.key) && seen.add(g.key));
    for (let i = 0; i < todo.length; i += BATCH) {
      if (analyseOnly()) return { ...out, stopped: "analyse_only" };
      const batch = todo.slice(i, i + BATCH);
      const r = await api.keys(batch.map((g) => g.key));
      if (!r) return { ...out, stopped: "error" };
      if (!r.upload) return { ...out, stopped: "opted_out" };
      if (r.full) return { ...out, stopped: "full" };
      const have = new Set(r.have || []);
      out.known += batch.filter((g) => have.has(g.key)).length;
      for (const g of batch) {
        if (have.has(g.key)) continue;
        if (analyseOnly()) return { ...out, stopped: "analyse_only" };
        let status = 0;
        try {
          status = await api.game(g.key, await g.body());
        } catch (_) {
          status = 0;
        }
        if (status === 201) out.sent += 1;
        else if (status === 200) out.known += 1;
        else if (status === 503) return { ...out, stopped: "full" };
        else if (status === 403) return { ...out, stopped: "opted_out" };
        else if (status === 429) return { ...out, stopped: "rate" };
        else if (status === 0 || status >= 500) return { ...out, stopped: "error" };
        // 400 (the server's filter) or 413: that game only.
      }
    }
    return out;
  }

  return { KEY, initialAnalyseOnly, remember, run };
})();

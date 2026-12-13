// Moonwalk's replay uploads (connected moments spec, "Upload pipeline"): the pure parts, so
// tests/moonwalk_upload.mjs runs them under Node. The page (moonwalk.js) gives them its network
// calls and its storage; nothing here touches either by itself.
//
// - `initialAnalyseOnly(account, storage)`: the "Analyse only, don't upload" box's first state.
//   A signed-in player whose "Save my replays" is off starts with it ticked (owner, Dec 12); a
//   signed-out visitor's own last choice is kept in this browser only.
// - `fromAccount(res, storage)`: the same, from the account fetch's answer; a failed fetch is
//   never read as signed out.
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

  // The account fetch's answer (`res`: `{status, body}`, or null when the request failed) to
  // the box's state. Only a clean "not signed in" (401, or 404: no sign-in on this site) falls
  // back to this browser's choice; any other failure starts at "Analyse only" (review H2).
  function fromAccount(res, storage) {
    if (res && res.status === 200 && res.body && typeof res.body.save_replays === "boolean") {
      return { account: res.body, analyseOnly: !res.body.save_replays };
    }
    if (res && (res.status === 401 || res.status === 404)) {
      return { account: null, analyseOnly: initialAnalyseOnly(null, storage) };
    }
    return { account: null, analyseOnly: true };
  }

  // The box and the account fetch together (review L3): until the answer is in, the box is
  // ticked and cannot be changed, so a click can never be overwritten by a late answer.
  // `fetchAccount()` resolves to `{status, body}` or null. Resolves to the state object, whose
  // `account` the caller reads.
  async function initBox(box, storage, fetchAccount) {
    const state = { account: null };
    box.checked = true;
    box.disabled = true;
    let res = null;
    try {
      res = await fetchAccount();
    } catch (_) {
      res = null;
    }
    const d = fromAccount(res, storage);
    state.account = d.account;
    box.checked = d.analyseOnly;
    box.disabled = false;
    box.addEventListener("change", () => remember(box.checked, !!state.account, storage));
    return state;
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

  return { KEY, initialAnalyseOnly, fromAccount, initBox, remember, run };
})();

// The player X frames for a highlight (/highlights/{share_id}/embed, `twitter:player`): only the
// clip, with its poster, from the share link's addresses.
(function () {
  const share = location.pathname.split("/")[2] || "";
  if (!/^[0-9a-f]{32}$/.test(share)) return;
  const v = document.getElementById("hl-embed");
  v.poster = "/clips/" + share + ".jpg";
  v.src = "/clips/" + share + ".mp4";
})();

// Ondu website: route diagram, live exit counts, release details. No dependencies.
(() => {
  const REPO = "xtuae/ondu";
  const TAG = "macos-v0.2.5";
  const ASSET = "Ondu_0.2.5_aarch64.dmg";
  const SHA256 = "92b8994bb502bcc5683db47857b7b17087bc0033ea5336342d978f7c471fb9a6";
  const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;

  /* ---------- Route diagram ---------- */
  const route = document.querySelector("[data-route]");
  if (route) {
    const xs = [90, 295, 500, 705, 910];
    const packet = route.querySelector("[data-packet]");
    const layers = ["l3", "l2", "l1"].map((c) => packet.querySelector("." + c));
    const nodes = [...route.querySelectorAll("[data-node]")];
    const steps = [...route.querySelectorAll("[data-steps] li")];
    const playBtn = route.querySelector("[data-play]");
    let at = 0, timer = null, raf = null;

    const render = (i) => {
      at = i;
      nodes.forEach((n, k) => n.classList.toggle("active", k === i));
      steps.forEach((s, k) => s.classList.toggle("on", k === i));
      // At the Mac all three layers are on; each relay removes one.
      layers.forEach((l, k) => l.classList.toggle("gone", i > k && i < 4 ? true : i === 4));
    };

    const moveTo = (i, done) => {
      const from = xs[at], to = xs[i];
      if (reduceMotion || from === to) {
        packet.setAttribute("transform", `translate(${to} 120)`);
        render(i); done && done();
        return;
      }
      const t0 = performance.now(), dur = 900;
      cancelAnimationFrame(raf);
      const tick = (t) => {
        const p = Math.min(1, (t - t0) / dur);
        const e = p < .5 ? 2 * p * p : 1 - Math.pow(-2 * p + 2, 2) / 2;
        packet.setAttribute("transform", `translate(${from + (to - from) * e} 120)`);
        if (p < 1) raf = requestAnimationFrame(tick);
        else { render(i); done && done(); }
      };
      raf = requestAnimationFrame(tick);
    };

    const stop = () => { clearTimeout(timer); timer = null; playBtn.textContent = "Play"; };
    const next = () => moveTo(at >= 4 ? 0 : at + 1);
    const play = () => {
      if (timer) return stop();
      playBtn.textContent = "Pause";
      const loop = () => {
        moveTo(at >= 4 ? 0 : at + 1, () => { timer = setTimeout(loop, at === 4 ? 2200 : 1300); });
      };
      if (at === 4) { packet.setAttribute("transform", `translate(${xs[0]} 120)`); render(0); }
      timer = setTimeout(loop, 400);
    };

    playBtn.addEventListener("click", play);
    route.querySelector("[data-step]").addEventListener("click", () => { stop(); next(); });
    render(0);

    // Start once, when the diagram scrolls into view.
    if (!reduceMotion && "IntersectionObserver" in window) {
      const io = new IntersectionObserver((es) => {
        if (es.some((e) => e.isIntersecting)) { io.disconnect(); play(); }
      }, { threshold: 0.5 });
      io.observe(route);
    }
  }

  /* ---------- Exit countries ---------- */
  const COUNTRIES = [
    ["us", "United States"], ["nl", "Netherlands"], ["de", "Germany"], ["se", "Sweden"],
    ["at", "Austria"], ["fr", "France"], ["no", "Norway"], ["ro", "Romania"], ["ch", "Switzerland"],
    ["dk", "Denmark"], ["lu", "Luxembourg"], ["bg", "Bulgaria"], ["it", "Italy"], ["fi", "Finland"],
    ["gb", "United Kingdom"], ["sg", "Singapore"], ["ru", "Russia"], ["ae", "UAE"],
  ];
  // Snapshot from 1 Dec 2026, shown until (or unless) the live list loads.
  const SNAPSHOT = { us: 1031, nl: 625, de: 366, se: 163, at: 122, fr: 59, no: 39, ro: 28, ch: 25, dk: 17, lu: 15, bg: 13, it: 12, fi: 12, gb: 9, sg: 5, ru: 0, ae: 0 };
  const table = document.querySelector("[data-exits]");

  const draw = (counts) => {
    const max = Math.max(...COUNTRIES.map(([c]) => counts[c] || 0), 1);
    const rows = [...COUNTRIES].sort((a, b) => (counts[b[0]] || 0) - (counts[a[0]] || 0));
    table.innerHTML = rows.map(([cc, name]) => {
      const n = counts[cc] || 0;
      const st = n >= 20 ? "plenty" : n > 0 ? "few" : "none";
      const label = { plenty: "plenty", few: "few", none: "none now" }[st];
      // sqrt scale so small countries stay visible next to the US.
      const w = n ? Math.max(1.5, Math.sqrt(n / max) * 100) : 0;
      return `<div class="exit-row st-${st}">
        <span class="cc">${cc}</span><span class="name">${name}</span>
        <span class="bar" aria-hidden="true"><i data-w="${w.toFixed(1)}"></i></span>
        <span class="count">${n.toLocaleString()}<em>${label}</em></span>
      </div>`;
    }).join("");
    requestAnimationFrame(() => table.querySelectorAll(".bar i").forEach((i) => (i.style.width = i.dataset.w + "%")));
  };

  if (table) {
    draw(SNAPSHOT);
    fetch("https://onionoo.torproject.org/details?type=relay&running=true&flag=Exit&fields=country,flags")
      .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
      .then((d) => {
        const counts = {};
        for (const r of d.relays || []) {
          if ((r.flags || []).includes("Stable") && r.country) counts[r.country] = (counts[r.country] || 0) + 1;
        }
        draw(counts);
        const stamp = document.querySelector("[data-exit-stamp]");
        if (stamp) stamp.textContent = `Live: ${d.relays.length.toLocaleString()} exit relays running, counted by your browser just now.`;
        const note = document.querySelector("[data-live-note]");
        if (note) note.textContent = "counted live from the Tor Project's relay list.";
      })
      .catch(() => { /* keep the snapshot */ });
  }

  /* ---------- GitHub stars and download counts ---------- */
  // Live from GitHub's public API (60 requests/hour per visitor), cached for this tab.
  const cached = (key, url) => {
    try {
      const hit = sessionStorage.getItem(key);
      if (hit) return Promise.resolve(JSON.parse(hit));
    } catch (e) {}
    return fetch(url)
      .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
      .then((d) => {
        try { sessionStorage.setItem(key, JSON.stringify(d)); } catch (e) {}
        return d;
      });
  };
  const fmt = (n) => n.toLocaleString("en-US");

  cached("ondu-repo", `https://api.github.com/repos/${REPO}`)
    .then((r) => {
      const n = r.stargazers_count || 0;
      // Show a count only once there is one; "Star on GitHub" reads better than "0".
      if (n > 0) {
        document.querySelectorAll("[data-stars]").forEach((el) => { el.textContent = `★ ${fmt(n)}`; el.hidden = false; });
        const cta = document.querySelector("[data-star-cta]");
        if (cta) cta.textContent = `★ ${fmt(n)} stars on GitHub`;
      }
    })
    .catch(() => {});

  cached("ondu-releases", `https://api.github.com/repos/${REPO}/releases?per_page=100`)
    .then((list) => {
      let mac = 0, android = 0, updates = 0;
      for (const rel of list) {
        for (const a of rel.assets || []) {
          if (a.name.endsWith(".dmg")) mac += a.download_count;
          else if (a.name.endsWith(".apk")) android += a.download_count;
          else if (a.name.endsWith(".app.tar.gz")) updates += a.download_count;
        }
      }
      const total = mac + android;
      const el = document.querySelector("[data-dl-count]");
      if (!el || total === 0) return;
      el.innerHTML = `<b>${fmt(total)}</b> downloads <span>· ${fmt(mac)} Mac · ${fmt(android)} Android${updates ? ` · ${fmt(updates)} automatic updates` : ""}</span>`;
      el.hidden = false;
    })
    .catch(() => {});

  /* ---------- Release details ---------- */
  const shaEl = document.querySelector("[data-sha]");
  if (shaEl) shaEl.textContent = SHA256;
  const dl = `https://github.com/${REPO}/releases/download/${TAG}/${ASSET}`;
  document.querySelectorAll("[data-dl]").forEach((a) => (a.href = dl));
  fetch(`https://api.github.com/repos/${REPO}/releases/tags/${TAG}`)
    .then((r) => (r.ok ? r.json() : Promise.reject()))
    .then((rel) => {
      const a = (rel.assets || []).find((x) => x.name === ASSET);
      if (!a) return;
      const sizeEl = document.querySelector("[data-size]");
      if (sizeEl) sizeEl.textContent = Math.round(a.size / 1e6) + " MB";
      if (a.digest && a.digest.startsWith("sha256:") && shaEl) shaEl.textContent = a.digest.slice(7);
    })
    .catch(() => {});
})();

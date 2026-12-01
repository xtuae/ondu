<script lang="ts">
  import { onMount } from "svelte";
  import { api, EXIT_GROUPS, ROUTES, formatBytes, type Region, type Settings, type Stats, type Status, type UpdateInfo, type IpInfo } from "./lib/api";

  let status = $state<Status>({ state: "disconnected" });
  let stats = $state<Stats>({ bytesUp: 0, bytesDown: 0, activeConnections: 0, totalConnections: 0 });
  let settings = $state<Settings | null>(null);
  let fullTunnel = $state(false);
  let systemProxyActive = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let showSettings = $state(false);
  let bridgeText = $state("");
  let toast = $state<string | null>(null);
  let regions = $state<Record<string, Region>>({});
  let loadingRegions = $state(false);
  let version = $state("");
  let update = $state<UpdateInfo | null>(null);
  let updating = $state<number | null>(null);
  let checking = $state(false);
  let checked = $state(false);
  let ipInfo = $state<IpInfo | null>(null);
  let ipLoading = $state(false);
  let ipError = $state<string | null>(null);
  let relayText = $state("");
  let relayStatus = $state<{ ok: boolean; text: string } | null>(null);
  let relayTesting = $state(false);
  let defaultRelay = $state("");
  const activeRelay = $derived(relayText.trim() || defaultRelay);

  const isDesktop = $derived(!fullTunnel);
  const connected = $derived(status.state === "connected");
  const connecting = $derived(status.state === "connecting");
  const needsBridges = $derived(
    settings != null && ["webTunnel", "obfs4", "custom"].includes(settings.route.route) && bridgeText.trim() === "",
  );

  const label = $derived.by(() => {
    switch (status.state) {
      case "connected": return "Protected";
      case "connecting": return `Connecting… ${Math.round(status.progress * 100)}%`;
      case "error": return "Connection failed";
      default: return "Not protected";
    }
  });

  const detail = $derived.by(() => {
    switch (status.state) {
      case "connected":
        return status.tun
          ? "All device traffic is routed through Tor."
          : `Proxy on ${status.proxyAddr}${systemProxyActive ? " · system proxy on" : ""}`;
      case "connecting": return status.message;
      case "error": return status.message;
      default: return "Tap to connect to the Tor network for free.";
    }
  });

  onMount(() => {
    let unlisten: (() => void) | null = null;
    let unrevoke: { unregister: () => Promise<void> } | null = null;
    let timer: ReturnType<typeof setInterval>;

    (async () => {
      const snap = await api.snapshot();
      status = snap.status;
      stats = snap.stats;
      settings = snap.settings;
      fullTunnel = snap.fullTunnel;
      systemProxyActive = snap.systemProxyActive;
      version = snap.version;
      update = snap.update;
      bridgeText = snap.settings.route.bridgeLines.join("\n");
      relayText = snap.settings.callRelay ?? "";
      defaultRelay = snap.defaultCallRelay;
      unlisten = await api.onStatus((s) => (status = s));
      // Menu bar → app.
      await api.on("open-settings", () => (showSettings = true));
      await api.on("open-update", () => (showSettings = false));
      await api.on<UpdateInfo>("update-available", (u) => (update = u));
      await api.on<number>("update-progress", (p) => (updating = p));
      await api.on<string>("update-error", (e) => {
        updating = null;
        flash(`Update failed: ${e}`);
      });
      await api.on("settings-changed", async () => (settings = (await api.snapshot()).settings));
      unrevoke = await api.onVpnRevoked(() => api.disconnect());
    })();

    timer = setInterval(async () => {
      if (status.state === "connected") {
        const snap = await api.snapshot();
        stats = snap.stats;
        systemProxyActive = snap.systemProxyActive;
      } else if (systemProxyActive) {
        systemProxyActive = false;
      }
    }, 1000);

    return () => {
      unlisten?.();
      unrevoke?.unregister();
      clearInterval(timer);
    };
  });

  async function toggle() {
    if (busy && !connecting) return;
    error = null;
    try {
      if (connected || connecting) {
        await api.disconnect();
        systemProxyActive = false;
      } else {
        busy = true;
        await persist();
        const warning = await api.connect();
        if (warning) flash(warning);
      }
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
      systemProxyActive = (await api.snapshot().catch(() => null))?.systemProxyActive ?? false;
    }
  }

  async function persist() {
    if (!settings) return;
    const port = Number(settings.proxyPort);
    if (!Number.isInteger(port) || port < 1024 || port > 65535) {
      settings.proxyPort = 9150;
      flash("Proxy port must be 1024–65535; reset to 9150");
    }
    settings.route.bridgeLines = bridgeText.split("\n").map((l) => l.trim()).filter(Boolean);
    await api.saveSettings($state.snapshot(settings));
  }

  async function pickRoute(id: Settings["route"]["route"]) {
    if (!settings || connected || connecting) return;
    settings.route.route = id;
    await persist();
  }

  async function pickExit(code: string | null) {
    if (!settings || connected || connecting) return;
    settings.exitCountry = code;
    await persist();
  }

  async function checkRegions() {
    loadingRegions = true;
    try {
      const list = await api.regions();
      regions = Object.fromEntries(list.map((r) => [r.code, r]));
    } catch (e) {
      error = String(e);
    } finally {
      loadingRegions = false;
    }
  }

  async function saveRelay() {
    if (!settings) return;
    const v = relayText.trim();
    settings.callRelay = v === "" ? null : v;
    relayStatus = null;
    await persist();
    if (connected) relayStatus = { ok: true, text: "Saved. Reconnect to start using it." };
  }

  async function testRelay() {
    relayTesting = true;
    relayStatus = null;
    try {
      const ms = await api.testRelay(activeRelay);
      relayStatus = { ok: true, text: `Reachable through Tor (${ms} ms)` };
    } catch (e) {
      relayStatus = { ok: false, text: String(e) };
    } finally {
      relayTesting = false;
    }
  }

  async function checkIp() {
    ipLoading = true;
    ipError = null;
    try {
      ipInfo = await api.myIp();
    } catch (e) {
      ipError = String(e);
    } finally {
      ipLoading = false;
    }
  }

  // Look up the IP websites see whenever we become connected; forget it when we disconnect.
  let lastState = "";
  $effect(() => {
    const st = status.state;
    if (st === lastState) return;
    lastState = st;
    if (st === "connected") setTimeout(checkIp, 800);
    else if (st !== "connecting") ipInfo = null;
  });

  async function newIdentity() {
    try {
      await api.newIdentity();
      flash("New Tor circuit: new connections use a new exit IP");
      setTimeout(checkIp, 500);
    } catch (e) {
      error = String(e);
    }
  }

  async function setFlag(key: "notifications" | "launchAtLogin" | "connectOnLaunch" | "showInDock" | "autoUpdate" | "systemProxy" | "calls", value: boolean) {
    if (!settings) return;
    const before = settings[key];
    settings[key] = value;
    try {
      await persist();
    } catch (e) {
      settings[key] = before;
      flash(String(e));
    }
  }

  async function checkNow() {
    checking = true;
    try {
      update = await api.checkUpdate();
      checked = true;
    } catch (e) {
      flash(`Couldn't check for updates: ${e}`);
    } finally {
      checking = false;
    }
  }

  async function installNow() {
    updating = 0;
    try {
      await api.installUpdate(); // restarts the app on success
    } catch (e) {
      updating = null;
      flash(`Update failed: ${e}`);
    }
  }

  function flash(msg: string) {
    toast = msg;
    setTimeout(() => (toast = null), 2500);
  }
</script>

<main class:on={connected} class:busy={connecting}>
  <header>
    <div class="brand">
      <svg viewBox="0 0 32 32" aria-hidden="true"><path d="M16 2 4 7v8c0 7.5 5.1 13.4 12 15 6.9-1.6 12-7.5 12-15V7L16 2Z" /><circle cx="16" cy="15" r="5" /></svg>
      <span>Ondu</span>
    </div>
    <button class="icon" onclick={() => (showSettings = !showSettings)} aria-label={showSettings ? "Back" : "Settings"} aria-expanded={showSettings}>
      {#if showSettings}<svg viewBox="0 0 24 24"><path d="M15.4 5.4 14 4l-8 8 8 8 1.4-1.4L8.8 12l6.6-6.6Z" /></svg>{:else}<svg viewBox="0 0 24 24"><path d="M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7Zm7.4-2.5a7.6 7.6 0 0 0 0-2l2-1.6-2-3.4-2.4 1a7.4 7.4 0 0 0-1.7-1L15 3.5h-4l-.3 2.5a7.4 7.4 0 0 0-1.7 1l-2.4-1-2 3.4L6.6 11a7.6 7.6 0 0 0 0 2l-2 1.6 2 3.4 2.4-1c.5.4 1.1.7 1.7 1l.3 2.5h4l.3-2.5c.6-.3 1.2-.6 1.7-1l2.4 1 2-3.4-2-1.6Z" /></svg>{/if}
    </button>
  </header>

  {#if update}
    <section class="update" aria-live="polite">
      <div>
        <strong>Ondu {update.version} is available</strong>
        <span>{updating !== null ? `Downloading… ${Math.round(updating * 100)}%` : update.url ? `You have ${version}. Download and install the new APK.` : `You have ${version}. Installing restarts Ondu.`}</span>
      </div>
      {#if update.url}
        <button onclick={() => api.openLink(update!.url!)}>Download</button>
      {:else}
        <button onclick={installNow} disabled={updating !== null}>{updating !== null ? "Installing…" : "Install"}</button>
      {/if}
    </section>
  {/if}

  {#if !showSettings}
  <section class="hero">
    <button
      class="power"
      onclick={toggle}
      disabled={needsBridges && !connected}
      aria-label={connected || connecting ? "Disconnect" : "Connect"}
      style="--p: {status.state === 'connecting' ? status.progress : connected ? 1 : 0}"
    >
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v9M6.3 6.3a8 8 0 1 0 11.4 0" /></svg>
    </button>
    <h1>{label}</h1>
    <p class="detail">{detail}</p>
    {#if error && !(status.state === "error" && status.message === error)}<p class="error" role="alert">{error}</p>{/if}
    {#if needsBridges && !connected}<p class="hint">This route needs bridge lines. Add them in Settings.</p>{/if}
  </section>

  {#if connected || ipInfo || ipLoading}
    <section class="ip" class:exposed={ipInfo && !ipInfo.isTor} aria-live="polite">
      <div>
        <span class="ip-label">{connected ? "Websites see" : "Your IP (not protected)"}</span>
        {#if ipInfo}
          <strong>{ipInfo.ip}</strong>
          <span class="ip-sub">{ipInfo.isTor ? `${ipInfo.country ?? "Unknown country"} · Tor exit` : "Visible to every site you visit"}</span>
        {:else if ipError}
          <span class="ip-sub">{ipError}</span>
        {:else}
          <strong class="ip-wait">Checking…</strong>
        {/if}
      </div>
      <button class="icon" onclick={checkIp} disabled={ipLoading} aria-label="Check my IP again">
        <svg viewBox="0 0 24 24"><path d="M17.7 6.3A8 8 0 1 0 20 12h-2a6 6 0 1 1-1.8-4.2L13 11h7V4l-2.3 2.3Z" /></svg>
      </button>
    </section>
  {:else if !connecting}
    <button class="link ip-ask" onclick={checkIp}>What's my IP?</button>
  {/if}

  {#if connected}
    <section class="stats">
      <div><span>↑ Up</span><strong>{formatBytes(stats.bytesUp)}</strong></div>
      <div><span>↓ Down</span><strong>{formatBytes(stats.bytesDown)}</strong></div>
      <div><span>Streams</span><strong>{stats.activeConnections}</strong></div>
    </section>
    <button class="secondary" onclick={newIdentity}>New identity</button>
  {/if}

  {#if settings}
    <section class="exits" aria-label="Exit location">
      <h2>Exit location</h2>
      {#each EXIT_GROUPS as g (g.region)}
      {#if g.region}<h3 class="region">{g.region}</h3>{/if}
      <div class="chips">
        {#each g.exits as x (x.code ?? "any")}
          {@const r = x.code ? regions[x.code] : undefined}
          <button
            class="chip"
            class:selected={settings.exitCountry === x.code}
            class:warn={r && (r.rating === "unavailable" || r.rating === "limited")}
            disabled={connected || connecting || (r?.rating === "unavailable" && settings.exitCountry !== x.code)}
            onclick={() => pickExit(x.code)}
            aria-pressed={settings.exitCountry === x.code}
            title={r?.rating === "unavailable" ? `No Tor exits in ${x.name} right now` : r ? `${r.exits} exits, ${r.stableExits} stable, ${r.exitShare.toFixed(2)}% of capacity: ${r.rating}` : x.name}
          >
            <span aria-hidden="true">{x.flag}</span> {x.name}
            {#if r}<small>{r.stableExits}</small>{/if}
          </button>
        {/each}
      </div>
      {/each}
      {#if connected}
        <button class="link" onclick={checkRegions} disabled={loadingRegions}>
          {loadingRegions ? "Checking live Tor data…" : "Check live availability"}
        </button>
      {:else}
        <p class="note">Few exits = slower and less reliable. Change location while disconnected.</p>
      {/if}
    </section>

    <section class="routes" aria-label="Route into Tor">
      <h2>Route</h2>
      {#each ROUTES as r (r.id)}
        <button
          class="route"
          class:selected={settings.route.route === r.id}
          disabled={connected || connecting}
          onclick={() => pickRoute(r.id)}
          aria-pressed={settings.route.route === r.id}
        >
          <strong>{r.name}</strong>
          <span>{r.blurb}</span>
        </button>
      {/each}
    </section>
  {/if}

  {:else if settings}
    <section class="settings-screen" aria-label="Settings">
      <h2 class="screen-title">Settings</h2>

      {#if isDesktop}
        <div class="group">
          <h3>General</h3>
          <label class="row"><span>Open at login<small>Starts quietly in the menu bar</small></span>
            <input type="checkbox" checked={settings.launchAtLogin} onchange={(e) => setFlag("launchAtLogin", e.currentTarget.checked)} /></label>
          <label class="row"><span>Connect when Ondu opens</span>
            <input type="checkbox" checked={settings.connectOnLaunch} onchange={(e) => setFlag("connectOnLaunch", e.currentTarget.checked)} /></label>
          <label class="row"><span>Show in Dock<small>Off: Ondu lives only in the menu bar</small></span>
            <input type="checkbox" checked={settings.showInDock} onchange={(e) => setFlag("showInDock", e.currentTarget.checked)} /></label>
          <label class="row"><span>Notifications<small>Connected, failed, update ready</small></span>
            <input type="checkbox" checked={settings.notifications} onchange={(e) => setFlag("notifications", e.currentTarget.checked)} /></label>
        </div>
      {:else}
        <div class="group">
          <h3>General</h3>
          <label class="row"><span>Connect when Ondu opens</span>
            <input type="checkbox" checked={settings.connectOnLaunch} onchange={(e) => setFlag("connectOnLaunch", e.currentTarget.checked)} /></label>
          <label class="row"><span>Notifications</span>
            <input type="checkbox" checked={settings.notifications} onchange={(e) => setFlag("notifications", e.currentTarget.checked)} /></label>
        </div>
      {/if}

      {#if !isDesktop}
        <div class="group">
          <h3>Calls</h3>
          <label class="row"><span>Make calls through Ondu<small>WhatsApp, Telegram and other voice and video calls</small></span>
            <input type="checkbox" checked={settings.calls} onchange={(e) => setFlag("calls", e.currentTarget.checked)} /></label>
          <p class="group-text">Calls need UDP, which Tor can't carry, so Ondu sends them through Tor to a call relay. Your network only sees Tor, so calls work even where they're blocked. The relay never sees who's calling. Expect a short delay.</p>
          {#if settings.calls}
            <div class="row-plain">
              <span class:relay-ok={relayStatus?.ok} class:relay-bad={relayStatus && !relayStatus.ok}>
                {relayTesting ? "Testing through Tor…" : relayStatus?.text ?? (relayText.trim() ? "Using your relay" : "Using Ondu's relay")}
              </span>
              <button class="link" onclick={testRelay} disabled={relayTesting}>Test</button>
            </div>
            <label>
              <span>Your own relay <small>Optional, as IP:port. Leave empty to use Ondu's.</small></span>
              <input id="call-relay" type="text" inputmode="url" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder={defaultRelay} bind:value={relayText} onchange={saveRelay} />
            </label>
          {/if}
        </div>
      {/if}

      <div class="group">
        <h3>Connection</h3>
        {#if isDesktop}
          <label class="row"><span>Set system proxy while connected<small>Browsers and most apps follow it</small></span>
            <input type="checkbox" checked={settings.systemProxy} onchange={(e) => setFlag("systemProxy", e.currentTarget.checked)} /></label>
        {/if}
        <label class="row"><span>Local proxy port<small>SOCKS5 and HTTP on 127.0.0.1</small></span>
          <input type="number" min="1024" max="65535" bind:value={settings.proxyPort} onchange={persist} /></label>
        <label>
          <span>Bridge lines <small>For WebTunnel, obfs4 or Custom. One per line, free from bridges.torproject.org or Telegram @GetBridgesBot</small></span>
          <textarea rows="4" bind:value={bridgeText} onchange={persist} placeholder="webtunnel [2001:db8::1]:443 FINGERPRINT url=https://example.com/path"></textarea>
        </label>
        <p class="note">Connection changes apply the next time you connect.</p>
      </div>

      {#if isDesktop}
        <div class="group">
          <h3>Updates</h3>
          <label class="row"><span>Install updates automatically<small>Signed by Ondu and checked before installing</small></span>
            <input type="checkbox" checked={settings.autoUpdate} onchange={(e) => setFlag("autoUpdate", e.currentTarget.checked)} /></label>
        </div>
      {/if}

      <div class="group about">
        <h3>About</h3>
        <div class="about-head">
          <svg viewBox="0 0 32 32" aria-hidden="true"><path d="M16 2 4 7v8c0 7.5 5.1 13.4 12 15 6.9-1.6 12-7.5 12-15V7L16 2Z" /><circle cx="16" cy="15" r="5" /></svg>
          <div>
            <strong>Ondu</strong>
            <span>Version {version}</span>
          </div>
        </div>
        <div class="row-plain">
          <span>
            {#if checking}Checking for updates…
            {:else if update}Ondu {update.version} is available
            {:else if checked}You're on the latest version
            {:else}Free VPN built on Tor{/if}
          </span>
          {#if update}
            {#if update.url}
              <button class="link" onclick={() => api.openLink(update!.url!)}>Download</button>
            {:else}
              <button class="link" onclick={installNow} disabled={updating !== null}>{updating !== null ? "Installing…" : "Install"}</button>
            {/if}
          {:else}
            <button class="link" onclick={checkNow} disabled={checking}>Check for updates</button>
          {/if}
        </div>
        <div class="about-links">
          <button class="link" onclick={() => api.openLink("https://xtuae.github.io/ondu/")}>Website</button>
          <button class="link" onclick={() => api.openLink("https://github.com/xtuae/ondu")}>Source code</button>
          <button class="link" onclick={() => api.openLink("https://github.com/xtuae/ondu/releases")}>Release notes</button>
          <button class="link" onclick={() => api.openLink("https://github.com/xtuae/ondu/issues")}>Report a problem</button>
        </div>
        <p class="note">Free software under GPL-3.0. Built with Arti, the Tor Project's Rust Tor client. Ondu isn't affiliated with the Tor Project.</p>
      </div>

      <button class="secondary" onclick={() => (showSettings = false)}>Done</button>
    </section>
  {/if}

  {#if toast}<div class="toast" role="status">{toast}</div>{/if}

  <footer>Powered by Tor via Arti · No accounts · No logs</footer>
</main>

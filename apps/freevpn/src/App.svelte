<script lang="ts">
  import { onMount } from "svelte";
  import { api, EXITS, ROUTES, formatBytes, type Region, type Settings, type Stats, type Status } from "./lib/api";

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
      bridgeText = snap.settings.route.bridgeLines.join("\n");
      unlisten = await api.onStatus((s) => (status = s));
      unrevoke = await api.onVpnRevoked(() => api.disconnect());
    })();

    timer = setInterval(async () => {
      if (status.state === "connected") stats = (await api.snapshot()).stats;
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

  async function newIdentity() {
    try {
      await api.newIdentity();
      flash("New Tor circuit: new connections use a new exit IP");
    } catch (e) {
      error = String(e);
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
    <button class="icon" onclick={() => (showSettings = !showSettings)} aria-label="Settings" aria-expanded={showSettings}>
      <svg viewBox="0 0 24 24"><path d="M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7Zm7.4-2.5a7.6 7.6 0 0 0 0-2l2-1.6-2-3.4-2.4 1a7.4 7.4 0 0 0-1.7-1L15 3.5h-4l-.3 2.5a7.4 7.4 0 0 0-1.7 1l-2.4-1-2 3.4L6.6 11a7.6 7.6 0 0 0 0 2l-2 1.6 2 3.4 2.4-1c.5.4 1.1.7 1.7 1l.3 2.5h4l.3-2.5c.6-.3 1.2-.6 1.7-1l2.4 1 2-3.4-2-1.6Z" /></svg>
    </button>
  </header>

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
      <div class="chips">
        {#each EXITS as x (x.code ?? "any")}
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

  {#if showSettings && settings}
    <section class="settings">
      <h2>Settings</h2>
      <label>
        Bridge lines <small>(one per line; free from bridges.torproject.org or Telegram @GetBridgesBot)</small>
        <textarea rows="4" bind:value={bridgeText} onchange={persist} placeholder="webtunnel [2001:db8::1]:443 FINGERPRINT url=https://example.com/path"></textarea>
      </label>
      {#if isDesktop}
        <label class="row">
          <input type="checkbox" bind:checked={settings.systemProxy} onchange={persist} />
          Set system proxy while connected
        </label>
      {/if}
      <label class="row">
        Local proxy port
        <input type="number" min="1024" max="65535" bind:value={settings.proxyPort} onchange={persist} />
      </label>
      <p class="note">
        Changes apply on the next connect. Snowflake, WebTunnel and obfs4 use the bundled <code>lyrebird</code> transport.
        {#if isDesktop}Apps that don't honour the system proxy can use SOCKS5 or HTTP at 127.0.0.1:{settings.proxyPort}.{/if}
      </p>
    </section>
  {/if}

  {#if toast}<div class="toast" role="status">{toast}</div>{/if}

  <footer>Powered by Tor via Arti · No accounts · No logs</footer>
</main>

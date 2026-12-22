<script lang="ts">
  import { get } from '../lib/api';
  import { route, navigate, link } from '../lib/router.svelte';
  import { km, pace, duration, num, plural } from '../lib/format';
  import { groups, icons, label } from '../lib/activity';
  import type { ActivityList } from '../lib/types';

  // filtr žije v adrese, ať jde stránku sdílet a tlačítko Zpět funguje
  const params = $derived(new URLSearchParams(route.search));
  const typ = $derived(params.get('typ') ?? '');
  const strana = $derived(Number(params.get('strana') ?? '1') || 1);
  let q = $state(new URLSearchParams(location.search).get('q') ?? '');

  let data = $state<ActivityList | null>(null);
  let error = $state('');

  $effect(() => {
    const s = route.search;
    let stale = false;
    get<ActivityList>('/api/v1/aktivity' + s)
      .then((d) => !stale && ((data = d), (error = '')))
      .catch((e) => !stale && (error = String(e.message ?? e)));
    return () => (stale = true);
  });

  function set(changes: Record<string, string>) {
    const p = new URLSearchParams(route.search);
    for (const [k, v] of Object.entries(changes)) {
      if (v) p.set(k, v);
      else p.delete(k);
    }
    if (!('strana' in changes)) p.delete('strana');
    const s = p.toString();
    navigate('/aktivity' + (s ? '?' + s : ''), { replace: !('strana' in changes), scroll: 'strana' in changes });
  }

  let timer: ReturnType<typeof setTimeout>;
  function search() {
    clearTimeout(timer);
    timer = setTimeout(() => set({ q: q.trim() }), 250);
  }

  function dateLabel(start: string) {
    const d = new Date(start.replace(' ', 'T'));
    return d.toLocaleDateString('cs-CZ', { weekday: 'short', day: 'numeric', month: 'numeric', year: 'numeric' });
  }
  const time = (start: string) => start.slice(11, 16);
  // u běhu tempo, jinde rychlost
  function speed(group: string, v: number | null) {
    if (v == null) return '–';
    return group === 'beh' || group === 'chuze' ? pace(v) + ' /km' : num(v * 3.6, 1) + ' km/h';
  }
</script>

<header class="head">
  <div>
    <h1>Aktivity</h1>
    {#if data}
      <p class="muted">
        {data.totals.count}
        {plural(data.totals.count, ['aktivita', 'aktivity', 'aktivit'])} · {km(data.totals.distance_m, 0)} km · {duration(data.totals.duration_s)}
        {#if data.totals.elevation_m > 0}· ↑ {num(data.totals.elevation_m)} m{/if}
      </p>
    {/if}
  </div>
  <div class="tools">
    <input class="search" type="search" placeholder="Hledat podle názvu" aria-label="Hledat podle názvu" bind:value={q} oninput={search} />
    {#if data?.can_write}<a class="btn" href="/app/aktivity/nova" onclick={link}>+ Zapsat aktivitu</a>{/if}
  </div>
</header>

<div class="chips" role="group" aria-label="Typ aktivity">
  <button class={['chip', { on: !typ }]} onclick={() => set({ typ: '' })}>Vše</button>
  {#each groups.filter((g) => !data || data.groups.includes(g.id)) as g (g.id)}
    <button class={['chip', { on: typ === g.id }]} aria-pressed={typ === g.id} onclick={() => set({ typ: g.id })}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d={icons[g.id]} /></svg>{g.label}
    </button>
  {/each}
</div>

{#if error}
  <div class="card err">Aktivity se nepodařilo načíst: {error}</div>
{:else if !data}
  <div class="card list" aria-busy="true">
    {#each Array(8) as _, i (i)}<div class="row sk"></div>{/each}
  </div>
{:else if data.items.length === 0}
  <div class="card empty">
    <p>Nic tu není.</p>
    <p class="muted">{typ || params.get('q') ? 'Zkus jiný filtr.' : 'Aktivity se objeví po synchronizaci s Garminem.'}</p>
  </div>
{:else}
  <div class="card list">
    {#each data.items as a (a.id)}
      <a class="row" href="/app/aktivity/{encodeURIComponent(a.id)}" onclick={link}>
        <span class={['ico', a.group]}><svg viewBox="0 0 24 24" aria-hidden="true"><path d={icons[a.group]} /></svg></span>
        <span class="main">
          <strong>{a.name || label(a.type)}</strong>
          <span class="muted">{dateLabel(a.start)} · {time(a.start)} · {label(a.type)}</span>
        </span>
        <span class="stat big">{a.distance_m ? km(a.distance_m, 2) : '–'}<small>km</small></span>
        <span class="stat">{duration(a.duration_s)}</span>
        <span class="stat">{speed(a.group, a.avg_speed)}</span>
        <span class="stat hr">{a.avg_hr ? num(a.avg_hr) + ' tep' : ''}</span>
      </a>
    {/each}
  </div>
  {#if data.pages > 1}
    <nav class="pager" aria-label="Stránky">
      <button class="btn" disabled={strana <= 1} onclick={() => set({ strana: String(strana - 1) })}>← Novější</button>
      <span class="muted">{data.page} / {data.pages}</span>
      <button class="btn" disabled={data.page >= data.pages} onclick={() => set({ strana: String(data!.page + 1) })}>Starší →</button>
    </nav>
  {/if}
{/if}

<style>
  .tools {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .head {
    display: flex;
    justify-content: space-between;
    align-items: end;
    gap: 16px;
    flex-wrap: wrap;
    margin-bottom: 16px;
  }
  h1 {
    margin: 0 0 4px;
  }
  .head p {
    margin: 0;
  }
  .search {
    font: inherit;
    padding: 9px 14px;
    border: 1px solid var(--line);
    border-radius: 999px;
    background: var(--surface);
    color: var(--text);
    min-width: 240px;
  }
  .chips {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    margin-bottom: 16px;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font: inherit;
    font-size: 0.875rem;
    padding: 6px 12px;
    border-radius: 999px;
    border: 1px solid var(--line);
    background: var(--surface);
    color: var(--text-2);
    cursor: pointer;
  }
  .chip.on {
    background: var(--text);
    border-color: var(--text);
    color: var(--surface);
  }
  .chip svg,
  .ico svg {
    width: 16px;
    height: 16px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .list {
    padding: 4px 0;
  }
  .row {
    display: grid;
    grid-template-columns: 40px minmax(0, 1fr) 90px 80px 100px 70px;
    gap: 14px;
    align-items: center;
    padding: 12px 20px;
    color: inherit;
    text-decoration: none;
    border-top: 1px solid var(--line-soft);
  }
  .row:first-child {
    border-top: 0;
  }
  a.row:hover {
    background: var(--surface-2);
  }
  .row.sk {
    height: 64px;
    background: linear-gradient(90deg, var(--line-soft), var(--surface-2), var(--line-soft));
    background-size: 200% 100%;
    animation: sk 1.2s infinite;
    margin: 4px 20px;
    border-radius: var(--radius-sm);
    border: 0;
  }
  @keyframes sk {
    to {
      background-position: -200% 0;
    }
  }
  .ico {
    width: 40px;
    height: 40px;
    border-radius: 12px;
    display: grid;
    place-items: center;
    background: var(--line-soft);
    color: var(--text-2);
  }
  .ico.beh {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .ico.kolo,
  .ico.plavani {
    background: var(--info-soft);
    color: var(--info);
  }
  .ico svg {
    width: 20px;
    height: 20px;
  }
  .main {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .main strong,
  .main span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .main span {
    font-size: 0.8125rem;
  }
  .stat {
    font-family: var(--font-num);
    font-variant-numeric: tabular-nums;
    text-align: right;
    color: var(--text-2);
  }
  .stat.big {
    font-size: 1.125rem;
    font-weight: 600;
    color: var(--text);
  }
  .stat small {
    font-size: 0.75rem;
    margin-left: 3px;
    color: var(--muted);
    font-family: var(--font);
  }
  .pager {
    display: flex;
    justify-content: center;
    align-items: center;
    gap: 16px;
    margin-top: 16px;
  }
  .empty {
    text-align: center;
    padding: 40px;
  }
  .empty p {
    margin: 4px 0;
  }
  .err {
    color: var(--bad);
  }
  @media (max-width: 760px) {
    .row {
      grid-template-columns: 40px minmax(0, 1fr) auto;
      gap: 4px 12px;
      padding: 12px 16px;
    }
    .row .stat:not(.big) {
      display: none;
    }
    .search {
      min-width: 0;
      width: 100%;
    }
  }
</style>

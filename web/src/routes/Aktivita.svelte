<script lang="ts">
  import { get, del, ApiError } from '../lib/api';
  import { link, navigate } from '../lib/router.svelte';
  import { km, pace, duration, num, clock } from '../lib/format';
  import { icons, label } from '../lib/activity';
  import type { ActivityDetail } from '../lib/types';
  import RouteMap from '../components/RouteMap.svelte';
  import StreamCharts from '../components/StreamCharts.svelte';

  let { params }: { params: { id: string } } = $props();

  let d = $state<ActivityDetail | null>(null);
  let error = $state('');
  let missing = $state(false);
  let hover = $state<number | null>(null);

  $effect(() => {
    const id = params.id;
    get<ActivityDetail>('/api/v1/aktivity/' + encodeURIComponent(id))
      .then((r) => {
        d = r;
        document.title = `${r.activity.name || label(r.activity.type)} · runlab`;
      })
      .catch((e) => (e instanceof ApiError && e.status === 404 ? (missing = true) : (error = String(e.message ?? e))));
    return () => (document.title = 'runlab');
  });

  const a = $derived(d?.activity);
  let delError = $state('');
  async function remove() {
    if (!a || !confirm('Smazat tuto ručně zapsanou aktivitu?')) return;
    try {
      await del('/api/v1/aktivity/' + encodeURIComponent(String(a.id)));
      navigate('/aktivity');
    } catch (e) {
      delError = (e as Error).message;
    }
  }
  const n = (k: string) => (a && typeof a[k] === 'number' ? (a[k] as number) : null);
  const run = $derived(a?.group === 'beh' || a?.group === 'chuze');
  const speed = (v: number | null) => (v == null ? '–' : run ? pace(v) : num(v * 3.6, 1));
  const speedUnit = $derived(run ? '/km' : 'km/h');

  const stats = $derived(
    a
      ? [
          { l: 'Vzdálenost', v: km(n('distance_m'), 2), u: 'km', show: n('distance_m') != null },
          { l: 'Čas', v: duration(n('duration_s')), u: '', show: true },
          { l: run ? 'Tempo' : 'Rychlost', v: speed(n('avg_speed')), u: speedUnit, show: n('avg_speed') != null },
          { l: 'Tep', v: num(n('avg_hr')), u: n('max_hr') ? `max ${num(n('max_hr'))}` : '', show: n('avg_hr') != null },
          { l: 'Převýšení', v: num(n('elevation_m')), u: 'm', show: n('elevation_m') != null },
          { l: 'Energie', v: num(n('kcal')), u: 'kcal', show: n('kcal') != null },
          { l: 'Aerobní efekt', v: num(n('aerobic_te'), 1), u: '', show: n('aerobic_te') != null },
        ].filter((s) => s.show)
      : [],
  );

  const map = $derived(d?.modules['activity-map']);
  const hasRoute = $derived(!!(map && d?.streams && d.streams.lat.some((v) => v != null)));
  const hasStreams = $derived(!!d?.streams && d.streams.t.length > 1);

  const zoneTotal = $derived(d?.zones ? Math.max(1, d.zones.seconds.reduce((x, y) => x + y, 0)) : 1);
  const zoneColors = ['#94a3b8', '#38bdf8', '#22c55e', '#f59e0b', '#ef4444'];

  // kola: tempo jako pruh (rychlejší = delší) vůči nejpomalejšímu kolu
  const lapSpeeds = $derived((d?.laps ?? []).map((l) => l.avg_speed ?? 0));
  const lapMax = $derived(Math.max(0.1, ...lapSpeeds));
  const lapMin = $derived(Math.min(...lapSpeeds.filter((v) => v > 0), lapMax));
  const lapW = (v: number | null) => (v ? 30 + ((v - lapMin) / Math.max(0.01, lapMax - lapMin)) * 70 : 0);

  function dateLong(start: string) {
    const dt = new Date(start.replace(' ', 'T'));
    return dt.toLocaleDateString('cs-CZ', { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' }) + ' · ' + start.slice(11, 16);
  }
</script>

<a class="back" href="/app/aktivity" onclick={link}>← Aktivity</a>

{#if missing}
  <div class="card empty"><p>Aktivita neexistuje.</p><p class="muted">Možná byla sloučena s jiným záznamem téže aktivity.</p></div>
{:else if error}
  <div class="card err">Aktivitu se nepodařilo načíst: {error}</div>
{:else if !d || !a}
  <div class="sk title"></div>
  <div class="sk block"></div>
{:else}
  <header class="head">
    <span class={['ico', a.group]}><svg viewBox="0 0 24 24" aria-hidden="true"><path d={icons[a.group]} /></svg></span>
    <div>
      <h1>{a.name || label(a.type)}</h1>
      <p class="muted">{dateLong(a.start)} · {label(a.type)}{a.source ? ` · ${a.source}` : ''}</p>
    </div>
  </header>

  {#if d.plan}
    <div class="plan"><span class="label">Podle plánu</span>{d.plan}</div>
  {/if}

  <section class="stats card">
    {#each stats as s (s.l)}
      <div class="stat">
        <span class="label">{s.l}</span>
        <span class="v">{s.v}<small>{s.u}</small></span>
      </div>
    {/each}
  </section>

  {#if hasRoute || hasStreams}
    <section class={['main', { solo: !hasRoute || !hasStreams }]}>
      {#if hasRoute && map && d.streams}
        <div class="card mapcard"><RouteMap lat={d.streams.lat} lon={d.streams.lon} info={map} {hover} /></div>
      {/if}
      {#if hasStreams && d.streams}
        <div class="card"><StreamCharts s={d.streams} bind:hover /></div>
      {/if}
    </section>
  {:else}
    <div class="card note muted">
      {d.streams ? 'Zdroj k této aktivitě časovou řadu nedodal.' : 'Mapa a grafy se ještě nestáhly, modul je doplňuje postupně.'}
    </div>
  {/if}

  <div class="cols">
    {#if d.zones}
      <section class="card">
        <h2>Tepové zóny</h2>
        <div class="zbar" aria-hidden="true">
          {#each d.zones.seconds as sec, i (i)}
            {#if sec > 0}<span style:width="{(sec / zoneTotal) * 100}%" style:background={zoneColors[i]}></span>{/if}
          {/each}
        </div>
        <table class="zones">
          <tbody>
            {#each d.zones.seconds as sec, i (i)}
              <tr>
                <th><i style:background={zoneColors[i]}></i>Z{i + 1}</th>
                <td class="muted">{d.zones.bounds[i][0]}–{d.zones.bounds[i][1] ?? 'max'}</td>
                <td class="bar"><span style:width="{(sec / zoneTotal) * 100}%" style:background={zoneColors[i]}></span></td>
                <td class="num">{clock(sec)}</td>
                <td class="num muted">{num((sec / zoneTotal) * 100)} %</td>
              </tr>
            {/each}
          </tbody>
        </table>
        <p class="muted small">
          Zóny: {d.zones.source}{d.zones.lt1 ? ` · aerobní práh ${d.zones.lt1}` : ''}{d.zones.lt2 ? ` · anaerobní práh ${d.zones.lt2}` : ''}.
          <a href="/app/zony" onclick={link}>{d.zones.kind === 'test' ? 'Zóny' : 'Zadat zóny z laktátového testu'}</a>
        </p>
      </section>
    {/if}

    {#if d.laps.length}
      <section class="card laps">
        <h2>Kola</h2>
        <table>
          <thead>
            <tr><th>#</th><th class="num">km</th><th class="num">čas</th><th>{run ? 'tempo' : 'rychlost'}</th><th class="num">tep</th><th class="num">↑ m</th></tr>
          </thead>
          <tbody>
            {#each d.laps as l (l.lap)}
              <tr>
                <td class="muted">{l.lap}</td>
                <td class="num">{km(l.distance_m, 2)}</td>
                <td class="num">{clock(l.duration_s)}</td>
                <td class="pace"><span class="pbar" style:width="{lapW(l.avg_speed)}%"></span><b>{speed(l.avg_speed)}</b></td>
                <td class="num">{num(l.avg_hr)}</td>
                <td class="num">{num(l.elevation_m)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </section>
    {/if}
  </div>

  {#if a.source === 'manual'}
    <p class="legacy">
      Ručně zapsaná aktivita.
      <button class="btn btn-danger sm" onclick={remove}>Smazat</button>
      {#if delError}<span class="msg-err">{delError}</span>{/if}
    </p>
  {/if}
{/if}

<style>
  .back {
    display: inline-block;
    color: var(--muted);
    text-decoration: none;
    font-size: 0.875rem;
    margin-bottom: 12px;
  }
  .back:hover {
    color: var(--text);
  }
  .head {
    display: flex;
    gap: 14px;
    align-items: center;
    margin-bottom: 16px;
  }
  h1 {
    margin: 0;
  }
  .head p {
    margin: 2px 0 0;
  }
  h2 {
    font-size: 1rem;
    margin: 0 0 14px;
  }
  .ico {
    width: 48px;
    height: 48px;
    flex: none;
    border-radius: 14px;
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
    width: 24px;
    height: 24px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .plan {
    display: flex;
    gap: 10px;
    align-items: baseline;
    background: var(--accent-soft);
    border-radius: var(--radius-sm);
    padding: 10px 14px;
    margin-bottom: 16px;
  }
  .plan .label {
    color: var(--accent-strong);
  }
  .stats {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(130px, 1fr));
    gap: 16px;
    margin-bottom: var(--gap);
  }
  .stat {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .stat .v {
    font-family: var(--font-num);
    font-size: 1.625rem;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    letter-spacing: -0.01em;
  }
  .stat small {
    font-family: var(--font);
    font-size: 0.8125rem;
    font-weight: 400;
    color: var(--muted);
    margin-left: 4px;
  }
  .main {
    display: grid;
    grid-template-columns: minmax(0, 5fr) minmax(0, 6fr);
    gap: var(--gap);
    margin-bottom: var(--gap);
  }
  .main.solo {
    grid-template-columns: minmax(0, 1fr);
  }
  .mapcard {
    padding: 8px;
    display: flex;
    min-height: 420px;
  }
  .mapcard :global(.map) {
    flex: 1;
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(340px, 100%), 1fr));
    gap: var(--gap);
    align-items: start;
  }
  .zbar {
    display: flex;
    height: 10px;
    border-radius: 999px;
    overflow: hidden;
    margin-bottom: 14px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.875rem;
  }
  th,
  td {
    padding: 6px 8px;
    text-align: left;
  }
  thead th {
    font-weight: 500;
    color: var(--muted);
    font-size: 0.75rem;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    border-bottom: 1px solid var(--line);
  }
  tbody tr + tr td,
  tbody tr + tr th {
    border-top: 1px solid var(--line-soft);
  }
  .num {
    text-align: right;
    font-family: var(--font-num);
    font-variant-numeric: tabular-nums;
  }
  .zones th,
  .zones td {
    white-space: nowrap;
  }
  .zones th {
    font-weight: 600;
  }
  .zones th i {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    margin-right: 6px;
  }
  .zones .bar {
    width: 40%;
    min-width: 24px;
  }
  .zones .bar span {
    display: block;
    height: 8px;
    border-radius: 4px;
    min-width: 2px;
  }
  .pace {
    position: relative;
    min-width: 110px;
  }
  .pbar {
    position: absolute;
    left: 8px;
    top: 7px;
    bottom: 7px;
    max-width: calc(100% - 16px);
    background: var(--accent-soft);
    border-radius: 4px;
  }
  .pace b {
    position: relative;
    font-family: var(--font-num);
    font-weight: 600;
    padding-left: 6px;
  }
  .small {
    font-size: 0.8125rem;
    margin: 12px 0 0;
  }
  .note,
  .empty {
    padding: 28px;
    text-align: center;
    margin-bottom: var(--gap);
  }
  .err {
    color: var(--bad);
  }
  .legacy {
    margin-top: 24px;
    font-size: 0.8125rem;
  }
  .legacy {
    display: flex;
    gap: 10px;
    align-items: center;
    color: var(--muted);
  }
  .sm {
    font-size: 0.8125rem;
    padding: 5px 10px;
  }
  .sk {
    border-radius: var(--radius);
    background: linear-gradient(90deg, var(--line-soft), var(--surface-2), var(--line-soft));
    background-size: 200% 100%;
    animation: sk 1.2s infinite;
    margin-bottom: 16px;
  }
  .sk.title {
    height: 56px;
    width: 50%;
  }
  .sk.block {
    height: 420px;
  }
  @keyframes sk {
    to {
      background-position: -200% 0;
    }
  }
  @media (max-width: 1100px) {
    .main {
      grid-template-columns: minmax(0, 1fr);
    }
    .mapcard {
      min-height: 340px;
    }
  }
</style>

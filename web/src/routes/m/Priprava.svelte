<script lang="ts">
  import { get } from '../../lib/api';
  import { link } from '../../lib/router.svelte';
  import { num, clock, dm } from '../../lib/format';
  import TrendChart from '../../components/TrendChart.svelte';

  type Upcoming = {
    id: string;
    name: string;
    date: string;
    days: number;
    countdown: string;
    distance_m: number | null;
    goal_s: number | null;
    goal_pace: number | null;
    coach_pace: string | null;
    note: string;
    weeks: [string, number][];
    runs: number;
    longest_km: number | null;
    longest_date: string | null;
    longest_name: string | null;
    plan_left: number;
  };
  type Past = { id: string; name: string; date: string; distance_m: number | null; goal_s: number | null; result_s: number | null; pace: number | null };
  type Data = { upcoming: Upcoming[]; past: Past[]; goals: string | null; weeks_window: number };

  const load = get<Data>('/m/race-prep/data');
  const dist = (m: number | null) => (m == null ? 'vzdálenost neuvedena' : num(m / 1000, Math.abs(m / 1000 - Math.round(m / 1000)) < 0.05 ? 0 : 1) + ' km');
  const longDate = (iso: string) => new Date(iso + 'T12:00:00').toLocaleDateString('cs-CZ', { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
  const diff = (p: Past) => (p.result_s != null && p.goal_s != null ? Math.round(p.result_s - p.goal_s) : null);
</script>

<h1>Příprava na závody</h1>
<p class="muted lead">Odpočet, cílové tempo a jak vypadá objem posledních týdnů před závodem.</p>

{#await load}
  <div class="card sk" aria-busy="true"></div>
{:then d}
  {#if !d.upcoming.length}
    <div class="card empty">
      <p>Žádný nadcházející závod.</p>
      <p class="muted">Závody přicházejí z tabulky trenérky (list Poznámky) nebo je zapíšeš na stránce <a href="/app/zavody" onclick={link}>Závody</a>.</p>
    </div>
  {/if}

  {#each d.upcoming as r (r.id)}
    <section class="card race">
      <div class="top">
        <div class="count">
          <span class="days">{r.days}</span>
          <span class="muted">{r.days === 1 ? 'den' : r.days >= 2 && r.days <= 4 ? 'dny' : 'dní'}</span>
        </div>
        <div class="title">
          <h2>{r.name}</h2>
          <p class="muted">{longDate(r.date)} · {dist(r.distance_m)} · {r.countdown}</p>
          {#if r.note}<p class="note">{r.note}</p>{/if}
        </div>
      </div>
      <div class="kpis">
        <div><span class="label">Cílový čas</span><b>{r.goal_s == null ? '–' : clock(r.goal_s)}</b></div>
        <div><span class="label">Cílové tempo</span><b>{r.goal_pace == null ? '–' : clock(r.goal_pace) + ' /km'}</b></div>
        <div><span class="label">Tempo od trenérky</span><b>{r.coach_pace ? r.coach_pace + ' /km' : '–'}</b></div>
        <div>
          <span class="label">Nejdelší běh ({d.weeks_window} týdnů)</span>
          <b>{r.longest_km == null ? '–' : num(r.longest_km, 1) + ' km'}</b>
          {#if r.longest_km != null && r.distance_m}
            <span class="muted small">{num((r.longest_km * 1000 * 100) / r.distance_m)} % závodu{r.longest_date ? ' · ' + dm(r.longest_date) : ''}</span>
          {/if}
        </div>
        <div>
          <span class="label">Zbývá v plánu</span>
          <b>{r.plan_left}</b>
          <a class="small" href="/app/kalendar" onclick={link}>kalendář</a>
        </div>
      </div>
      <h3>Kilometry po týdnech</h3>
      <TrendChart label="Kilometry po týdnech před závodem {r.name}" kind="bar" points={r.weeks.map(([x, y]) => ({ x, y }))} xfmt={dm} fmt={(v) => num(v)} />
      <p class="muted small">{r.runs} běhů za posledních {d.weeks_window} týdnů.</p>
    </section>
  {/each}

  {#if d.goals}
    <p class="muted goals"><span class="label">Cíle z dotazníku</span> {d.goals}</p>
  {/if}

  {#if d.past.length}
    <section class="card">
      <h2>Proběhlé závody</h2>
      <div class="scroll">
      <table>
        <thead>
          <tr><th>Datum</th><th>Závod</th><th class="num">Vzdálenost</th><th class="num">Cíl</th><th class="num">Výsledek</th><th class="num">Tempo</th><th class="num">Proti cíli</th></tr>
        </thead>
        <tbody>
          {#each d.past as p (p.id)}
            <tr>
              <td>{dm(p.date)} {p.date.slice(0, 4)}</td>
              <td>{p.name}</td>
              <td class="num">{p.distance_m == null ? '–' : dist(p.distance_m)}</td>
              <td class="num">{p.goal_s == null ? '–' : clock(p.goal_s)}</td>
              <td class="num"><b>{p.result_s == null ? '–' : clock(p.result_s)}</b></td>
              <td class="num">{p.pace == null ? '–' : clock(p.pace) + ' /km'}</td>
              <td class="num">
                {#if diff(p) != null}
                  <span class={diff(p)! <= 0 ? 'ok' : 'bad'}>{diff(p)! <= 0 ? '−' : '+'}{clock(Math.abs(diff(p)!))}</span>
                {:else}–{/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
      </div>
      <p class="muted small">Výsledek je běh ze dne závodu s nejbližší vzdáleností (±15 %).</p>
    </section>
  {/if}
{:catch e}
  <div class="card err">Data nejdou načíst: {e.message}</div>
{/await}

<style>
  h1 {
    margin: 0 0 4px;
  }
  .lead {
    margin: 0 0 20px;
  }
  h2 {
    margin: 0;
    font-size: 1.25rem;
  }
  h3 {
    font-size: 0.9375rem;
    margin: 20px 0 8px;
  }
  .race {
    margin-bottom: var(--gap);
  }
  .top {
    display: flex;
    gap: 20px;
    align-items: center;
  }
  .count {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    min-width: 96px;
    height: 96px;
    border-radius: 20px;
    background: var(--accent-soft);
  }
  .days {
    font-family: var(--font-num);
    font-size: 2.5rem;
    font-weight: 600;
    line-height: 1;
    color: var(--accent-strong);
  }
  .title p {
    margin: 4px 0 0;
  }
  .note {
    font-size: 0.875rem;
  }
  .kpis {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
    gap: 16px;
    margin-top: 20px;
    padding-top: 16px;
    border-top: 1px solid var(--line-soft);
  }
  .kpis div {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .kpis b {
    font-family: var(--font-num);
    font-size: 1.375rem;
    font-weight: 600;
  }
  .small {
    font-size: 0.8125rem;
  }
  .race > .small {
    margin: 8px 0 0;
  }
  .goals {
    display: flex;
    gap: 10px;
    align-items: baseline;
    margin: 0 4px var(--gap);
  }
  .scroll {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.875rem;
    margin-top: 12px;
  }
  th,
  td {
    padding: 7px 8px;
    text-align: left;
    white-space: nowrap;
  }
  thead th {
    font-weight: 500;
    color: var(--muted);
    font-size: 0.75rem;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    border-bottom: 1px solid var(--line);
  }
  tbody tr + tr td {
    border-top: 1px solid var(--line-soft);
  }
  .num {
    text-align: right;
    font-family: var(--font-num);
    font-variant-numeric: tabular-nums;
  }
  .ok {
    color: var(--ok);
    font-weight: 600;
  }
  .bad {
    color: var(--bad);
    font-weight: 600;
  }
  .empty {
    text-align: center;
    padding: 32px;
    margin-bottom: var(--gap);
  }
  .empty p {
    margin: 4px 0;
  }
  .err {
    color: var(--bad);
  }
  .sk {
    height: 400px;
  }
</style>

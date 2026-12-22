<script lang="ts">
  import { get } from '../../lib/api';
  import { num, clock, dm, monthShort } from '../../lib/format';
  import TrendChart from '../../components/TrendChart.svelte';
  import { link } from '../../lib/router.svelte';

  type Prediction = { label: string; now_s: number | null; then_s: number | null; pb: string | null; coach_pace: string | null; history: [string, number][] };
  type Month = { month: string; km: number; long_runs: number; longest_km: number; aerobic_pace: number | null };
  type Data = {
    predictions: Prediction[];
    vo2max: number | null;
    vo2max_3m: number | null;
    vo2_history: [string, number][];
    aerobic_band: { lo: number; hi: number; source: string };
    band_changed: boolean;
    long_km: number;
    months: Month[];
  };

  const load = get<Data>('/m/progress/data');
  let pick = $state(2); // půlmaraton
  const delta = (p: Prediction) => (p.now_s != null && p.then_s != null ? p.now_s - p.then_s : null);
</script>

<h1>Vývoj výkonnosti</h1>
<p class="muted lead">Jak se zlepšuješ: predikce závodních časů, VO2max, tempo při stejném tepu a objem po měsících.</p>

{#await load}
  <div class="card sk" aria-busy="true"></div>
{:then d}
  <section class="preds">
    {#each d.predictions as p, i (p.label)}
      <button class={['card', 'pred', { on: pick === i }]} onclick={() => (pick = i)} aria-pressed={pick === i}>
        <span class="label">{p.label}</span>
        <span class="v">{p.now_s == null ? '–' : clock(p.now_s)}</span>
        {#if delta(p) != null}
          <span class={['chg', delta(p)! <= 0 ? 'ok' : 'bad']}>
            {delta(p)! <= 0 ? '−' : '+'}{clock(Math.abs(delta(p)!))} za 3 měsíce
          </span>
        {:else}
          <span class="chg muted">predikce Garminu</span>
        {/if}
        <span class="meta muted">
          {#if p.pb}PB {p.pb}{/if}{#if p.pb && p.coach_pace} · {/if}{#if p.coach_pace}tempo od trenérky {p.coach_pace} /km{/if}
        </span>
      </button>
    {/each}
  </section>

  <section class="grid2">
    <div class="card">
      <h2>Predikce: {d.predictions[pick].label}</h2>
      {#if d.predictions[pick].history.length >= 2}
        <TrendChart label="Vývoj predikce" points={d.predictions[pick].history.map(([x, y]) => ({ x, y }))} fmt={clock} xfmt={dm} invert />
        <p class="muted small">Níž = rychlejší.</p>
      {:else}
        <p class="muted">Historie predikce se teprve sbírá (job „predikce“ v modulu Garmin, jednou za 6 hodin).</p>
      {/if}
    </div>
    <div class="card">
      <h2>VO2max</h2>
      <div class="vo2">
        <span class="v">{num(d.vo2max)}</span>
        {#if d.vo2max != null && d.vo2max_3m != null}
          <span class={['chg', d.vo2max >= d.vo2max_3m ? 'ok' : 'bad']}>
            {d.vo2max >= d.vo2max_3m ? '+' : '−'}{num(Math.abs(d.vo2max - d.vo2max_3m))} za 3 měsíce
          </span>
        {/if}
      </div>
      <TrendChart label="VO2max z běhů" points={d.vo2_history.map(([x, y]) => ({ x, y }))} fmt={(v) => num(v, 1)} xfmt={dm} color="var(--ok)" />
    </div>
  </section>

  <section class="grid2">
    <div class="card">
      <h2>Tempo při stejném tepu</h2>
      <TrendChart label="Tempo v aerobním pásmu" points={d.months.map((m) => ({ x: m.month, y: m.aerobic_pace }))} fmt={clock} xfmt={monthShort} invert color="var(--info)" />
      <p class="muted small">
        Průměrné tempo běhů s průměrným tepem {num(d.aerobic_band.lo)}–{num(d.aerobic_band.hi - 1)} ({d.aerobic_band.source}).
        {#if d.band_changed}Každý běh se počítá podle zón platných v jeho den.{/if}
        Rychlejší tempo při stejném tepu = lepší aerobní kondice. <a href="/app/zony" onclick={link}>Zóny</a>
      </p>
    </div>
    <div class="card">
      <h2>Kilometry po měsících</h2>
      <TrendChart label="Kilometry po měsících" kind="bar" points={d.months.map((m) => ({ x: m.month, y: m.km }))} xfmt={monthShort} />
    </div>
  </section>

  <section class="card">
    <h2>Objem a dlouhé běhy</h2>
    <table>
      <thead><tr><th>Měsíc</th><th class="num">km</th><th class="num">běhy od {num(d.long_km)} km</th><th class="num">nejdelší</th><th class="num">aerobní tempo</th></tr></thead>
      <tbody>
        {#each [...d.months].reverse() as m (m.month)}
          <tr>
            <td>{monthShort(m.month)}</td>
            <td class="num">{num(m.km)}</td>
            <td class="num">{m.long_runs || '–'}</td>
            <td class="num">{m.longest_km > 0 ? num(m.longest_km, 1) + ' km' : '–'}</td>
            <td class="num">{m.aerobic_pace == null ? '–' : clock(m.aerobic_pace) + ' /km'}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </section>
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
    font-size: 0.9375rem;
    margin: 0 0 10px;
  }
  .preds {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
    gap: var(--gap);
    margin-bottom: var(--gap);
  }
  .pred {
    display: flex;
    flex-direction: column;
    gap: 4px;
    text-align: left;
    font: inherit;
    color: inherit;
    cursor: pointer;
  }
  .pred.on {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .v {
    font-family: var(--font-num);
    font-size: 1.875rem;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .chg {
    font-size: 0.8125rem;
    font-weight: 600;
  }
  .chg.ok {
    color: var(--ok);
  }
  .chg.bad {
    color: var(--bad);
  }
  .meta {
    font-size: 0.75rem;
  }
  .grid2 {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(380px, 100%), 1fr));
    gap: var(--gap);
    margin-bottom: var(--gap);
  }
  .vo2 {
    display: flex;
    align-items: baseline;
    gap: 12px;
    margin-bottom: 8px;
  }
  .small {
    font-size: 0.8125rem;
    margin: 8px 0 0;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.875rem;
  }
  th,
  td {
    padding: 7px 8px;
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
  tbody tr + tr td {
    border-top: 1px solid var(--line-soft);
  }
  .num {
    text-align: right;
    font-family: var(--font-num);
    font-variant-numeric: tabular-nums;
  }
  .err {
    color: var(--bad);
  }
  .sk {
    height: 400px;
  }
  @media (max-width: 860px) {
    .grid2 {
      grid-template-columns: 1fr;
    }
  }
</style>

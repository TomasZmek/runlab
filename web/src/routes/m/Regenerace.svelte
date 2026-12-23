<script lang="ts">
  import { get } from '../../lib/api';
  import { num, change, dm } from '../../lib/format';
  import TrendChart from '../../components/TrendChart.svelte';
  import { link } from '../../lib/router.svelte';

  type Metric = { key: string; label: string; unit: string; week: number | null; base: number | null; higher_better: boolean };
  type Day = { date: string; load: number; acwr: number | null; hrv: number | null; rhr: number | null; body_battery: number | null; sleep_h: number | null };
  type Data = {
    acwr: number | null;
    acwr_label: string | null;
    tone: 'ok' | 'warn' | 'bad' | 'muted';
    acute: number;
    chronic: number;
    advice: string | null;
    plan_today: string[];
    plan_tomorrow: string[];
    metrics: Metric[];
    days: Day[];
    rest_hr: number;
    max_hr: number;
    max_hr_source: string;
  };

  const load = get<Data>('/m/readiness/data');
  const series = (d: Data, k: keyof Day) => d.days.map((x) => ({ x: x.date, y: x[k] as number | null }));
  const dec = (m: Metric) => (m.key === 'sleep' ? 1 : 0);
  // u HRV a spánku je dobře víc, u klidového tepu míň; ±5 % je běžný šum
  function pct(m: Metric) {
    const c = change(m.week, m.base) ?? 0;
    return `${c > 0 ? '+' : ''}${num(c)} %`;
  }
  function tone(m: Metric) {
    const c = change(m.week, m.base);
    if (c == null) return '';
    const good = m.higher_better ? c >= -5 : c <= 5;
    return good ? 'ok' : 'bad';
  }
</script>

<h1>Zátěž a regenerace</h1>
<p class="muted lead">Jestli tělo stíhá trénink: poměr zátěže posledního týdne a měsíce a regenerace podle HRV, klidového tepu a spánku.</p>

{#await load}
  <div class="card sk" aria-busy="true"></div>
{:then d}
  <section class="hero">
    <div class={['card', 'acwr', d.tone]}>
      <span class="label">Poměr zátěže 7 / 28 dní</span>
      <span class="big">{d.acwr == null ? '–' : num(d.acwr, 2)}</span>
      <span class="state">{d.acwr_label ?? 'Na poměr je zatím málo tréninků za posledních 28 dní.'}</span>
      <span class="muted small">akutní {num(d.acute)} · chronická {num(d.chronic)} TRIMP/den</span>
    </div>
    <div class="card side">
      {#if d.advice}<p class="advice">{d.advice}</p>{:else}<p class="okmsg">Regenerace drží krok se zátěží.</p>{/if}
      {#each [['Dnes v plánu', d.plan_today], ['Zítra v plánu', d.plan_tomorrow]] as [l, p] (l)}
        <div class="plan">
          <span class="label">{l}</span>
          <span>{(p as string[]).length ? (p as string[]).join(' · ') : 'nic'}</span>
        </div>
      {/each}
    </div>
  </section>

  <section class="metrics">
    {#each d.metrics as m (m.key)}
      <div class="card metric">
        <span class="label">{m.label}</span>
        <span class="v">{num(m.week, dec(m))}<small>{m.unit}</small></span>
        <span class="muted small">
          průměr 7 dní · základ 28 dní {num(m.base, dec(m))}
          {#if change(m.week, m.base) != null}<b class={tone(m)}>{pct(m)}</b>{/if}
        </span>
      </div>
    {/each}
  </section>

  <section class="charts">
    <div class="card"><h2>Zátěž po dnech</h2><TrendChart label="Denní zátěž TRIMP" kind="bar" points={series(d, 'load')} xfmt={dm} /></div>
    <div class="card">
      <h2>Poměr zátěže</h2>
      <TrendChart label="Poměr akutní a chronické zátěže" points={series(d, 'acwr')} fmt={(v) => num(v, 2)} xfmt={dm} band={[0.8, 1.3]} color="var(--info)" />
      <p class="muted small">Zelené pásmo 0,8–1,3 je obvyklé, nad 1,5 roste zátěž příliš rychle.</p>
    </div>
    <div class="card"><h2>HRV</h2><TrendChart label="HRV v ms" points={series(d, 'hrv')} xfmt={dm} color="var(--ok)" /></div>
    <div class="card"><h2>Klidový tep</h2><TrendChart label="Klidový tep" points={series(d, 'rhr')} xfmt={dm} color="var(--bad)" /></div>
    <div class="card"><h2>Spánek</h2><TrendChart label="Spánek v hodinách" points={series(d, 'sleep_h')} fmt={(v) => num(v, 1)} xfmt={dm} color="#8b5cf6" /></div>
    <div class="card"><h2>Body battery ráno</h2><TrendChart label="Body battery" points={series(d, 'body_battery')} xfmt={dm} color="var(--warn)" /></div>
  </section>

  <p class="muted small foot">
    Zátěž je TRIMP z průměrného tepu (klidový {num(d.rest_hr)}, maximální {num(d.max_hr)} – {d.max_hr_source}, každá aktivita
    s maximem platným v její den; <a href="/app/zony" onclick={link}>Zóny</a>). Aktivita bez tepu se počítá jako lehká.
    Je to orientační ukazatel, ne lékařská rada.
  </p>
{:catch e}
  <div class="card err">Data nejdou načíst: {e.message}</div>
{/await}

<style>
  h1 {
    margin: 0 0 4px;
  }
  .lead {
    margin: 0 0 20px;
    max-width: 70ch;
  }
  h2 {
    font-size: 0.9375rem;
    margin: 0 0 10px;
  }
  .hero {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.4fr);
    gap: var(--gap);
    margin-bottom: var(--gap);
  }
  .acwr {
    display: flex;
    flex-direction: column;
    gap: 6px;
    border-left: 4px solid var(--muted);
  }
  .acwr.ok {
    border-left-color: var(--ok);
  }
  .acwr.warn {
    border-left-color: var(--warn);
  }
  .acwr.bad {
    border-left-color: var(--bad);
  }
  .big {
    font-family: var(--font-num);
    font-size: 3rem;
    font-weight: 600;
    line-height: 1;
  }
  .state {
    font-weight: 600;
  }
  .ok .state,
  b.ok {
    color: var(--ok);
  }
  .warn .state {
    color: var(--warn);
  }
  .bad .state,
  b.bad {
    color: var(--bad);
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .advice,
  .okmsg {
    margin: 0;
    padding: 10px 14px;
    border-radius: var(--radius-sm);
    font-weight: 600;
  }
  .advice {
    background: color-mix(in srgb, var(--warn) 14%, transparent);
  }
  .okmsg {
    background: color-mix(in srgb, var(--ok) 12%, transparent);
  }
  .plan {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .metrics {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: var(--gap);
    margin-bottom: var(--gap);
  }
  .metric {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .v {
    font-family: var(--font-num);
    font-size: 1.75rem;
    font-weight: 600;
  }
  .v small {
    font-family: var(--font);
    font-size: 0.8125rem;
    font-weight: 400;
    color: var(--muted);
    margin-left: 4px;
  }
  .charts {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(380px, 100%), 1fr));
    gap: var(--gap);
  }
  .small {
    font-size: 0.8125rem;
  }
  .charts .small {
    margin: 8px 0 0;
  }
  .foot {
    margin-top: 20px;
  }
  .err {
    color: var(--bad);
  }
  .sk {
    height: 400px;
  }
  @media (max-width: 860px) {
    .hero {
      grid-template-columns: 1fr;
    }
    .charts {
      grid-template-columns: 1fr;
    }
  }
</style>

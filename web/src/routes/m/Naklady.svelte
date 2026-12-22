<script lang="ts">
  import { get, post, del } from '../../lib/api';
  import { route, navigate } from '../../lib/router.svelte';
  import { num, dm } from '../../lib/format';
  import TrendChart from '../../components/TrendChart.svelte';

  type Row = { key: string; label: string; months: number[]; total: number };
  type Own = { id: string; date: string; category: string; label: string; amount: number; note: string };
  type Data = {
    year: number;
    years: number[];
    total: number;
    prev_total: number;
    unpaid: number;
    other_currency: number;
    months: number[];
    categories: Row[];
    own: Own[];
    manual_categories: [string, string][];
    can_write: boolean;
  };

  const rok = $derived(new URLSearchParams(route.search).get('rok') ?? '');
  let data = $state<Data | null>(null);
  let error = $state('');
  let reload = $state(0);
  $effect(() => {
    void reload;
    const r = rok;
    get<Data>('/m/costs/data' + (r ? '?rok=' + r : ''))
      .then((d) => ((data = d), (error = '')))
      .catch((e) => (error = e.message));
  });

  const czk = (v: number) => num(v) + ' Kč';
  const monthNames = ['led', 'úno', 'bře', 'dub', 'kvě', 'čvn', 'čvc', 'srp', 'zář', 'říj', 'lis', 'pro'];
  const today = new Date().toISOString().slice(0, 10);
  let f = $state({ date: today, category: 'vybaveni', amount: '', note: '' });
  let formError = $state('');
  async function add(e: SubmitEvent) {
    e.preventDefault();
    formError = '';
    try {
      await post('/m/costs/data', f);
      f = { date: today, category: f.category, amount: '', note: '' };
      reload++;
    } catch (err) {
      formError = (err as Error).message;
    }
  }
  async function remove(id: string) {
    if (!confirm('Smazat výdaj?')) return;
    try {
      await del('/m/costs/data/' + encodeURIComponent(id));
      reload++;
    } catch (err) {
      formError = (err as Error).message;
    }
  }
</script>

<header class="head">
  <div>
    <h1>Náklady {data?.year ?? ''}</h1>
    <p class="muted">Kolik stojí trénink: platby z tabulky trenérky a ručně zapsané výdaje.</p>
  </div>
  {#if data && data.years.length > 1}
    <div class="years" role="group" aria-label="Rok">
      {#each data.years as y (y)}
        <button class={['chip', { on: y === data.year }]} aria-pressed={y === data.year} onclick={() => navigate('/m/costs?rok=' + y, { replace: true, scroll: false })}>{y}</button>
      {/each}
    </div>
  {/if}
</header>

{#if error}
  <div class="card err">Náklady nejdou načíst: {error}</div>
{:else if !data}
  <div class="card sk" aria-busy="true"></div>
{:else}
  <section class="kpis">
    <div class="card kpi"><span class="label">Celkem za rok</span><b>{czk(data.total)}</b></div>
    <div class="card kpi"><span class="label">Loni</span><b>{data.prev_total ? czk(data.prev_total) : '–'}</b></div>
    <div class="card kpi"><span class="label">Průměr za měsíc</span><b>{czk(data.total / Math.max(1, data.months.filter((m) => m > 0).length))}</b></div>
    <div class={['card', 'kpi', { warn: data.unpaid > 0 }]}><span class="label">Nezaplaceno podle tabulky</span><b>{czk(data.unpaid)}</b></div>
  </section>

  {#if data.categories.length}
    <section class="card">
      <h2>Po měsících</h2>
      <TrendChart label="Náklady po měsících {data.year}" kind="bar" points={data.months.map((y, i) => ({ x: monthNames[i], y }))} fmt={(v) => num(v)} />
    </section>
    <section class="card tbl">
      <h2>Po kategoriích</h2>
      <div class="scroll">
        <table>
          <thead>
            <tr><th>Kategorie</th>{#each monthNames as m (m)}<th class="num">{m}</th>{/each}<th class="num">Celkem</th></tr>
          </thead>
          <tbody>
            {#each data.categories as c (c.key)}
              <tr>
                <td>{c.label}</td>
                {#each c.months as v, i (i)}<td class={['num', { zero: !v }]}>{v ? num(v) : '–'}</td>{/each}
                <td class="num"><b>{czk(c.total)}</b></td>
              </tr>
            {/each}
          </tbody>
          <tfoot>
            <tr><th>Celkem</th>{#each data.months as v, i (i)}<th class="num">{v ? num(v) : '–'}</th>{/each}<th class="num">{czk(data.total)}</th></tr>
          </tfoot>
        </table>
      </div>
      {#if data.other_currency}<p class="muted small">{data.other_currency} výdajů v jiné měně než Kč není v součtech.</p>{/if}
    </section>
  {:else}
    <div class="card empty muted">Za tento rok žádné výdaje. Platby přicházejí z tabulky trenérky (modul Tabulka), další jde zapsat níž.</div>
  {/if}

  <section class="card">
    <h2>Ručně zapsané výdaje</h2>
    {#if data.can_write}
      <form class="add" onsubmit={add}>
        <label>Datum<input type="date" bind:value={f.date} required /></label>
        <label>Kategorie
          <select bind:value={f.category}>{#each data.manual_categories as [k, l] (k)}<option value={k}>{l}</option>{/each}</select>
        </label>
        <label>Částka (Kč)<input inputmode="decimal" bind:value={f.amount} required placeholder="0" /></label>
        <label class="grow">Poznámka<input bind:value={f.note} maxlength="200" placeholder="např. boty" /></label>
        <button class="btn btn-primary">Zapsat</button>
      </form>
      {#if formError}<p class="err" role="alert">{formError}</p>{/if}
    {/if}
    {#if data.own.length}
      <ul class="own">
        {#each data.own as e (e.id)}
          <li>
            <span class="muted">{dm(e.date)}</span>
            <span class="pill">{e.label}</span>
            <span class="note">{e.note}</span>
            <b>{czk(e.amount)}</b>
            {#if data.can_write}<button class="link" onclick={() => remove(e.id)}>Smazat</button>{/if}
          </li>
        {/each}
      </ul>
    {/if}
    <p class="muted small">Platby z tabulky trenérky se mění jen v tabulce; tady jde mazat jen ručně zapsané výdaje.</p>
  </section>
{/if}

<style>
  .head {
    display: flex;
    justify-content: space-between;
    align-items: end;
    gap: 16px;
    flex-wrap: wrap;
    margin-bottom: 20px;
  }
  h1 {
    margin: 0 0 4px;
  }
  .head p {
    margin: 0;
  }
  h2 {
    font-size: 0.9375rem;
    margin: 0 0 12px;
  }
  .years {
    display: flex;
    gap: 6px;
  }
  .chip {
    font: inherit;
    font-size: 0.875rem;
    padding: 6px 14px;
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
  .kpis {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: var(--gap);
    margin-bottom: var(--gap);
  }
  .kpi {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .kpi b {
    font-family: var(--font-num);
    font-size: 1.5rem;
    font-weight: 600;
  }
  .kpi.warn b {
    color: var(--warn);
  }
  section.card {
    margin-bottom: var(--gap);
  }
  .scroll {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.8125rem;
  }
  th,
  td {
    padding: 7px 6px;
    text-align: left;
    white-space: nowrap;
  }
  thead th {
    font-weight: 500;
    color: var(--muted);
    font-size: 0.6875rem;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    border-bottom: 1px solid var(--line);
  }
  tbody tr + tr td {
    border-top: 1px solid var(--line-soft);
  }
  tfoot th {
    border-top: 1px solid var(--line);
  }
  .num {
    text-align: right;
    font-family: var(--font-num);
    font-variant-numeric: tabular-nums;
  }
  .zero {
    color: var(--muted);
  }
  .add {
    display: flex;
    gap: 10px;
    align-items: flex-end;
    flex-wrap: wrap;
    margin-bottom: 12px;
  }
  .add label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 0.8125rem;
    color: var(--text-2);
  }
  .add .grow {
    flex: 1;
    min-width: 160px;
  }
  .add input,
  .add select {
    font: inherit;
    font-size: 0.9375rem;
    padding: 9px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text);
  }
  .add input[inputmode='decimal'] {
    width: 110px;
  }
  .own {
    list-style: none;
    padding: 0;
    margin: 0 0 8px;
  }
  .own li {
    display: flex;
    gap: 12px;
    align-items: center;
    padding: 8px 0;
    border-top: 1px solid var(--line-soft);
  }
  .own .note {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .own b {
    font-family: var(--font-num);
  }
  .pill {
    font-size: 0.75rem;
    padding: 2px 10px;
    border-radius: 999px;
    background: var(--line-soft);
  }
  .link {
    border: 0;
    background: none;
    color: var(--bad);
    cursor: pointer;
    font: inherit;
    font-size: 0.8125rem;
  }
  .small {
    font-size: 0.8125rem;
    margin: 8px 0 0;
  }
  .empty {
    padding: 28px;
    text-align: center;
    margin-bottom: var(--gap);
  }
  .err {
    color: var(--bad);
  }
  .sk {
    height: 400px;
  }
</style>

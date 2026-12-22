<script lang="ts">
  import { get, post } from '../../lib/api';
  import { num } from '../../lib/format';

  type Job = { module: string; module_name: string; job: string; label: string; interval_min: number; last_start: string | null; running: boolean };
  type Run = { started_at: string; module: string; job: string; result: string; records: number | null; message: string };
  type Data = { jobs: Job[]; runs: Run[]; can_run: boolean };

  let data = $state<Data | null>(null);
  let error = $state('');
  let msg = $state('');
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function load() {
    clearTimeout(timer);
    try {
      data = await get<Data>('/api/v1/joby');
      error = '';
      // dokud něco běží, obnovovat
      if (data.jobs.some((j) => j.running)) timer = setTimeout(load, 2500);
    } catch (e) {
      error = (e as Error).message;
    }
  }
  load();
  $effect(() => () => clearTimeout(timer));

  async function run(j: Job) {
    msg = '';
    try {
      await post(`/api/v1/joby/${j.module}/${j.job}`);
      j.running = true;
      timer = setTimeout(load, 800);
    } catch (e) {
      msg = (e as Error).message;
    }
  }

  const every = (m: number) => (m % 1440 === 0 ? `${m / 1440} d` : m % 60 === 0 ? `${m / 60} h` : `${m} min`);
  const ago = (t: string | null) => {
    if (!t) return '–';
    const d = new Date(t.replace(' ', 'T'));
    const min = Math.round((Date.now() - +d) / 60000);
    if (isNaN(min)) return t;
    if (min < 1) return 'právě teď';
    if (min < 60) return `před ${min} min`;
    if (min < 1440) return `před ${Math.round(min / 60)} h`;
    return d.toLocaleString('cs-CZ', { day: 'numeric', month: 'numeric', hour: '2-digit', minute: '2-digit' });
  };
  const resultClass = (r: string) => (r === 'ok' ? 'ok' : r === 'chyba' ? 'bad' : 'muted');
  const resultLabel = (r: string) => (r === 'ok' ? 'v pořádku' : r);
</script>

<h1>Joby</h1>
<p class="muted lead">Úlohy modulů, které běží samy v intervalu: stahování z Garminu, mapy, predikce. Tady je jde spustit hned.</p>

{#if error}
  <div class="card err">Joby nejdou načíst: {error}</div>
{:else if !data}
  <div class="card sk" aria-busy="true"></div>
{:else}
  <section class="card">
    {#if !data.jobs.length}
      <p class="muted">Žádný zapnutý modul nemá joby.</p>
    {:else}
      <ul class="jobs">
        {#each data.jobs as j (j.module + '/' + j.job)}
          <li>
            <div class="what">
              <b>{j.label}</b>
              <span class="muted small">{j.module_name} · každých {every(j.interval_min)}</span>
            </div>
            <span class="muted small last">{j.running ? '' : 'naposledy ' + ago(j.last_start)}</span>
            {#if j.running}
              <span class="running" role="status"><i></i>běží…</span>
            {:else if data.can_run}
              <button class="btn" onclick={() => run(j)}>Spustit</button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if msg}<p class="err small" role="alert">{msg}</p>{/if}
  </section>

  <section class="card">
    <div class="runs-head">
      <h2>Poslední běhy</h2>
      <button class="btn" onclick={load}>Obnovit</button>
    </div>
    {#if !data.runs.length}
      <p class="muted">Zatím žádné běhy.</p>
    {:else}
      <div class="scroll">
        <table>
          <thead><tr><th>Start</th><th>Job</th><th>Výsledek</th><th class="num">Záznamů</th><th>Zpráva</th></tr></thead>
          <tbody>
            {#each data.runs as r, i (i)}
              <tr>
                <td class="nw">{ago(r.started_at)}</td>
                <td class="nw">{r.module}/{r.job}</td>
                <td class={['nw', resultClass(r.result)]}>{resultLabel(r.result)}</td>
                <td class="num">{r.records == null ? '–' : num(r.records)}</td>
                <td class="msg" title={r.message}>{r.message}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>
{/if}

<style>
  h1 {
    margin: 0 0 4px;
  }
  .lead {
    margin: 0 0 20px;
  }
  h2 {
    font-size: 0.9375rem;
    margin: 0;
  }
  section {
    margin-bottom: var(--gap);
  }
  .jobs {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .jobs li {
    display: flex;
    gap: 16px;
    align-items: center;
    padding: 12px 0;
  }
  .jobs li + li {
    border-top: 1px solid var(--line-soft);
  }
  .what {
    display: flex;
    flex-direction: column;
    gap: 2px;
    flex: 1;
    min-width: 0;
  }
  .last {
    white-space: nowrap;
  }
  .running {
    display: inline-flex;
    gap: 8px;
    align-items: center;
    font-size: 0.875rem;
    color: var(--accent-strong);
    padding: 0 6px;
  }
  .running i {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--accent);
    animation: pulse 1s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.3;
    }
  }
  .runs-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 8px;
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
    padding: 7px 8px;
    text-align: left;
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
  .nw {
    white-space: nowrap;
  }
  .num {
    text-align: right;
    font-family: var(--font-num);
  }
  .msg {
    max-width: 420px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
  }
  .small {
    font-size: 0.8125rem;
  }
  .ok {
    color: var(--ok);
  }
  .bad,
  .err {
    color: var(--bad);
  }
  .sk {
    height: 300px;
  }
  @media (max-width: 640px) {
    .jobs li {
      flex-wrap: wrap;
      gap: 6px 12px;
    }
    .what {
      flex-basis: 100%;
    }
  }
</style>

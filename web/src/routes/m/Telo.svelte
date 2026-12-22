<script lang="ts">
  import { get, post, del, upload } from '../../lib/api';
  import { num, dm } from '../../lib/format';
  import TrendChart from '../../components/TrendChart.svelte';

  type Metric = { key: string; label: string; unit: string };
  type M = { id: string; source: string; date: string; values: Record<string, number>; note: string };
  type Data = { metrics: Metric[]; measurements: M[]; can_write: boolean; ocr: boolean };
  type Imported = { date: string | null; values: Record<string, number>; warnings: string[] };

  let data = $state<Data | null>(null);
  let error = $state('');
  let reload = $state(0);
  $effect(() => {
    void reload;
    get<Data>('/m/body/data')
      .then((d) => ((data = d), (error = '')))
      .catch((e) => (error = e.message));
  });

  // hlavní ukazatele: dlaždice a graf vývoje
  const MAIN = ['weight_kg', 'body_fat_pct', 'muscle_mass_kg', 'visceral_level'];
  // u těchto je pokles dobrý (barva změny)
  const LOWER_BETTER = new Set(['weight_kg', 'body_fat_pct', 'fat_mass_kg', 'visceral_level', 'visceral_area_cm2', 'waist_cm', 'whr', 'body_age', 'bmi']);
  const digits = (k: string) => (k === 'whr' ? 2 : ['bmr_kcal', 'tee_kcal', 'visceral_level', 'visceral_area_cm2', 'body_age', 'impedance'].includes(k) ? 0 : 1);
  const fmt = (k: string, v: number | undefined) => (v == null ? '–' : num(v, digits(k)));
  const meta = $derived(new Map((data?.metrics ?? []).map((m) => [m.key, m])));
  const latest = $derived(data?.measurements[0]);
  const prev = $derived(data?.measurements[1]);
  const kpis = $derived(
    MAIN.map((k) => {
      const v = latest?.values[k];
      const p = prev?.values[k];
      const diff = v != null && p != null ? v - p : null;
      const tone = !diff ? '' : diff < 0 === LOWER_BETTER.has(k) ? 'good' : 'bad';
      return { k, v, diff, tone };
    }),
  );
  let chartKey = $state('weight_kg');
  const series = $derived(
    (data?.measurements ?? [])
      .filter((m) => m.values[chartKey] != null)
      .slice()
      .reverse()
      .map((m) => ({ x: m.date, y: m.values[chartKey] })),
  );
  // sloupce tabulky: jen ukazatele, které má aspoň jedno měření
  const cols = $derived((data?.metrics ?? []).filter((m) => data?.measurements.some((x) => x.values[m.key] != null)));

  const today = new Date().toISOString().slice(0, 10);
  const empty = () => ({ date: today, note: '', v: {} as Record<string, string> });
  let f = $state(empty());
  let formError = $state('');
  let msg = $state('');
  let warnings = $state<string[]>([]);
  let busy = $state(false);
  let fileInput = $state<HTMLInputElement>();

  async function importImage(e: Event) {
    const file = (e.target as HTMLInputElement).files?.[0];
    if (!file) return;
    formError = msg = '';
    warnings = [];
    busy = true;
    try {
      const r = await upload<Imported>('/m/body/import', file);
      f = {
        date: r.date ?? f.date,
        note: 'import z obrázku protokolu',
        v: Object.fromEntries(Object.entries(r.values).map(([k, v]) => [k, String(v).replace('.', ',')])),
      };
      warnings = r.warnings;
      msg = `Přečteno ${Object.keys(r.values).length} hodnot. Zkontroluj je proti protokolu a ulož.`;
    } catch (err) {
      formError = (err as Error).message;
    } finally {
      busy = false;
      if (fileInput) fileInput.value = '';
    }
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    formError = msg = '';
    try {
      await post('/m/body/data', { date: f.date, note: f.note, ...f.v });
      f = empty();
      warnings = [];
      msg = 'Měření uloženo.';
      reload++;
    } catch (err) {
      formError = (err as Error).message;
    }
  }
  async function remove(m: M) {
    if (!confirm(`Smazat měření z ${dm(m.date)}?`)) return;
    try {
      await del('/m/body/data/' + encodeURIComponent(m.id));
      reload++;
    } catch (err) {
      formError = (err as Error).message;
    }
  }
</script>

<header class="head">
  <h1>Složení těla</h1>
  <p class="muted">Měření z bioimpedanční váhy (např. ioi 353) a jejich vývoj. Zapiš ručně, nebo načti obrázek protokolu.</p>
</header>

{#if error}
  <div class="card err">Měření nejdou načíst: {error}</div>
{:else if !data}
  <div class="card sk" aria-busy="true"></div>
{:else}
  {#if latest}
    <section class="kpis">
      {#each kpis as { k, v, diff, tone } (k)}
        <div class="card kpi">
          <span class="label">{meta.get(k)?.label}</span>
          <b>{fmt(k, v)} <small>{meta.get(k)?.unit}</small></b>
          {#if diff != null && prev}
            <span class={['delta', tone]}>{diff > 0 ? '+' : ''}{num(diff, digits(k))} od {dm(prev.date)}</span>
          {:else if latest}
            <span class="muted small">{dm(latest.date)}</span>
          {/if}
        </div>
      {/each}
    </section>

    <section class="card">
      <div class="row">
        <h2>Vývoj</h2>
        <select class="input" bind:value={chartKey} aria-label="Ukazatel">
          {#each cols as m (m.key)}<option value={m.key}>{m.label}</option>{/each}
        </select>
      </div>
      {#if series.length > 1}
        <TrendChart label="Vývoj: {meta.get(chartKey)?.label}" points={series} xfmt={dm} fmt={(v) => num(v, digits(chartKey))} />
      {:else}
        <p class="muted">Na graf jsou potřeba aspoň dvě měření s touto hodnotou.</p>
      {/if}
    </section>
  {:else}
    <div class="card muted">Zatím žádné měření.</div>
  {/if}

  {#if data.can_write}
    <section class="card">
      <div class="row">
        <h2>Nové měření</h2>
        {#if data.ocr}
          <label class="btn">
            {busy ? 'Čtu obrázek…' : 'Načíst z obrázku protokolu'}
            <input bind:this={fileInput} type="file" accept="image/jpeg,image/png" onchange={importImage} disabled={busy} hidden />
          </label>
        {/if}
      </div>
      <p class="muted small">
        {#if data.ocr}Obrázek protokolu ioi 353 (sken nebo export stránky, JPEG/PNG) vyplní formulář přes OCR; fotku ořízni na stránku. Před uložením hodnoty zkontroluj.{:else}OCR (Tesseract) tu není nainstalované, hodnoty zapiš ručně.{/if}
      </p>
      {#if msg}<p class="notice msg-ok">{msg}</p>{/if}
      {#if warnings.length}
        <ul class="notice warnings">{#each warnings as w (w)}<li>{w}</li>{/each}</ul>
      {/if}
      <form onsubmit={save}>
        <div class="grid">
          <label class="f">Datum<input class="input" type="date" bind:value={f.date} required /></label>
          {#each data.metrics as m (m.key)}
            <label class="f">{m.label}{m.unit ? ` (${m.unit})` : ''}<input class="input" inputmode="decimal" bind:value={f.v[m.key]} /></label>
          {/each}
        </div>
        <div class="row end">
          <label class="f grow">Poznámka<input class="input" bind:value={f.note} maxlength="300" /></label>
          <button class="btn primary">Uložit měření</button>
        </div>
      </form>
      {#if formError}<p class="notice msg-err" role="alert">{formError}</p>{/if}
    </section>
  {/if}

  {#if data.measurements.length}
    <section class="card">
      <h2>Měření</h2>
      <div class="scroll-x">
        <table class="tbl">
          <thead>
            <tr>
              <th>Datum</th>
              {#each cols as m (m.key)}<th class="num" title={m.label}>{m.label}{m.unit ? ` (${m.unit})` : ''}</th>{/each}
              <th></th>
            </tr>
          </thead>
          <tbody>
            {#each data.measurements as x (x.id)}
              <tr>
                <td title={x.note}>{dm(x.date)} {x.date.slice(0, 4)}</td>
                {#each cols as m (m.key)}<td class="num">{fmt(m.key, x.values[m.key])}</td>{/each}
                <td>{#if data.can_write && x.source === 'body'}<button class="link" onclick={() => remove(x)}>Smazat</button>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </section>
  {/if}
{/if}

<style>
  .head {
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
    margin: 0;
  }
  section.card {
    margin-bottom: var(--gap);
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    margin-bottom: 12px;
  }
  .row.end {
    align-items: end;
    margin: 12px 0 0;
  }
  .row select {
    width: auto;
  }
  .grow {
    flex: 1;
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
  .kpi small {
    font-size: 0.875rem;
    font-weight: 400;
    color: var(--text-2);
  }
  .delta {
    font-size: 0.8125rem;
    color: var(--text-2);
  }
  .delta.good {
    color: var(--good, #16a34a);
  }
  .delta.bad {
    color: var(--warn);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: 10px 12px;
  }
  .warnings {
    margin: 0 0 12px;
    padding-left: 28px;
  }
  label.btn {
    cursor: pointer;
  }
  td {
    white-space: nowrap;
  }
</style>

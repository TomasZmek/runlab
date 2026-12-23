<script lang="ts">
  import { get, post, del, upload } from '../lib/api';
  import { num, clock } from '../lib/format';
  import type { Zones, ZoneSet, LactateStep } from '../lib/types';

  type Test = ZoneSet & { valid_from: string };
  type Data = { current: Zones; tests: Test[]; garmin: Test | null; can_write: boolean };
  type Imported = ZoneSet & { valid_from: string | null; warnings: string[] };

  let data = $state<Data | null>(null);
  let error = $state('');
  async function load() {
    try {
      data = await get<Data>('/api/v1/zony');
      error = '';
    } catch (e) {
      error = (e as Error).message;
    }
  }
  load();

  /** Nastavení v Garminu se liší od zón platných dnes (z testu): hodinky pak ukazují jiné zóny než runlab. */
  let garminDiffers = $derived(
    !!data?.garmin && data.current.kind === 'test' && data.garmin.from.some((v, i) => v !== data!.current.bounds[i][0]),
  );

  const colors = ['#94a3b8', '#38bdf8', '#22c55e', '#f59e0b', '#ef4444'];
  const pace = (kmh: number | null) => (kmh ? clock(3600 / kmh) + ' /km' : '');
  const longDate = (iso: string) => new Date(iso + 'T12:00:00').toLocaleDateString('cs-CZ', { day: 'numeric', month: 'long', year: 'numeric' });

  // formulář: čísla jako text, ať jdou nechat prázdná
  type Form = { valid_from: string; from: string[]; max: string; lt1: string; lt2: string; lt1_speed: string; lt2_speed: string; note: string };
  const blank = (): Form => ({ valid_from: '', from: ['', '', '', '', ''], max: '', lt1: '', lt2: '', lt1_speed: '', lt2_speed: '', note: '' });
  let f = $state<Form>(blank());
  /** Údaje z importu, které formulář neukazuje (křivka), uloží se s ním. */
  let extra = $state<{ steps: LactateStep[]; resting_lactate: number | null }>({ steps: [], resting_lactate: null });
  let warnings = $state<string[]>([]);
  let formError = $state('');
  let saving = $state(false);
  let importing = $state(false);
  let fromImport = $state(false);

  const s = (v: number | null | undefined) => (v == null ? '' : String(v));
  const n = (v: string) => (v.trim() === '' ? null : Number(v.replace(',', '.')));

  function fill(z: ZoneSet, validFrom: string) {
    f = {
      valid_from: validFrom,
      from: z.from.map((v) => (v ? String(v) : '')),
      max: s(z.max),
      lt1: s(z.lt1),
      lt2: s(z.lt2),
      lt1_speed: s(z.lt1_speed),
      lt2_speed: s(z.lt2_speed),
      note: z.note,
    };
    extra = { steps: z.steps ?? [], resting_lactate: z.resting_lactate ?? null };
  }

  async function importPdf(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    formError = '';
    importing = true;
    try {
      const r = await upload<Imported>('/api/v1/zony/import', file);
      fill(r, r.valid_from ?? '');
      warnings = r.warnings;
      fromImport = true;
    } catch (err) {
      formError = (err as Error).message;
    } finally {
      importing = false;
    }
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    formError = '';
    saving = true;
    try {
      await post('/api/v1/zony', {
        valid_from: f.valid_from,
        from: f.from.map((v) => n(v) ?? 0),
        max: n(f.max),
        lt1: n(f.lt1),
        lt2: n(f.lt2),
        lt1_speed: n(f.lt1_speed),
        lt2_speed: n(f.lt2_speed),
        note: f.note,
        ...extra,
      });
      f = blank();
      extra = { steps: [], resting_lactate: null };
      warnings = [];
      fromImport = false;
      await load();
    } catch (err) {
      formError = (err as Error).message;
    } finally {
      saving = false;
    }
  }

  async function remove(t: Test) {
    if (!confirm(`Smazat zóny platné od ${longDate(t.valid_from)}?`)) return;
    try {
      await del('/api/v1/zony/' + t.valid_from);
      await load();
    } catch (err) {
      formError = (err as Error).message;
    }
  }

  /** Rozsahy zón sady (horní mez = začátek další zóny − 1). */
  const ranges = (t: ZoneSet) => t.from.map((v, i) => `${v}–${i < 4 ? t.from[i + 1] - 1 : (t.max ?? 'max')}`);
</script>

<header class="head">
  <div>
    <h1>Tepové zóny</h1>
    <p class="muted">Zóny z laktátového testu. Každá aktivita se počítá podle zón platných v její den: čas v zónách v detailu aktivity,
      tempo v aerobním pásmu (Z2) ve Výkonnosti a max. tep pro zátěž v Regeneraci. Bez testu se použije nastavení zón z Garmin Connect (stahuje ho synchronizace), a když ani to není, po 10 % z maximálního tepu.</p>
  </div>
</header>

{#if error}
  <div class="card err">Zóny nejdou načíst: {error}</div>
{:else if !data}
  <div class="card sk" aria-busy="true"></div>
{:else}
  <section class="card">
    <h2>Platí dnes</h2>
    <p class="muted small">{data.current.source}</p>
    <ul class="zl">
      {#each data.current.bounds as [lo, hi], i (i)}
        <li style:--c={colors[i]}>
          <b>Z{i + 1}</b>
          <span class="num">{lo}–{i < 4 && hi ? hi - (data.current.kind !== 'percent' ? 1 : 0) : (hi ?? 'max')}</span>
        </li>
      {/each}
    </ul>
    {#if data.current.lt1 || data.current.lt2}
      <p class="small">
        {#if data.current.lt1}Aerobní práh <b class="num">{data.current.lt1}</b>{/if}
        {#if data.current.lt1 && data.current.lt2} · {/if}
        {#if data.current.lt2}Anaerobní práh <b class="num">{data.current.lt2}</b>{/if}
      </p>
    {/if}
  </section>

  {#if data.garmin}
    <section class="card">
      <h2>Nastavení v Garminu</h2>
      <p class="muted small">Načteno {longDate(data.garmin.valid_from)}{data.garmin.note ? ` · ${data.garmin.note}` : ''}.
        {data.current.kind === 'garmin' ? 'Platí, dokud nezadáš laktátový test.' : ''}</p>
      <ul class="zl">
        {#each ranges(data.garmin) as r, i (i)}<li style:--c={colors[i]}><b>Z{i + 1}</b><span class="num">{r}</span></li>{/each}
      </ul>
      {#if garminDiffers}
        <div class="notice" role="status">Hodinky mají jiné zóny než poslední laktátový test. Runlab počítá podle testu; aby
          sedělo i to, co ukazují hodinky, přepiš je v Garmin Connect v nastavení zón srdečního tepu.</div>
      {/if}
    </section>
  {/if}

  {#if data.can_write}
    <section class="card">
      <div class="formhead">
        <h2>Nový test</h2>
        <label class="btn">
          {importing ? 'Načítám…' : 'Načíst z PDF protokolu'}
          <input type="file" accept="application/pdf,.pdf" onchange={importPdf} disabled={importing} hidden />
        </label>
      </div>
      <p class="muted small">PDF protokol laktátového testu (zatím program VitMed) vyplní formulář; před uložením ho zkontroluj. Jinak hranice opiš ručně.</p>
      {#if fromImport}
        <div class="notice msg-ok" role="status">
          Načteno z PDF{extra.steps.length ? `, ${extra.steps.length} kroků testu` : ''}. Zkontroluj hodnoty a ulož.
          {#each warnings as w (w)}<br />⚠ {w}{/each}
        </div>
      {/if}
      <form onsubmit={save}>
        <div class="form-row">
          <label class="f">Platí od<input class="input" type="date" bind:value={f.valid_from} required /></label>
          <label class="f">Max. tep<input class="input" inputmode="numeric" bind:value={f.max} placeholder="nepovinné" /></label>
        </div>
        <div class="form-row zones-in">
          {#each f.from as _, i (i)}
            <label class="f" style:--c={colors[i]}><span><i></i>Z{i + 1} od</span><input class="input" inputmode="numeric" bind:value={f.from[i]} required /></label>
          {/each}
        </div>
        <div class="form-row">
          <label class="f">Aerobní práh (tep)<input class="input" inputmode="numeric" bind:value={f.lt1} /></label>
          <label class="f">rychlost (km/h)<input class="input" inputmode="decimal" bind:value={f.lt1_speed} /></label>
          <label class="f">Anaerobní práh (tep)<input class="input" inputmode="numeric" bind:value={f.lt2} /></label>
          <label class="f">rychlost (km/h)<input class="input" inputmode="decimal" bind:value={f.lt2_speed} /></label>
        </div>
        <div class="form-row">
          <label class="f grow">Poznámka<input class="input" bind:value={f.note} maxlength="300" placeholder="např. kde test proběhl" /></label>
          <button class="btn primary" disabled={saving}>{saving ? 'Ukládám…' : 'Uložit zóny'}</button>
        </div>
        {#if formError}<p class="msg-err">{formError}</p>{/if}
      </form>
    </section>
  {/if}

  <section>
    <h2>Testy</h2>
    {#if data.tests.length}
      {#each data.tests as t (t.valid_from)}
        <article class="card test">
          <div class="th">
            <div>
              <b>od {longDate(t.valid_from)}</b>
              {#if t.note}<span class="muted"> · {t.note}</span>{/if}
            </div>
            {#if data.can_write}<button class="btn" onclick={() => remove(t)}>Smazat</button>{/if}
          </div>
          <ul class="zl">
            {#each ranges(t) as r, i (i)}<li style:--c={colors[i]}><b>Z{i + 1}</b><span class="num">{r}</span></li>{/each}
          </ul>
          <p class="small">
            {#if t.lt1}Aerobní práh <b class="num">{t.lt1}</b>{#if t.lt1_speed}{' '}při {num(t.lt1_speed, 1)} km/h ({pace(t.lt1_speed)}){/if}{/if}
            {#if t.lt1 && t.lt2}<br />{/if}
            {#if t.lt2}Anaerobní práh <b class="num">{t.lt2}</b>{#if t.lt2_speed}{' '}při {num(t.lt2_speed, 1)} km/h ({pace(t.lt2_speed)}){/if}{/if}
          </p>
          {#if t.steps.length}
            <details>
              <summary class="muted small">Kroky testu ({t.steps.length}){t.resting_lactate ? `, klidový laktát ${num(t.resting_lactate, 2)}` : ''}</summary>
              <div class="scroll-x">
                <table class="tbl">
                  <thead><tr><th>Rychlost</th><th>Tempo</th><th>Tep</th><th>Laktát</th></tr></thead>
                  <tbody>
                    {#each t.steps as st, i (i)}
                      <tr>
                        <td class="num">{st.speed != null ? num(st.speed, 1) + ' km/h' : '–'}</td>
                        <td class="num">{pace(st.speed) || '–'}</td>
                        <td class="num">{st.hr ?? '–'}</td>
                        <td class="num">{st.lactate != null ? num(st.lactate, 2) : '–'}</td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              </div>
            </details>
          {/if}
        </article>
      {/each}
    {:else}
      <p class="muted">Zatím žádný test.</p>
    {/if}
  </section>
{/if}

<style>
  .zl {
    list-style: none;
    margin: 12px 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(5, minmax(0, 1fr));
    gap: 8px;
  }
  .zl li {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--c) 14%, transparent);
    border-left: 4px solid var(--c);
  }
  .zl b {
    font-size: 0.8125rem;
  }
  .formhead,
  .th {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .formhead label {
    cursor: pointer;
  }
  .zones-in {
    display: grid;
    grid-template-columns: repeat(5, minmax(0, 1fr));
  }
  .zones-in i {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--c);
    margin-right: 6px;
  }
  .grow {
    flex: 1;
  }
  .test {
    margin-bottom: var(--gap);
  }
  .test details {
    margin-top: 8px;
  }
  @media (max-width: 640px) {
    .zl,
    .zones-in {
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }
  }
</style>

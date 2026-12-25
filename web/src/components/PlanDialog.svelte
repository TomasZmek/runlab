<script lang="ts">
  import { post, del } from '../lib/api';
  import type { CalPlan, EasyPace } from '../lib/types';
  import { duration, paceSec } from '../lib/format';

  // `plan` = úprava existující položky, jinak nová na den `date`
  let {
    open = $bindable(false),
    plan = null,
    date = '',
    statuses,
    easy = null,
    onsaved,
  }: { open?: boolean; plan?: CalPlan | null; date?: string; statuses: [string, string][]; easy?: EasyPace | null; onsaved: () => void } = $props();

  let dlg: HTMLDialogElement;
  let f = $state({ date: '', text: '', status: 'planned', rpe: '', feeling: '' });
  let error = $state('');
  let busy = $state(false);

  $effect(() => {
    if (!dlg) return;
    if (open && !dlg.open) {
      f = {
        date: date,
        text: plan?.text ?? '',
        status: plan?.status ?? 'planned',
        rpe: plan?.rpe != null ? String(plan.rpe) : '',
        feeling: plan?.feeling ?? '',
      };
      error = '';
      dlg.showModal();
    } else if (!open && dlg.open) dlg.close();
  });

  const editable = $derived(!plan || plan.manual);
  const ps = $derived(plan?.workout?.push ?? null);
  const fmtAt = (s: string | null) => (s ? new Date(s).toLocaleString('cs-CZ', { day: 'numeric', month: 'numeric', hour: '2-digit', minute: '2-digit' }) : '');
  // kroky tréninku: odsazené řádky patří pod opakování nad nimi
  const steps = $derived.by(() => {
    const out: { line: string; sub: string[] }[] = [];
    for (const l of plan?.workout?.lines ?? []) {
      if (l.startsWith('  ') && out.length) out[out.length - 1].sub.push(l.trim());
      else out.push({ line: l, sub: [] });
    }
    return out;
  });

  async function save(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = '';
    try {
      const body: Record<string, string> = { status: f.status, rpe: f.rpe, feeling: f.feeling };
      if (editable) Object.assign(body, { date: f.date, text: f.text });
      if (plan) await post('/api/v1/plan/' + encodeURIComponent(plan.id), body);
      else await post('/api/v1/plan', body);
      open = false;
      onsaved();
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  async function remove() {
    if (!plan || !confirm('Smazat tuto položku plánu?')) return;
    busy = true;
    try {
      await del('/api/v1/plan/' + encodeURIComponent(plan.id));
      open = false;
      onsaved();
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }
</script>

<dialog bind:this={dlg} onclose={() => (open = false)} aria-labelledby="pd-title">
  <form onsubmit={save}>
    <h2 id="pd-title">{plan ? 'Trénink' : 'Nový trénink'}</h2>
    {#if editable}
      <label>Den<input type="date" bind:value={f.date} required /></label>
      <label>Trénink<textarea rows="3" bind:value={f.text} required placeholder="např. 10 km klus, 6×400 m"></textarea></label>
    {:else}
      <p class="text">{plan?.text}</p>
      <p class="muted small">Položka je z importu plánu, text a den se mění v tabulce trenéra.</p>
    {/if}
    {#if plan?.workout}
      <section class="wo" aria-label="Trénink do hodinek">
        {#if plan.workout.status === 'ok'}
          <h3>
            {plan.workout.name}{#if plan.workout.km}<span class="muted">&nbsp;· cca {plan.workout.km.toLocaleString('cs-CZ')} km</span>{/if}{#if plan.workout.min}<span class="muted">&nbsp;· cca {duration(plan.workout.min * 60)}</span>{/if}
          </h3>
          {#if easy}<p class="muted small">Odhad s volným tempem {paceSec(easy.sec_per_km)}/km ({easy.source}).</p>{/if}
          {#if ps}
            <p class={['push', ps.state]}>
              {#if ps.state === 'sent'}✓ V hodinkách (odesláno {fmtAt(ps.at)})
              {:else if ps.state === 'failed'}⚠ Odeslání se nepovedlo: {ps.note}
              {:else}Do hodinek zatím neposláno ({ps.note}){/if}
            </p>
          {/if}
          <ol>
            {#each steps as s, i (i)}
              <li>
                {s.line}
                {#if s.sub.length}<ul>{#each s.sub as x, j (j)}<li>{x}</li>{/each}</ul>{/if}
              </li>
            {/each}
          </ol>
        {:else}
          <p class="warn">⚠ Ke kontrole: {plan.workout.reason}</p>
          <p class="small muted">Runlab tenhle zápis nepřevede na kroky, do hodinek ho nepošle.</p>
        {/if}
      </section>
    {/if}
    <div class="row">
      <label>Stav
        <select bind:value={f.status}>
          {#each statuses as [k, l] (k)}<option value={k}>{l}</option>{/each}
        </select>
      </label>
      <label>RPE (1–10)<input type="number" min="1" max="10" step="1" bind:value={f.rpe} inputmode="numeric" /></label>
    </div>
    <label>Pocity<textarea rows="2" bind:value={f.feeling} placeholder="jak se běželo"></textarea></label>
    {#if plan?.activity}
      <p class="small muted">Aktivita {plan.auto ? 'spárovaná automaticky podle dne a typu' : 'propojená ručně'}.</p>
    {/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <div class="actions">
      {#if plan?.manual}<button type="button" class="btn btn-danger" onclick={remove} disabled={busy}>Smazat</button>{/if}
      <span class="sp"></span>
      <button type="button" class="btn" onclick={() => (open = false)}>Zrušit</button>
      <button class="btn btn-primary" disabled={busy}>Uložit</button>
    </div>
  </form>
</dialog>

<style>
  dialog {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    padding: 24px;
    width: min(480px, calc(100vw - 32px));
    box-shadow: 0 20px 50px rgb(0 0 0 / 0.25);
  }
  dialog::backdrop {
    background: rgb(15 23 42 / 0.45);
  }
  h2 {
    margin: 0 0 16px;
    font-size: 1.125rem;
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 0.8125rem;
    color: var(--text-2);
    flex: 1;
  }
  input,
  select,
  textarea {
    font: inherit;
    font-size: 0.9375rem;
    padding: 8px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text);
  }
  textarea {
    resize: vertical;
  }
  .row {
    display: flex;
    gap: 12px;
  }
  .wo {
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    padding: 8px 12px;
    font-size: 0.8125rem;
  }
  .wo h3 {
    margin: 0 0 4px;
    font-size: 0.875rem;
  }
  .wo ol {
    margin: 0;
    padding-left: 20px;
  }
  .wo ul {
    margin: 0;
    padding-left: 18px;
    list-style: circle;
  }
  .push {
    margin: 0 0 4px;
    color: var(--text-2);
  }
  .push.sent {
    color: var(--ok);
  }
  .push.failed {
    color: var(--warn);
  }
  .wo .warn {
    margin: 0;
    color: var(--warn);
  }
  .text {
    margin: 0;
    font-weight: 600;
  }
  .small {
    font-size: 0.8125rem;
    margin: 0;
  }
  .err {
    color: var(--bad);
    margin: 0;
  }
  .actions {
    display: flex;
    gap: 8px;
    margin-top: 4px;
  }
  .sp {
    flex: 1;
  }
</style>

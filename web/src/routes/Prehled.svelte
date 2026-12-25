<script lang="ts">
  import { link } from '../lib/router.svelte';
  import { get, post, type Me } from '../lib/api';
  import type { Overview, Day } from '../lib/types';
  import { num, km, pace, duration, dayShort, when, plural, change, clock } from '../lib/format';
  import VolumeChart from '../components/VolumeChart.svelte';

  let { me }: { me: Me } = $props();
  let data = $state<Overview | null>(null);
  let error = $state('');
  let syncing = $state(false);
  let msg = $state('');

  async function load() {
    try {
      data = await get<Overview>('/api/v1/prehled');
      error = '';
    } catch (e) {
      error = (e as Error).message;
    }
  }
  load();

  async function sync() {
    syncing = true;
    msg = '';
    try {
      await post('/sync');
      msg = 'Synchronizace proběhla.';
      await load();
    } catch (e) {
      msg = 'Synchronizace selhala: ' + (e as Error).message;
    } finally {
      syncing = false;
    }
  }

  const todayLabel = new Intl.DateTimeFormat('cs-CZ', { weekday: 'long', day: 'numeric', month: 'long' }).format(new Date());

  const todayDay = $derived(data?.week.days.find((d) => d.date === data?.today));
  const hrvChange = $derived(data ? change(data.health.hrv.avg7, data.health.hrv.avg28) : null);
  const rhrDiff = $derived(data?.health.rhr.avg7 != null && data.health.rhr.avg28 != null ? data.health.rhr.avg7 - data.health.rhr.avg28 : null);
  const movingDiff = $derived(data ? data.week.moving_s - data.week.prev_moving_s : 0);
  const donePct = $derived(data && data.week.planned ? Math.min(100, (data.week.done / data.week.planned) * 100) : 0);

  type DayState = 'today' | 'done' | 'missed' | 'rest' | 'planned' | 'free';
  function dayState(d: Day): DayState {
    if (!data) return 'free';
    if (d.date === data.today) return 'today';
    const real = d.plans.filter((p) => p.kind !== 'rest');
    if (!d.plans.length) return d.extra.length ? 'done' : 'free';
    if (!real.length) return 'rest';
    if (real.every((p) => p.activity || p.status === 'done')) return 'done';
    return d.date < data.today ? 'missed' : 'planned';
  }

  function dayResult(d: Day): string {
    const st = dayState(d);
    const kms = [...d.plans.map((p) => p.activity?.km), ...d.extra.map((a) => a.km)].filter((v): v is number => v != null);
    const total = kms.reduce((a, b) => a + b, 0);
    if (st === 'done' || (st === 'today' && kms.length)) return total ? `${num(total, 1)} km` : 'splněno';
    return { today: 'dnes', missed: 'nesplněno', rest: 'volno', planned: 'naplánováno', free: '', done: '' }[st];
  }

  const typeLabel: Record<string, string> = {
    running: 'Běh',
    trail_running: 'Trail',
    treadmill_running: 'Pás',
    cycling: 'Kolo',
    swimming: 'Plavání',
    strength_training: 'Posilování',
    walking: 'Chůze',
    hiking: 'Turistika',
  };
</script>

<header class="top">
  <div>
    <div class="muted date">{todayLabel}</div>
    <h1>Přehled</h1>
  </div>
  {#if me.can.sync}
    <button class="btn" onclick={sync} disabled={syncing}>{syncing ? 'Synchronizuji…' : 'Synchronizovat'}</button>
  {/if}
</header>
{#if msg}<p class="msg" role="status">{msg}</p>{/if}

{#snippet watchCard(w: Overview['watch'])}
  <section class="card" aria-label="Do hodinek">
    <div class="sec-head">
      <h2>Do hodinek</h2>
      <a href={`/app/kalendar?mesic=${w.from.slice(0, 7)}`} class="more" onclick={link}>Kalendář</a>
    </div>
    <p class="w-sum">
      Příštích 14 dní: {w.runs}
      {plural(w.runs, ['běh', 'běhy', 'běhů'])}, v hodinkách <b class="num">{w.sent}</b>{#if w.pending}, nasucho připraveno
        <b class="num">{w.pending}</b>{/if}{#if w.issues.length}, ke kontrole <b class="num warn">{w.issues.length}</b>{/if}
    </p>
    {#if w.pending && !w.sent}
      <p class="muted">Odesílání běží nasucho: runlab jen ukazuje, co by poslal. Zapisovat začne s <code>GARMIN_PUSH=zapisovat</code>.</p>
    {/if}
    {#if w.issues.length}
      <ul class="w-issues">
        {#each w.issues as i (i.plan_id)}
          <li>
            <a href={`/app/kalendar?mesic=${i.date.slice(0, 7)}`} onclick={link}>
              <span class="w-date">{dayShort(i.date)}</span>
              <span class="w-text">{i.text}</span>
              <span class={['w-why', i.kind]}>{i.kind === 'failed' ? 'nepovedlo se odeslat' : 'ke kontrole'}{i.reason ? `: ${i.reason}` : ''}</span>
            </a>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="ok">Všechny tréninky z plánu jsou převedené{w.sent ? ' a v hodinkách' : ''}.</p>
    {/if}
  </section>
{/snippet}

{#if error}
  <div class="card" role="alert">Přehled se nepodařilo načíst: {error}</div>
{:else if !data}
  <div class="skeleton" aria-busy="true" aria-label="Načítám přehled">
    <div class="sk hero-sk"></div>
    <div class="kpis">{#each [1, 2, 3, 4] as i (i)}<div class="sk kpi-sk"></div>{/each}</div>
  </div>
{:else}
  <div class="stack">
    <section class="hero" aria-label="Dnes">
      <div class="hero-main">
        <span class="label hero-label">Dnes v plánu</span>
        {#if todayDay?.plans.length}
          {#each todayDay.plans as p (p.id)}
            <span class="hero-title num">{p.text}</span>
            {#if p.activity}<span class="hero-sub">Hotovo: {p.activity.name}{p.activity.km ? ` · ${num(p.activity.km, 1)} km` : ''}</span>{/if}
          {/each}
        {:else}
          <span class="hero-title num">Nic v plánu</span>
          <span class="hero-sub">Volný den, nebo plán ještě není v kalendáři.</span>
        {/if}
      </div>
      <div class="hero-stats">
        {#if data.health.hrv.last != null}
          <div>
            <span class="hs-label">HRV (7 dní)</span>
            <span class="hs-value num"
              >{num(data.health.hrv.avg7 ?? data.health.hrv.last)} ms
              {#if hrvChange != null}<small class={hrvChange >= -5 ? 'good' : 'low'}>{hrvChange >= 0 ? '+' : ''}{num(hrvChange)} %</small>{/if}</span
            >
          </div>
        {/if}
        {#if data.health.rhr.last != null}
          <div>
            <span class="hs-label">Klidový tep</span>
            <span class="hs-value num"
              >{num(data.health.rhr.last)}
              {#if rhrDiff != null && Math.abs(rhrDiff) >= 1}<small class={rhrDiff < 3 ? 'good' : 'low'}>{rhrDiff > 0 ? '+' : ''}{num(rhrDiff)}</small>{/if}</span
            >
          </div>
        {/if}
        {#if data.health.sleep_s.last != null}
          <div>
            <span class="hs-label">Spánek</span>
            <span class="hs-value num">{duration(data.health.sleep_s.last)}</span>
          </div>
        {/if}
      </div>
    </section>

    <section class="kpis" aria-label="Klíčová čísla">
      <div class="card kpi">
        <span class="k-label">Tento týden</span>
        <span class="k-value num">{num(data.week.km, 1)} <small>km</small></span>
        {#if data.week.planned}
          <div class="bar" aria-hidden="true"><div style:width={`${donePct}%`}></div></div>
          <span class="k-note">splněno {data.week.done} z {data.week.planned} {plural(data.week.planned, ['tréninku', 'tréninků', 'tréninků'])}</span>
        {:else}
          <span class="k-note">bez plánu na tento týden</span>
        {/if}
      </div>
      <div class="card kpi">
        <span class="k-label">Čas v pohybu</span>
        <span class="k-value num">{duration(data.week.moving_s)}</span>
        <span class="k-note"
          >{#if Math.abs(movingDiff) < 60}stejně jako minulý týden{:else}o {duration(Math.abs(movingDiff))}
            {movingDiff > 0 ? 'víc' : 'míň'} než minulý týden do dneška{/if}</span
        >
      </div>
      {#each data.cards as c (c.module + c.title)}
        <a class="card kpi link" href={c.href || undefined}>
          <span class="k-label">{c.title}</span>
          <span class="k-value num">{c.value} {#if c.unit}<small>{c.unit}</small>{/if}</span>
          <span class={['k-note', c.tone]}>{c.note}</span>
        </a>
      {/each}
      {#if data.next_race}
        {const r = $derived(data.next_race)}
        <a class="card kpi link" href="/app/zavody" onclick={link}>
          <span class="k-label">{r.name}</span>
          <span class="k-value num">{r.days} <small>{plural(r.days, ['den', 'dny', 'dní'])}</small></span>
          <span class="k-note"
            >{r.distance_m ? `${km(r.distance_m, 1)} km` : ''}{r.goal_time_s ? ` · cíl ${clock(r.goal_time_s)}` : ''}{r.goal_time_s && r.distance_m
              ? ` · ${pace(r.distance_m / r.goal_time_s)} /km`
              : ''}</span
          >
        </a>
      {/if}
    </section>

    <section class="card" aria-label="Týden">
      <div class="sec-head">
        <h2>Plán a skutečnost</h2>
        <a href="/app/kalendar" class="more" onclick={link}>Kalendář</a>
      </div>
      <div class="week">
        {#each data.week.days as d (d.date)}
          <div class={['day', dayState(d)]}>
            <span class="d-name">{dayShort(d.date)}</span>
            {#each d.plans as p (p.id)}<span class="d-plan">{p.text}</span>{/each}
            {#each d.extra as a (a.id)}<span class="d-plan extra">{a.name || 'Aktivita'}</span>{/each}
            {#if !d.plans.length && !d.extra.length}<span class="d-plan muted">–</span>{/if}
            <span class="d-result num">{dayResult(d)}</span>
          </div>
        {/each}
      </div>
    </section>

    {#if data.watch.runs}
      {@render watchCard(data.watch)}
    {/if}

    <section class="card" aria-label="Objem">
      {#if data.volume.length}
        <VolumeChart weeks={data.volume} />
      {:else}
        <h2>Kilometry po týdnech</h2>
        <p class="muted">Zatím žádné běhy. Klikni na Synchronizovat.</p>
      {/if}
    </section>

    <section class="card list" aria-label="Poslední aktivity">
      <div class="sec-head pad">
        <h2>Poslední aktivity</h2>
        <a href="/app/aktivity" class="more" onclick={link}>Všechny aktivity</a>
      </div>
      {#each data.recent as a (a.id)}
        <a class="act" href={`/app/aktivity/${encodeURIComponent(a.id)}`} onclick={link}>
          <span class="ico" aria-hidden="true"
            ><svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"
              ><circle cx="14" cy="4" r="2"></circle><path d="M8 21l3-6 3 3 2 5M6 12l3-4 4 1 3 3"></path></svg
            ></span
          >
          <span class="a-main">
            <span class="a-name">{a.name || typeLabel[a.type] || 'Aktivita'}</span>
            <span class="muted a-when">{when(a.start)} · {typeLabel[a.type] ?? a.type}</span>
          </span>
          <span class="a-stats">
            <span><b class="num">{km(a.distance_m, 1)}</b><small>km</small></span>
            <span><b class="num">{a.type.includes('running') ? pace(a.avg_speed) : clock(a.duration_s)}</b><small>{a.type.includes('running') ? '/km' : 'čas'}</small></span>
            <span><b class="num">{num(a.avg_hr)}</b><small>tep</small></span>
            <span class="a-plan"><b class={a.plan ? 'ok' : 'muted'}>{a.plan ? 'podle plánu' : 'mimo plán'}</b><small>{a.plan ?? ''}</small></span>
          </span>
        </a>
      {:else}
        <p class="muted pad">Zatím žádné aktivity.</p>
      {/each}
    </section>
  </div>
{/if}

<style>
  .top {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 20px;
  }
  .date::first-letter {
    text-transform: uppercase;
  }
  .msg {
    margin: -8px 0 16px;
    color: var(--text-2);
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }

  .hero {
    background: var(--hero-bg);
    color: var(--hero-text);
    border-radius: 20px;
    padding: 24px 28px;
    display: flex;
    flex-wrap: wrap;
    gap: 20px 40px;
    align-items: center;
    justify-content: space-between;
  }
  .hero-main {
    display: flex;
    flex-direction: column;
    gap: 6px;
    flex: 1 1 320px;
  }
  .hero-label {
    color: #fdba74;
  }
  .hero-title {
    font-size: 26px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }
  .hero-sub {
    color: #cbd5e1;
  }
  .hero-stats {
    display: flex;
    gap: 28px;
    flex-wrap: wrap;
  }
  .hero-stats div {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .hs-label {
    font-size: 13px;
    color: var(--hero-muted);
  }
  .hs-value {
    font-size: 22px;
    font-weight: 600;
  }
  .hs-value small {
    font-size: 14px;
  }
  .good {
    color: #86efac;
  }
  .low {
    color: #fca5a5;
  }

  .kpis {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: 16px;
  }
  .kpi {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 18px 20px;
    color: var(--text);
    text-decoration: none;
  }
  .kpi.link:hover {
    border-color: var(--accent-faint);
  }
  .k-label {
    font-size: 13px;
    color: var(--muted);
  }
  .k-value {
    font-size: 30px;
    font-weight: 600;
    line-height: 1.1;
  }
  .k-value small {
    font-size: 16px;
    color: var(--muted);
    font-weight: 500;
  }
  .k-note {
    font-size: 13px;
    color: var(--text-2);
  }
  .k-note.ok {
    color: var(--ok);
    font-weight: 600;
  }
  .k-note.warn {
    color: var(--warn);
    font-weight: 600;
  }
  .k-note.bad {
    color: var(--bad);
    font-weight: 600;
  }
  .bar {
    height: 8px;
    border-radius: 4px;
    background: var(--line-soft);
  }
  .bar div {
    height: 8px;
    border-radius: 4px;
    background: var(--accent);
  }

  .sec-head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 12px;
    margin-bottom: 14px;
  }
  .sec-head.pad {
    padding: 12px 12px 0;
    margin-bottom: 6px;
  }
  .more {
    font-size: 14px;
    font-weight: 500;
  }

  .week {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(118px, 1fr));
    gap: 10px;
  }
  .day {
    border-radius: 12px;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-height: 108px;
    border: 1px solid var(--line);
    background: var(--surface);
  }
  .d-name {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-2);
  }
  .d-plan {
    font-size: 13px;
    line-height: 1.35;
  }
  .d-plan.extra {
    color: var(--text-2);
    font-style: italic;
  }
  .d-result {
    margin-top: auto;
    font-size: 13px;
    font-weight: 600;
    color: var(--muted);
  }
  .day.done {
    background: var(--accent-soft);
    border-color: var(--accent-faint);
  }
  .day.done .d-result {
    color: var(--accent-strong);
  }
  .day.today {
    background: var(--info-soft);
    border-color: var(--info);
  }
  .day.today .d-result,
  .day.planned .d-result {
    color: var(--info);
  }
  .day.missed .d-result {
    color: var(--warn);
  }
  .day.rest,
  .day.free {
    background: var(--surface-2);
  }

  .w-sum {
    margin: 0 0 8px;
  }
  .w-sum .warn,
  .w-why.failed {
    color: var(--warn);
  }
  .w-issues {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .w-issues a {
    display: grid;
    grid-template-columns: 6.5em 1fr;
    gap: 2px 12px;
    padding: 8px 0;
    border-top: 1px solid var(--line);
    color: inherit;
    text-decoration: none;
  }
  .w-date {
    color: var(--text-2);
  }
  .w-why {
    grid-column: 2;
    color: var(--text-2);
    font-size: 0.9em;
  }
  .ok {
    color: var(--ok);
    margin: 0;
  }
  .list {
    padding: 8px 8px 12px;
  }
  .pad {
    padding-left: 12px;
    padding-right: 12px;
  }
  .act {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px 24px;
    padding: 12px;
    border-radius: 12px;
    color: var(--text);
    text-decoration: none;
  }
  .act:hover {
    background: var(--surface-2);
  }
  .ico {
    width: 44px;
    height: 44px;
    border-radius: 12px;
    background: var(--accent-soft);
    color: var(--accent-strong);
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .a-main {
    display: flex;
    flex-direction: column;
    gap: 2px;
    flex: 1 1 200px;
    min-width: 0;
  }
  .a-name {
    font-size: 15px;
    font-weight: 600;
  }
  .a-when {
    font-size: 13px;
  }
  .a-stats {
    display: flex;
    gap: 24px;
    flex-wrap: wrap;
  }
  .a-stats > span {
    display: flex;
    flex-direction: column;
    min-width: 44px;
  }
  .a-stats b {
    font-size: 17px;
    font-weight: 600;
  }
  .a-stats small {
    font-size: 12px;
    color: var(--muted);
  }
  .a-plan {
    min-width: 120px !important;
    max-width: 180px;
  }
  .a-plan b {
    font-size: 13px !important;
  }
  .a-plan small {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .ok {
    color: var(--ok);
  }
  @media (max-width: 600px) {
    .hero-stats {
      display: grid;
      grid-template-columns: repeat(3, minmax(0, 1fr));
      gap: 12px;
      width: 100%;
    }
    .hs-value {
      font-size: 18px;
    }
    .kpis {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 10px;
    }
    .kpi {
      padding: 14px 16px;
      gap: 4px;
    }
    .k-value {
      font-size: 24px;
    }
    .week {
      grid-template-columns: minmax(0, 1fr);
      gap: 6px;
    }
    .day {
      min-height: 0;
      display: grid;
      grid-template-columns: 4.2em minmax(0, 1fr) auto;
      align-items: baseline;
      gap: 2px 10px;
      padding: 10px 12px;
    }
    .day .d-plan {
      grid-column: 2;
    }
    .d-result {
      grid-column: 3;
      grid-row: 1;
      margin-top: 0;
    }
    .act {
      gap: 8px 14px;
    }
    .a-main {
      flex-basis: calc(100% - 60px);
    }
    .a-stats {
      gap: 18px;
      padding-left: 58px;
    }
    .a-plan small {
      display: none;
    }
    .a-plan {
      min-width: 0 !important;
    }
  }

  .skeleton {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  .sk {
    background: var(--line-soft);
    border-radius: var(--radius);
    animation: pulse 1.4s ease-in-out infinite;
  }
  .hero-sk {
    height: 120px;
  }
  .kpi-sk {
    height: 118px;
  }
  @keyframes pulse {
    50% {
      opacity: 0.5;
    }
  }
</style>

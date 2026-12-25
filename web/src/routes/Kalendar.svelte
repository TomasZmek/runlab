<script lang="ts">
  import { get, post, del } from '../lib/api';
  import { route, navigate, link } from '../lib/router.svelte';
  import { num, plural } from '../lib/format';
  import { icons } from '../lib/activity';
  import type { CalMonth, CalPlan } from '../lib/types';
  import PlanDialog from '../components/PlanDialog.svelte';

  const mesic = $derived(new URLSearchParams(route.search).get('mesic') ?? '');
  let data = $state<CalMonth | null>(null);
  /** Hodinky: ciferník s řemínkem. */
  const watchIcon = 'M9 2h6l1 4H8zM8 18h8l-1 4H9zM8 6h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2zM12 9.5V12l1.5 1.5';
  /** Nadcházející tréninky, které podle kalendáře Garminu v hodinkách chybí. */
  const missing = $derived(
    (data?.weeks ?? []).flatMap((w) => w.days.flatMap((d) => d.plans.filter((p) => p.in_watch === false).map((p) => ({ date: d.date, text: p.text })))),
  );
  let error = $state('');
  let reload = $state(0);

  $effect(() => {
    const m = mesic;
    void reload;
    let stale = false;
    get<CalMonth>('/api/v1/kalendar' + (m ? '?mesic=' + m : ''))
      .then((d) => !stale && ((data = d), (error = '')))
      .catch((e) => !stale && (error = String(e.message ?? e)));
    return () => (stale = true);
  });

  const go = (m: string) => navigate('/kalendar?mesic=' + m, { replace: true, scroll: false });
  const title = $derived.by(() => {
    if (!data) return '';
    const [y, m] = data.month.split('-').map(Number);
    const s = new Date(y, m - 1, 1).toLocaleDateString('cs-CZ', { month: 'long', year: 'numeric' });
    return s.charAt(0).toUpperCase() + s.slice(1);
  });

  // dialog plánu
  let dlgOpen = $state(false);
  let dlgPlan = $state<CalPlan | null>(null);
  let dlgDate = $state('');
  function openPlan(p: CalPlan | null, date: string) {
    if (!data?.can_write) return;
    dlgPlan = p;
    dlgDate = date;
    dlgOpen = true;
  }

  // blokace
  let blk = $state({ start_date: '', end_date: '', kind: 'vacation', note: '' });
  let blkError = $state('');
  async function addBlock(e: SubmitEvent) {
    e.preventDefault();
    blkError = '';
    try {
      await post('/api/v1/kalendar/blokace', blk);
      blk = { start_date: '', end_date: '', kind: 'vacation', note: '' };
      reload++;
    } catch (err) {
      blkError = (err as Error).message;
    }
  }
  async function removeBlock(id: string) {
    if (!confirm('Smazat blokaci?')) return;
    try {
      await del('/api/v1/kalendar/blokace/' + encodeURIComponent(id));
      reload++;
    } catch (err) {
      blkError = (err as Error).message;
    }
  }

  const stateLabel: Record<string, string> = {
    done: 'splněno',
    missed: 'bez aktivity',
    skipped: 'vynecháno',
    rest: 'volno',
    planned: 'naplánováno',
  };
  const dayNum = (d: string) => Number(d.slice(8));
  const fmtDate = (d: string) => `${dayNum(d)}. ${Number(d.slice(5, 7))}.`;
  const dayName = (d: string) => new Date(d + 'T12:00:00').toLocaleDateString('cs-CZ', { weekday: 'long', day: 'numeric', month: 'numeric' });
  const weekdays = ['Po', 'Út', 'St', 'Čt', 'Pá', 'So', 'Ne'];
</script>

<header class="head">
  <div>
    <h1>{title || 'Kalendář'}</h1>
    {#if data}
      <p class="muted">
        {num(data.km, 0)} km běhu · splněno {data.done} z {data.planned}
        {plural(data.planned, ['tréninku', 'tréninků', 'tréninků'])}
      </p>
    {/if}
  </div>
  {#if data}
    <nav class="nav" aria-label="Měsíc">
      <button class="btn" onclick={() => go(data!.prev)} aria-label="Předchozí měsíc">←</button>
      <button class="btn" onclick={() => navigate('/kalendar', { replace: true, scroll: false })}>Dnes</button>
      <button class="btn" onclick={() => go(data!.next)} aria-label="Další měsíc">→</button>
    </nav>
  {/if}
</header>

{#if error}
  <div class="card err">Kalendář se nepodařilo načíst: {error}</div>
{:else if !data}
  <div class="card sk" aria-busy="true"></div>
{:else}
  {#if missing.length}
    <div class="notice watchwarn" role="status">
      <b>{missing.length === 1 ? '1 trénink' : missing.length < 5 ? `${missing.length} tréninky` : `${missing.length} tréninků`} v příštích dvou týdnech
        {missing.length === 1 ? 'není' : 'nejsou'} v hodinkách:</b>
      {missing.map((m) => `${fmtDate(m.date)} ${m.text}`).join(' · ')}
    </div>
  {/if}
  <div class="card cal">
    <div class="grid hdr" aria-hidden="true">
      {#each weekdays as w (w)}<div>{w}</div>{/each}
      <div class="wkh">Týden</div>
    </div>
    {#each data.weeks as w (w.week)}
      <div class={['grid week', { empty: !w.planned && !w.km }]}>
        {#each w.days as d (d.date)}
          <div
            class={['day', { out: !d.in_month, today: d.date === data.today, blk: !!d.block, past: d.date < data.today }]}
            aria-label={dayName(d.date)}
          >
            <div class="dh">
              <span class="dn"><span class="num">{dayNum(d.date)}</span><span class="mob">{dayName(d.date)}</span></span>
              {#if data.can_write}
                <button class="add" title="Přidat trénink" aria-label="Přidat trénink na {fmtDate(d.date)}" onclick={() => openPlan(null, d.date)}>+</button>
              {/if}
            </div>
            {#if d.block}<div class="bl">{d.block.label}</div>{/if}
            {#each d.races as r (r)}<div class="race">🏁 {r}</div>{/each}
            {#each d.plans as p (p.id)}
              <div class={['pc', p.state, { nowatch: p.in_watch === false }]}>
                <button
                  class="plan"
                  title="{stateLabel[p.state]}{p.in_watch === false ? ' · není v hodinkách' : ''}{p.feeling ? ' · ' + p.feeling : ''}"
                  onclick={() => openPlan(p, d.date)}
                  disabled={!data.can_write}
                >
                  <i aria-hidden="true"></i><span>{p.text}</span>
                  <span class="sr-only">({stateLabel[p.state]}{p.in_watch === false ? ', není v hodinkách' : ''})</span>
                </button>
                {#if p.watch || p.act || (p.workout?.status === 'review' && p.state === 'planned')}
                  <div class="pf">
                    {#if p.workout?.status === 'review' && p.state === 'planned' && !p.watch}
                      <span class="rv" title="Ke kontrole: {p.workout.reason}">⚠<span aria-hidden="true">ke kontrole</span><span class="sr-only">Trénink nejde převést: {p.workout.reason}</span></span>
                    {/if}
                    {#if p.watch}
                      <span class="pw" title="V hodinkách: {p.watch.name}">
                        <svg viewBox="0 0 24 24" aria-hidden="true"><path d={watchIcon} /></svg>{#if !p.act}<span aria-hidden="true">v hodinkách</span>{/if}<span class="sr-only">V hodinkách: {p.watch.name}</span>
                      </span>
                    {/if}
                    {#if p.act}
                      <a class={['act', p.act.group]} href="/app/aktivity/{encodeURIComponent(p.act.id)}" onclick={link} title="Splněno: {p.act.name}">
                        <svg viewBox="0 0 24 24" aria-hidden="true"><path d={icons[p.act.group]} /></svg>
                        {p.act.km ? num(p.act.km, 1) + ' km' : p.act.name}
                      </a>
                    {/if}
                  </div>
                {/if}
              </div>
            {/each}
            {#each d.watch as wt, i (i)}
              <div class="watch" title="V kalendáři Garminu: {wt.name}">
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d={watchIcon} /></svg>
                <span class="sr-only">V hodinkách:</span><span class="wn">{wt.name}</span>
              </div>
            {/each}
            {#each d.acts as a (a.id)}
              <a class={['act', a.group, { paired: a.paired }]} href="/app/aktivity/{encodeURIComponent(a.id)}" onclick={link} title={a.name}>
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d={icons[a.group]} /></svg>
                {a.km ? num(a.km, 1) + ' km' : a.name}
              </a>
            {/each}
          </div>
        {/each}
        <div class="wk">
          <b>{num(w.km, 1)}<small> km</small></b>
          {#if w.plan_km > 0}<small class="plan-km" title="Plánované km podle převedených tréninků (odhad)">plán<br />cca {num(w.plan_km, 0)} km</small>{/if}
          {#if w.planned}
            <span class="ring" style:--p={w.done / w.planned} title="Splněno {w.done} z {w.planned}">{w.done}/{w.planned}</span>
          {/if}
        </div>
      </div>
    {/each}
  </div>

  <ul class="legend muted" aria-label="Legenda">
    <li><i class="done"></i>splněno</li>
    <li><i class="missed"></i>minulý trénink bez aktivity</li>
    <li><i class="skipped"></i>vynecháno</li>
    <li><i class="planned"></i>naplánováno</li>
    <li><i class="rest"></i>volno</li>
    {#if data.watch_synced}
      <li><svg class="lw" viewBox="0 0 24 24" aria-hidden="true"><path d={watchIcon} /></svg>v hodinkách (kalendář Garminu)</li>
      <li><i class="nowatch-l"></i>v příštích dvou týdnech, ale v hodinkách chybí</li>
    {/if}
  </ul>

  <section class="card blocks">
    <h2>Blokace</h2>
    <p class="muted small">Dovolená, služebka nebo nemoc. Dny v blokaci se v kalendáři zvýrazní.</p>
    {#if data.blocks.length}
      <ul>
        {#each data.blocks as b (b.id)}
          <li>
            <span class="pill">{b.label}</span>
            <span>{fmtDate(b.start)} – {fmtDate(b.end)}</span>
            {#if b.note}<span class="muted">{b.note}</span>{/if}
            {#if data.can_write && b.manual}<button class="link" onclick={() => removeBlock(b.id)}>Smazat</button>{/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if data.can_write}
      <form class="bform" onsubmit={addBlock}>
        <label>Od<input type="date" bind:value={blk.start_date} required /></label>
        <label>Do<input type="date" bind:value={blk.end_date} required /></label>
        <label>Druh
          <select bind:value={blk.kind}>{#each data.block_kinds as [k, l] (k)}<option value={k}>{l}</option>{/each}</select>
        </label>
        <label class="grow">Poznámka<input bind:value={blk.note} maxlength="500" /></label>
        <button class="btn">Přidat blokaci</button>
      </form>
      {#if blkError}<p class="err" role="alert">{blkError}</p>{/if}
    {/if}
  </section>

  <PlanDialog bind:open={dlgOpen} plan={dlgPlan} date={dlgDate} statuses={data.plan_status} easy={data.easy_pace} onsaved={() => reload++} />
{/if}

<style>
  .head {
    display: flex;
    justify-content: space-between;
    align-items: end;
    gap: 16px;
    flex-wrap: wrap;
    margin-bottom: 16px;
  }
  h1 {
    margin: 0 0 4px;
  }
  .head p {
    margin: 0;
  }
  .nav {
    display: flex;
    gap: 8px;
  }
  .cal {
    padding: 0;
    overflow: hidden;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr)) 84px;
  }
  .hdr div {
    padding: 10px 10px 8px;
    font-size: 0.75rem;
    font-weight: 600;
    color: var(--muted);
    text-transform: uppercase;
    letter-spacing: 0.06em;
    border-bottom: 1px solid var(--line);
  }
  .hdr .wkh {
    text-align: right;
  }
  .week + .week {
    border-top: 1px solid var(--line-soft);
  }
  .day {
    min-height: 108px;
    padding: 6px 6px 8px;
    border-left: 1px solid var(--line-soft);
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }
  .day:first-child {
    border-left: 0;
  }
  .day.out {
    background: var(--surface-2);
  }
  .day.out > :not(.dh) {
    opacity: 0.55;
  }
  .day.blk {
    background: repeating-linear-gradient(135deg, var(--surface), var(--surface) 8px, var(--line-soft) 8px, var(--line-soft) 16px);
  }
  .dh {
    display: flex;
    justify-content: space-between;
    align-items: center;
    height: 24px;
  }
  .dn {
    font-family: var(--font-num);
    font-size: 0.8125rem;
    color: var(--muted);
    padding: 0 4px;
  }
  .today .dn {
    background: var(--accent);
    color: #fff;
    border-radius: 999px;
    min-width: 24px;
    text-align: center;
    font-weight: 600;
  }
  .mob {
    display: none;
  }
  .add {
    border: 0;
    background: none;
    color: var(--muted);
    font-size: 1.1rem;
    line-height: 1;
    width: 24px;
    height: 24px;
    border-radius: 6px;
    cursor: pointer;
    opacity: 0;
  }
  .day:hover .add,
  .add:focus-visible {
    opacity: 1;
  }
  .add:hover {
    background: var(--line-soft);
    color: var(--text);
  }
  .bl {
    font-size: 0.6875rem;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--warn);
    padding: 0 4px;
  }
  .race {
    font-size: 0.75rem;
    font-weight: 600;
    color: var(--accent-strong);
    padding: 2px 4px;
  }
  .plan {
    display: flex;
    gap: 6px;
    align-items: flex-start;
    text-align: left;
    font: inherit;
    font-size: 0.75rem;
    line-height: 1.3;
    padding: 4px 6px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text);
    cursor: pointer;
    min-width: 0;
    width: 100%;
  }
  /* karta tréninku: plán + trénink v hodinkách + splněná aktivita (#127) */
  .pc {
    border-radius: 6px;
    background: var(--line-soft);
    min-width: 0;
  }
  .pf {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 0 4px 3px 18px;
    min-width: 0;
  }
  .pf .act {
    padding: 1px 4px;
  }
  .pw {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 2px;
    font-size: 0.6875rem;
    color: var(--info);
  }
  .rv {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 2px;
    font-size: 0.6875rem;
    color: var(--warn);
  }
  .pw svg {
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .plan:disabled {
    cursor: default;
  }
  .plan span:not(.sr-only) {
    overflow: hidden;
    display: -webkit-box;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow-wrap: anywhere;
  }
  .plan i,
  .legend i {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    margin-top: 4px;
    background: var(--muted);
  }
  .pc.done {
    background: color-mix(in srgb, var(--ok) 12%, transparent);
  }
  .done i,
  .legend i.done {
    background: var(--ok);
  }
  .pc.missed {
    background: color-mix(in srgb, var(--warn) 12%, transparent);
  }
  .missed i,
  .legend i.missed {
    background: var(--warn);
  }
  .pc.skipped .plan span {
    text-decoration: line-through;
    color: var(--muted);
  }
  .skipped i,
  .legend i.skipped {
    background: var(--bad);
  }
  .pc.rest {
    background: none;
  }
  .pc.rest .plan {
    color: var(--muted);
  }
  .rest i,
  .legend i.rest {
    background: transparent;
    border: 1.5px solid var(--muted);
  }
  .planned i,
  .legend i.planned {
    background: var(--info);
  }
  .pc.nowatch {
    box-shadow: inset 0 0 0 1.5px var(--warn);
  }
  .legend i.nowatch-l {
    background: transparent;
    border-radius: 3px;
    box-shadow: inset 0 0 0 1.5px var(--warn);
  }
  .watch {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 0.75rem;
    color: var(--info);
    padding: 2px 6px;
    min-width: 0;
  }
  .wn {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .watch svg,
  .legend .lw {
    flex: none;
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .legend .lw {
    color: var(--info);
  }
  .watchwarn {
    margin-bottom: var(--gap);
  }
  .act {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 0.75rem;
    font-family: var(--font-num);
    color: var(--text-2);
    text-decoration: none;
    padding: 2px 6px;
    border-radius: 6px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .act:hover {
    background: var(--line-soft);
    color: var(--text);
  }
  .act svg {
    flex: none;
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .act.beh {
    color: var(--accent);
  }
  .act:not(.paired) {
    font-weight: 600;
  }
  .wk {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 8px;
    padding: 10px 12px;
    border-left: 1px solid var(--line);
    background: var(--surface-2);
  }
  .wk b {
    font-family: var(--font-num);
    font-size: 1rem;
  }
  .wk small {
    font-weight: 400;
    color: var(--muted);
    font-size: 0.75rem;
  }
  .wk .plan-km {
    text-align: right;
    line-height: 1.2;
  }
  .ring {
    --p: 0;
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    font-size: 0.6875rem;
    font-family: var(--font-num);
    font-weight: 600;
    background:
      radial-gradient(closest-side, var(--surface-2) 76%, transparent 78%),
      conic-gradient(var(--ok) calc(var(--p) * 100%), var(--line) 0);
  }
  .legend {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 18px;
    list-style: none;
    padding: 0;
    margin: 12px 4px 24px;
    font-size: 0.8125rem;
  }
  .legend li {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .legend i {
    margin-top: 0;
  }
  .blocks h2 {
    font-size: 1rem;
    margin: 0 0 4px;
  }
  .small {
    font-size: 0.8125rem;
    margin: 0 0 12px;
  }
  .blocks ul {
    list-style: none;
    padding: 0;
    margin: 0 0 16px;
  }
  .blocks li {
    display: flex;
    gap: 12px;
    align-items: center;
    padding: 8px 0;
    border-top: 1px solid var(--line-soft);
    flex-wrap: wrap;
  }
  .pill {
    font-size: 0.75rem;
    font-weight: 600;
    padding: 2px 10px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--warn) 14%, transparent);
    color: var(--warn);
  }
  .link {
    margin-left: auto;
    border: 0;
    background: none;
    color: var(--bad);
    cursor: pointer;
    font: inherit;
    font-size: 0.8125rem;
  }
  .bform {
    display: flex;
    gap: 10px;
    align-items: flex-end;
    flex-wrap: wrap;
  }
  .bform label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 0.8125rem;
    color: var(--text-2);
  }
  .bform .grow {
    flex: 1;
    min-width: 160px;
  }
  .bform input,
  .bform select {
    font: inherit;
    font-size: 0.9375rem;
    padding: 9px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text);
  }
  .err {
    color: var(--bad);
  }
  .sk {
    height: 640px;
    background: linear-gradient(90deg, var(--line-soft), var(--surface-2), var(--line-soft));
    background-size: 200% 100%;
    animation: sk 1.2s infinite;
  }
  @keyframes sk {
    to {
      background-position: -200% 0;
    }
  }

  /* mobil: místo mřížky seznam dnů, prázdné dny mimo dnešek se skryjí */
  @media (max-width: 760px) {
    .hdr {
      display: none;
    }
    .grid.week {
      display: flex;
      flex-direction: column;
    }
    .day {
      min-height: 0;
      border-left: 0;
      border-top: 1px solid var(--line-soft);
      padding: 10px 14px;
    }
    .day.out {
      display: none;
    }
    .day:not(.today):not(:has(.plan, .act, .race, .bl)) {
      display: none;
    }
    .mob {
      display: inline;
    }
    .num {
      display: none;
    }
    .week.empty .wk {
      display: none;
    }
    .today .dn {
      padding: 0 10px;
    }
    .dn {
      font-family: var(--font);
      color: var(--text);
      font-weight: 600;
    }
    .add {
      opacity: 1;
    }
    .wk {
      flex-direction: row;
      justify-content: space-between;
      align-items: center;
      border-left: 0;
      border-top: 1px solid var(--line);
      padding: 8px 14px;
    }
    .plan {
      font-size: 0.875rem;
    }
  }
</style>

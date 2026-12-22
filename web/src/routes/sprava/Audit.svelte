<script lang="ts">
  import { get } from '../../lib/api';

  type Event = { ts: number; user: string; ip: string; action: string; detail: string };
  let events = $state<Event[] | null>(null);
  let error = $state('');
  let q = $state('');
  get<{ events: Event[] }>('/api/v1/audit').then((d) => (events = d.events), (e) => (error = e.message));

  const shown = $derived.by(() => {
    const s = q.trim().toLowerCase();
    if (!events || !s) return events ?? [];
    return events.filter((e) => [e.user, e.ip, e.action, e.detail].some((x) => x.toLowerCase().includes(s)));
  });
  const when = (ts: number) => new Date(ts * 1000).toLocaleString('cs-CZ', { day: 'numeric', month: 'numeric', year: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const tone = (a: string) => (/selhal|zablok|neplatn|chyb/.test(a) ? 'bad' : /prihlas|login/.test(a) ? 'info' : '');
</script>

<header class="head">
  <div>
    <h1>Audit</h1>
    <p class="muted">Posledních 300 událostí: přihlášení, změny účtů, tokenů a modulů, ruční spuštění.</p>
  </div>
  <input class="input" type="search" placeholder="Hledat (uživatel, akce, detail)" aria-label="Hledat v auditu" bind:value={q} />
</header>

{#if error}
  <div class="card msg-err">Audit nejde načíst: {error}</div>
{:else if !events}
  <div class="card sk" aria-busy="true"></div>
{:else}
  <section class="card">
    {#if !shown.length}
      <p class="muted">{events.length ? 'Nic neodpovídá hledání.' : 'Zatím žádné události.'}</p>
    {:else}
      <div class="scroll-x">
        <table class="tbl">
          <thead><tr><th>Kdy</th><th>Kdo</th><th>Odkud</th><th>Akce</th><th>Detail</th></tr></thead>
          <tbody>
            {#each shown as e, i (i)}
              <tr>
                <td class="nw muted">{when(e.ts)}</td>
                <td class="nw">{e.user}</td>
                <td class="nw muted">{e.ip}</td>
                <td class="nw"><span class={['act', tone(e.action)]}>{e.action}</span></td>
                <td class="detail">{e.detail}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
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
  .head .input {
    width: min(320px, 100%);
  }
  .nw {
    white-space: nowrap;
  }
  .act {
    font-family: var(--font-mono, monospace);
    font-size: 0.8125rem;
    padding: 1px 6px;
    border-radius: 5px;
    background: var(--line-soft);
  }
  .act.bad {
    background: color-mix(in srgb, var(--bad) 14%, transparent);
    color: var(--bad);
  }
  .act.info {
    background: color-mix(in srgb, var(--info) 14%, transparent);
  }
  .detail {
    color: var(--text-2);
    word-break: break-word;
  }
  .sk {
    height: 400px;
  }
</style>

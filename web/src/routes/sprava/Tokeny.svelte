<script lang="ts">
  import { get, post, del } from '../../lib/api';

  type Token = { id: string; name: string; owner: string; scope: string[]; created: number; expires: number | null; last_used: number };

  let tokens = $state<Token[] | null>(null);
  let error = $state('');
  let msg = $state<{ text: string; ok: boolean } | null>(null);
  let created = $state('');
  let copied = $state(false);
  let busy = $state(false);
  const load = () => get<{ tokens: Token[] }>('/api/v1/tokeny').then((d) => (tokens = d.tokens), (e) => (error = e.message));
  load();

  const when = (ts: number | null) => (!ts ? '–' : new Date(ts * 1000).toLocaleString('cs-CZ', { day: 'numeric', month: 'numeric', year: 'numeric', hour: '2-digit', minute: '2-digit' }));
  const expired = (t: Token) => t.expires != null && t.expires * 1000 < Date.now();

  let f = $state({ name: '', scope: 'activities:read', days: 365 });
  async function create(e: SubmitEvent) {
    e.preventDefault();
    msg = null;
    created = '';
    copied = false;
    busy = true;
    try {
      const r = await post<{ id: string; value: string }>('/api/v1/tokeny', { ...f, scope: f.scope.split(',').map((s) => s.trim()).filter(Boolean) });
      created = r.value;
      f = { name: '', scope: 'activities:read', days: 365 };
      await load();
    } catch (err) {
      msg = { text: (err as Error).message, ok: false };
    } finally {
      busy = false;
    }
  }
  async function revoke(t: Token) {
    if (!confirm(`Zrušit token ${t.name}? Co ho používá, přestane fungovat.`)) return;
    msg = null;
    try {
      await del('/api/v1/tokeny/' + encodeURIComponent(t.id));
      msg = { text: `Token ${t.name} zrušen.`, ok: true };
      await load();
    } catch (err) {
      msg = { text: (err as Error).message, ok: false };
    }
  }
  async function copy() {
    await navigator.clipboard.writeText(created);
    copied = true;
  }
</script>

<h1>API tokeny</h1>
<p class="muted lead">Pro stroje (n8n, skripty): hlavička <code>Authorization: Bearer &lt;token&gt;</code>. Token nesmí víc než role uživatele, který ho vytvořil, a jen v rozsahu svých oprávnění.</p>

{#if created}
  <div class="card notice created" role="status">
    <p><b>Hodnota nového tokenu.</b> Ukazuje se jen teď, ulož ji třeba do credentialu v n8n.</p>
    <p class="val"><code>{created}</code> <button class="btn sm" onclick={copy}>{copied ? 'Zkopírováno' : 'Kopírovat'}</button></p>
  </div>
{/if}
{#if msg}<p class={['card', msg.ok ? 'msg-ok' : 'msg-err']} role="status">{msg.text}</p>{/if}

{#if error}
  <div class="card msg-err">Tokeny nejdou načíst: {error}</div>
{:else if !tokens}
  <div class="card sk" aria-busy="true"></div>
{:else}
  <section class="card">
    {#if !tokens.length}
      <p class="muted">Žádné tokeny.</p>
    {:else}
      <div class="scroll-x">
        <table class="tbl">
          <thead><tr><th>Název</th><th>Vlastník</th><th>Oprávnění</th><th>Vytvořen</th><th>Platí do</th><th>Naposledy</th><th></th></tr></thead>
          <tbody>
            {#each tokens as t (t.id)}
              <tr>
                <td><b>{t.name}</b></td>
                <td>{t.owner}</td>
                <td><span class="scopes">{#each t.scope as s (s)}<code class="chip">{s}</code>{/each}</span></td>
                <td class="nw">{when(t.created)}</td>
                <td class={['nw', { 'msg-err': expired(t) }]}>{t.expires ? when(t.expires) : 'bez omezení'}</td>
                <td class="nw">{when(t.last_used)}</td>
                <td><button class="btn sm btn-danger" onclick={() => revoke(t)}>Zrušit</button></td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>

  <section class="card">
    <h2>Nový token</h2>
    <form class="form-row" onsubmit={create}>
      <label class="f">Název<input class="input" bind:value={f.name} placeholder="n8n plán do hodinek" required /></label>
      <label class="f grow">Oprávnění (oddělená čárkou)<input class="input" bind:value={f.scope} required /></label>
      <label class="f">Platnost (dní, 0 = bez omezení)<input class="input days" type="number" min="0" bind:value={f.days} /></label>
      <button class="btn btn-primary" disabled={busy}>Vytvořit</button>
    </form>
    <p class="muted small">Např. <code>activities:read</code>, <code>health:read</code>, <code>plan:read</code>, <code>plan:write</code>, <code>jobs:run</code>, <code>sheet:write</code>; <code>oblast:*</code> = vše v oblasti.</p>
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
    margin: 0 0 12px;
  }
  section,
  .card {
    margin-bottom: var(--gap);
  }
  .created p {
    margin: 0;
  }
  .val {
    margin-top: 8px !important;
    display: flex;
    gap: 10px;
    align-items: center;
    flex-wrap: wrap;
  }
  .scopes {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .chip {
    font-size: 0.75rem;
    padding: 1px 6px;
    border-radius: 5px;
    background: var(--line-soft);
  }
  .nw {
    white-space: nowrap;
  }
  .grow {
    flex: 1;
    min-width: 220px;
  }
  .days {
    width: 110px;
  }
  .sm {
    font-size: 0.8125rem;
    padding: 5px 10px;
  }
  .small {
    font-size: 0.8125rem;
  }
  .sk {
    height: 240px;
  }
</style>

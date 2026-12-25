<script lang="ts">
  import { get, post, del } from '../../lib/api';

  type Token = { id: string; name: string; owner: string; scope: string[]; created: number; expires: number | null; last_used: number };

  let tokens = $state<Token[] | null>(null);
  let error = $state('');
  let msg = $state<{ text: string; ok: boolean } | null>(null);
  let created = $state('');
  let createdScope = $state<string[]>([]);
  let copied = $state(false);
  let busy = $state(false);
  const load = () => get<{ tokens: Token[] }>('/api/v1/tokeny').then((d) => (tokens = d.tokens), (e) => (error = e.message));
  load();

  const when = (ts: number | null) => (!ts ? '–' : new Date(ts * 1000).toLocaleString('cs-CZ', { day: 'numeric', month: 'numeric', year: 'numeric', hour: '2-digit', minute: '2-digit' }));
  const expired = (t: Token) => t.expires != null && t.expires * 1000 < Date.now();

  type Perm = { group: string; perm: string; label: string; allowed: boolean };
  let perms = $state<Perm[]>([]);
  get<{ permissions: Perm[] }>('/api/v1/tokeny/opravneni').then((d) => (perms = d.permissions), (e) => (error = e.message));
  const groups = $derived([...new Set(perms.map((p) => p.group))].map((g) => ({ name: g, items: perms.filter((p) => p.group === g) })));

  // nic předvyplněného: oprávnění se vždy vybírají vědomě (#116)
  const empty = () => ({ name: '', picked: [] as string[], extra: '', days: 365 });
  let f = $state(empty());
  const scope = $derived([...f.picked, ...f.extra.split(',').map((s) => s.trim()).filter(Boolean)]);
  async function create(e: SubmitEvent) {
    e.preventDefault();
    msg = null;
    created = '';
    copied = false;
    busy = true;
    try {
      const r = await post<{ id: string; value: string }>('/api/v1/tokeny', { name: f.name, days: f.days, scope });
      created = r.value;
      createdScope = scope;
      f = empty();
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
    <p><b>Hodnota nového tokenu.</b> Ukazuje se jen teď, ulož ji třeba do credentialu v n8n (hlavička <code>Authorization</code>, hodnota <code>Bearer …</code>).</p>
    <p class="small">Oprávnění: {#each createdScope as s (s)}<code class="chip">{s}</code> {/each}</p>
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
    <form onsubmit={create}>
      <div class="form-row">
        <label class="f grow">Název<input class="input" bind:value={f.name} placeholder="n8n tabulka trenérky" required /></label>
        <label class="f">Platnost (dní, 0 = bez omezení)<input class="input days" type="number" min="0" bind:value={f.days} /></label>
      </div>
      <fieldset>
        <legend>Oprávnění <span class="muted">(vyber, co má token smět; nic není předvyplněné)</span></legend>
        {#each groups as g (g.name)}
          <details class="grp" open={!g.name.startsWith('Zápis do tabulek')}>
            <summary>{g.name} {#if g.items.some((p) => f.picked.includes(p.perm))}<span class="count">{g.items.filter((p) => f.picked.includes(p.perm)).length}</span>{/if}</summary>
            <div class="perms">
              {#each g.items as p (p.perm)}
                <label class={['perm', { off: !p.allowed }]} title={p.allowed ? '' : 'tvoje role tohle nesmí, token to nedostane'}>
                  <input type="checkbox" value={p.perm} bind:group={f.picked} disabled={!p.allowed} />
                  <code>{p.perm}</code> <span class="muted">{p.label}</span>
                </label>
              {/each}
            </div>
          </details>
        {/each}
        <label class="f">Jiné (nepovinné, oddělená čárkou, např. „plan:*“ = vše v oblasti)<input class="input" bind:value={f.extra} /></label>
      </fieldset>
      <div class="foot">
        <span class="muted small">{#if scope.length}Token dostane: {#each scope as s (s)}<code class="chip">{s}</code> {/each}{:else}Vyber aspoň jedno oprávnění.{/if}</span>
        <button class="btn btn-primary" disabled={busy || !scope.length}>Vytvořit</button>
      </div>
    </form>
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
  fieldset {
    min-width: 0;
    border: 0;
    padding: 0;
    margin: 12px 0 0;
    display: grid;
    gap: 8px;
  }
  legend {
    font-weight: 600;
    font-size: 0.875rem;
    margin-bottom: 6px;
  }
  .grp summary {
    cursor: pointer;
    font-size: 0.875rem;
    font-weight: 500;
    padding: 4px 0;
  }
  .count {
    font-size: 0.75rem;
    background: var(--accent);
    color: #fff;
    border-radius: 999px;
    padding: 0 7px;
    margin-left: 4px;
  }
  .perms {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(340px, 100%), 1fr));
    gap: 4px 16px;
    padding: 4px 0 8px 4px;
  }
  .perm {
    display: flex;
    gap: 8px;
    align-items: baseline;
    font-size: 0.875rem;
    cursor: pointer;
  }
  .perm.off {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .foot {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    margin-top: 12px;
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

<script lang="ts">
  import { get, post } from '../../lib/api';

  type User = { name: string; role: string; role_label: string; active: boolean; locked: boolean; totp: boolean; me: boolean };
  type Data = { users: User[]; roles: { id: string; label: string }[]; min_password: number };

  let data = $state<Data | null>(null);
  let error = $state('');
  let msg = $state<{ text: string; ok: boolean; password?: string } | null>(null);
  let busy = $state(false);
  const load = () => get<Data>('/api/v1/uzivatele').then((d) => (data = d), (e) => (error = e.message));
  load();

  async function act(u: User, action: string, body?: unknown, confirmText?: string) {
    if (confirmText && !confirm(confirmText)) return;
    msg = null;
    busy = true;
    try {
      const r = await post<{ message: string; password: string | null }>(`/api/v1/uzivatele/${encodeURIComponent(u.name)}/${action}`, body);
      msg = { text: r.message, ok: true, password: r.password ?? undefined };
      await load();
    } catch (e) {
      msg = { text: (e as Error).message, ok: false };
      await load();
    } finally {
      busy = false;
    }
  }

  let f = $state({ name: '', role: 'viewer', password: '' });
  async function create(e: SubmitEvent) {
    e.preventDefault();
    msg = null;
    busy = true;
    try {
      await post('/api/v1/uzivatele', f);
      msg = { text: `Uživatel ${f.name.trim()} vytvořen.`, ok: true };
      f = { name: '', role: f.role, password: '' };
      await load();
    } catch (err) {
      msg = { text: (err as Error).message, ok: false };
    } finally {
      busy = false;
    }
  }
  const stav = (u: User) => (!u.active ? 'zablokovaný' : u.locked ? 'dočasně zamčený' : 'aktivní');
</script>

<h1>Uživatelé</h1>
<p class="muted lead">Kdo se smí přihlásit a co smí. Role: správce = vše; sportovec = vlastní data a synchronizace; trenér = čtení a zápis do plánu; jen čtení = prohlížení.</p>

{#if msg}
  <div class={['card', 'msgbox', msg.ok ? 'msg-ok' : 'msg-err']} role="status">
    {msg.text}
    {#if msg.password}
      <div class="notice">Nové heslo (ukazuje se jen teď, předej ho a nech změnit na stránce Účet): <code>{msg.password}</code></div>
    {/if}
  </div>
{/if}

{#if error}
  <div class="card msg-err">Uživatele nejde načíst: {error}</div>
{:else if !data}
  <div class="card sk" aria-busy="true"></div>
{:else}
  <section class="card">
    <div class="scroll-x">
      <table class="tbl">
        <thead><tr><th>Jméno</th><th>Role</th><th>Stav</th><th>2FA</th><th></th></tr></thead>
        <tbody>
          {#each data.users as u (u.name)}
            <tr>
              <td><b>{u.name}</b>{#if u.me} <span class="muted small">(ty)</span>{/if}</td>
              <td>
                <select class="input sm" value={u.role} disabled={busy || u.me} aria-label="Role uživatele {u.name}" onchange={(e) => act(u, 'role', { role: e.currentTarget.value })}>
                  {#each data.roles as r (r.id)}<option value={r.id}>{r.label}</option>{/each}
                </select>
              </td>
              <td><span class={['st', { bad: !u.active || u.locked }]}>{stav(u)}</span></td>
              <td>{u.totp ? 'zapnutý' : '–'}</td>
              <td class="acts">
                {#if !u.me}
                  {#if u.active}
                    <button class="btn sm btn-danger" disabled={busy} onclick={() => act(u, 'zablokovat', undefined, `Zablokovat a odhlásit uživatele ${u.name}?`)}>Zablokovat</button>
                  {:else}
                    <button class="btn sm" disabled={busy} onclick={() => act(u, 'odblokovat')}>Odblokovat</button>
                  {/if}
                {/if}
                <button class="btn sm" disabled={busy} onclick={() => act(u, 'heslo', undefined, `Vygenerovat nové heslo pro ${u.name}? Staré přestane platit.`)}>Nové heslo</button>
                {#if u.totp}<button class="btn sm" disabled={busy} onclick={() => act(u, '2fa-vypnout', undefined, `Vypnout druhý faktor uživateli ${u.name}?`)}>Vypnout 2FA</button>{/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </section>

  <section class="card">
    <h2>Nový uživatel</h2>
    <form class="form-row" onsubmit={create}>
      <label class="f">Jméno (malá písmena)<input class="input" bind:value={f.name} autocomplete="off" required /></label>
      <label class="f">Role
        <select class="input" bind:value={f.role}>{#each data.roles as r (r.id)}<option value={r.id}>{r.label}</option>{/each}</select>
      </label>
      <label class="f">Heslo (aspoň {data.min_password} znaků)<input class="input" type="password" autocomplete="new-password" minlength={data.min_password} bind:value={f.password} required /></label>
      <button class="btn btn-primary" disabled={busy}>Vytvořit</button>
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
  .msgbox {
    margin-bottom: var(--gap);
  }
  .msgbox .notice {
    margin-top: 8px;
    color: var(--text);
  }
  .small {
    font-size: 0.8125rem;
  }
  .sm {
    font-size: 0.8125rem;
    padding: 5px 10px;
  }
  .acts {
    display: flex;
    gap: 6px;
    justify-content: flex-end;
    flex-wrap: wrap;
  }
  .st.bad {
    color: var(--bad);
  }
  .sk {
    height: 300px;
  }
</style>

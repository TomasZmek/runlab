<script lang="ts">
  import { get, post } from '../../lib/api';

  type Account = {
    name: string;
    role: string;
    role_label: string;
    totp: boolean;
    backup_left: number;
    pending: { secret: string; qr_svg: string } | null;
    min_password: number;
    backup_codes?: string[];
  };

  let a = $state<Account | null>(null);
  let error = $state('');
  let codes = $state<string[]>([]);
  get<Account>('/api/v1/ucet').then((d) => (a = d), (e) => (error = e.message));

  let pw = $state({ old: '', new: '', new2: '' });
  let pwMsg = $state('');
  let busy = $state(false);
  async function changePassword(e: SubmitEvent) {
    e.preventDefault();
    pwMsg = '';
    if (pw.new !== pw.new2) {
      pwMsg = 'Nová hesla se neshodují.';
      return;
    }
    busy = true;
    try {
      await post('/api/v1/ucet/heslo', pw);
      // změna hesla odhlásí všechna zařízení
      location.href = '/login?next=' + encodeURIComponent('/app/ucet');
    } catch (err) {
      pwMsg = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  let code = $state('');
  let offPassword = $state('');
  let faMsg = $state<{ text: string; ok: boolean } | null>(null);
  async function twofa(action: string, extra: Record<string, string> = {}, ok = '') {
    faMsg = null;
    busy = true;
    try {
      const r = await post<Account>('/api/v1/ucet/2fa', { action, ...extra });
      a = r;
      codes = r.backup_codes ?? [];
      code = '';
      offPassword = '';
      if (ok) faMsg = { text: ok, ok: true };
    } catch (err) {
      faMsg = { text: (err as Error).message, ok: false };
    } finally {
      busy = false;
    }
  }
</script>

<h1>Účet</h1>
{#if error}
  <div class="card msg-err">Účet nejde načíst: {error}</div>
{:else if !a}
  <div class="card sk" aria-busy="true"></div>
{:else}
  <p class="muted lead">Přihlášen jako <b>{a.name}</b> · {a.role_label}</p>

  <section class="card">
    <h2>Změna hesla</h2>
    <form class="stack" onsubmit={changePassword}>
      <label class="f">Současné heslo<input class="input" type="password" autocomplete="current-password" bind:value={pw.old} required /></label>
      <label class="f">Nové heslo (aspoň {a.min_password} znaků)<input class="input" type="password" autocomplete="new-password" minlength={a.min_password} bind:value={pw.new} required /></label>
      <label class="f">Nové heslo znovu<input class="input" type="password" autocomplete="new-password" bind:value={pw.new2} required /></label>
      <div><button class="btn btn-primary" disabled={busy}>Změnit heslo</button></div>
    </form>
    {#if pwMsg}<p class="msg-err small" role="alert">{pwMsg}</p>{/if}
    <p class="muted small">Po změně hesla se odhlásí všechna zařízení.</p>
  </section>

  <section class="card">
    <h2>Druhý faktor (TOTP)</h2>
    {#if codes.length}
      <div class="notice">
        <p><b>Záložní kódy.</b> Ulož si je hned, ukazují se jen teď. Každý platí jednou, když nemáš telefon.</p>
        <ul class="codes">{#each codes as c (c)}<li><code>{c}</code></li>{/each}</ul>
      </div>
    {/if}
    {#if a.totp}
      <p><span class="msg-ok">Zapnutý.</span> Zbývá {a.backup_left} záložních kódů.</p>
      <form class="form-row" onsubmit={(e) => (e.preventDefault(), twofa('off', { password: offPassword }, 'Druhý faktor je vypnutý.'))}>
        <label class="f">Heslo pro vypnutí<input class="input" type="password" autocomplete="current-password" bind:value={offPassword} required /></label>
        <button class="btn btn-danger" disabled={busy}>Vypnout druhý faktor</button>
      </form>
    {:else if a.pending}
      <p>Naskenuj QR kód v aplikaci (Aegis, Google Authenticator, 1Password, Bitwarden…) a opiš kód, který ukáže.</p>
      <div class="qr">{@html a.pending.qr_svg}</div>
      <p class="muted small">Ruční zadání: <code class="secret">{a.pending.secret}</code></p>
      <form class="form-row" onsubmit={(e) => (e.preventDefault(), twofa('confirm', { code }, 'Druhý faktor je zapnutý.'))}>
        <label class="f">Kód z aplikace<input class="input code" autocomplete="one-time-code" inputmode="numeric" bind:value={code} required /></label>
        <button class="btn btn-primary" disabled={busy}>Zapnout</button>
        <button type="button" class="btn" disabled={busy} onclick={() => twofa('cancel')}>Zrušit</button>
      </form>
    {:else}
      <p class="muted">Vypnutý. Po zapnutí bude přihlášení chtít i kód z aplikace v telefonu.</p>
      <button class="btn btn-primary" disabled={busy} onclick={() => twofa('start')}>Zapnout druhý faktor</button>
    {/if}
    {#if faMsg}<p class={['small', faMsg.ok ? 'msg-ok' : 'msg-err']} role="status">{faMsg.text}</p>{/if}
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
  section {
    margin-bottom: var(--gap);
  }
  .stack {
    display: grid;
    gap: 12px;
    max-width: 360px;
  }
  .small {
    font-size: 0.8125rem;
  }
  .qr {
    width: 200px;
    padding: 10px;
    background: #fff;
    border-radius: var(--radius-sm);
    margin: 8px 0;
  }
  .qr :global(svg) {
    display: block;
    width: 100%;
    height: auto;
  }
  .secret {
    user-select: all;
    word-break: break-all;
  }
  .code {
    width: 140px;
    letter-spacing: 0.15em;
  }
  .codes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(130px, 1fr));
    gap: 6px;
    list-style: none;
    padding: 0;
    margin: 8px 0 0;
  }
  .notice p {
    margin: 0;
  }
  .notice {
    margin-bottom: 12px;
  }
  .sk {
    height: 300px;
  }
</style>

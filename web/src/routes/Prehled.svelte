<script lang="ts">
  import { post, type Me } from '../lib/api';

  let { me }: { me: Me } = $props();
  let syncing = $state(false);
  let msg = $state('');

  const today = new Intl.DateTimeFormat('cs-CZ', { weekday: 'long', day: 'numeric', month: 'long' }).format(new Date());

  async function sync() {
    syncing = true;
    msg = '';
    try {
      await post('/sync');
      msg = 'Synchronizace proběhla.';
    } catch (e) {
      msg = 'Synchronizace selhala: ' + (e as Error).message;
    } finally {
      syncing = false;
    }
  }
</script>

<header>
  <div>
    <div class="muted date">{today}</div>
    <h1>Přehled</h1>
  </div>
  {#if me.can.sync}
    <button class="btn" onclick={sync} disabled={syncing}>{syncing ? 'Synchronizuji…' : 'Synchronizovat'}</button>
  {/if}
</header>
{#if msg}<p class="msg" role="status">{msg}</p>{/if}

<section class="hero">
  <span class="label hero-label">Nová aplikace</span>
  <span class="hero-title num">Ahoj, {me.name}</span>
  <span class="hero-text">Tohle je nová verze runlabu. Přehled s plánem, zátěží a grafy přibude v dalším kroku; stránky označené šipkou v menu zatím otevřou klasickou verzi.</span>
</section>

<style>
  header {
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
    margin: 0 0 16px;
    color: var(--text-2);
  }
  .hero {
    background: var(--hero-bg);
    color: var(--hero-text);
    border-radius: 20px;
    padding: 24px 28px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .hero-label {
    color: var(--accent-faint);
  }
  :global([data-theme='dark']) .hero-label {
    color: #fdba74;
  }
  .hero-title {
    font-size: 26px;
    font-weight: 600;
  }
  .hero-text {
    color: #cbd5e1;
    max-width: 62ch;
  }
</style>

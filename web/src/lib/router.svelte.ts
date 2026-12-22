// Jednoduché směrování v aplikaci pod /app (History API, bez knihovny).

const BASE = '/app';

function current(): string {
  const p = location.pathname.startsWith(BASE) ? location.pathname.slice(BASE.length) : '/';
  return p || '/';
}

export const route = $state({ path: current() });

/** Přejde na cestu v aplikaci (`/aktivity`), bez načtení stránky. */
export function navigate(path: string) {
  history.pushState(null, '', BASE + path);
  route.path = path;
  window.scrollTo(0, 0);
}

addEventListener('popstate', () => (route.path = current()));

/** Odkaz uvnitř aplikace: `<a href="/app/x" onclick={link}>`. Ctrl/klik prostředním tlačítkem otevře nový panel. */
export function link(e: MouseEvent) {
  const a = e.currentTarget as HTMLAnchorElement;
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  const url = new URL(a.href);
  if (url.origin !== location.origin || !url.pathname.startsWith(BASE + '/')) return;
  e.preventDefault();
  navigate(url.pathname.slice(BASE.length));
}

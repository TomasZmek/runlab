// Světlý / tmavý režim: podle systému, nebo ručně (uloženo v prohlížeči).

type Mode = 'system' | 'light' | 'dark';
const KEY = 'runlab-theme';
const media = matchMedia('(prefers-color-scheme: dark)');

export const theme = $state({ mode: (localStorage.getItem(KEY) as Mode | null) ?? 'system' });

function apply() {
  const dark = theme.mode === 'dark' || (theme.mode === 'system' && media.matches);
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
}

export function setMode(mode: Mode) {
  theme.mode = mode;
  if (mode === 'system') localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, mode);
  apply();
}

media.addEventListener('change', apply);
apply();

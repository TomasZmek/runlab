// Formátování čísel a dat pro češtinu.

const nf = (d: number) => new Intl.NumberFormat('cs-CZ', { minimumFractionDigits: d, maximumFractionDigits: d });

export function num(v: number | null | undefined, digits = 0): string {
  // + 0 převede -0 na 0, ať se neukazuje „-0“
  return v == null || !isFinite(v) ? '–' : nf(digits).format(v + 0);
}

export function km(meters: number | null | undefined, digits = 1): string {
  return meters == null ? '–' : num(meters / 1000, digits);
}

/** Tempo z rychlosti v m/s jako m:ss (za km). */
export function pace(speed: number | null | undefined): string {
  if (!speed || speed <= 0) return '–';
  const s = Math.round(1000 / speed);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/** Tempo v sekundách na km jako m:ss. */
export function paceSec(sec: number | null | undefined): string {
  if (!sec || sec <= 0) return '–';
  const s = Math.round(sec);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/** Délka v sekundách: „1:05:30“ nebo „42:10“. */
export function clock(sec: number | null | undefined): string {
  if (sec == null) return '–';
  const s = Math.round(sec);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${r}` : `${m}:${r}`;
}

/** Délka v sekundách slovně: „3 h 41 min“. */
export function duration(sec: number | null | undefined): string {
  if (sec == null) return '–';
  const m = Math.round(sec / 60);
  const h = Math.floor(m / 60);
  return h ? `${h} h ${m % 60} min` : `${m} min`;
}

function date(iso: string): Date {
  return new Date(iso.length === 10 ? iso + 'T12:00:00' : iso.replace(' ', 'T'));
}

/** „Po 22.“ */
export function dayShort(iso: string): string {
  const d = date(iso);
  const wd = new Intl.DateTimeFormat('cs-CZ', { weekday: 'short' }).format(d);
  return `${wd.charAt(0).toUpperCase()}${wd.slice(1)} ${d.getDate()}.`;
}

/** „22. prosince“ */
export function dayMonth(iso: string): string {
  return new Intl.DateTimeFormat('cs-CZ', { day: 'numeric', month: 'long' }).format(date(iso));
}

/** „Ne 21. prosince · 7:30“ */
export function when(start: string): string {
  const d = date(start);
  const t = start.length > 10 ? ` · ${d.getHours()}:${String(d.getMinutes()).padStart(2, '0')}` : '';
  return `${dayShort(start)} ${new Intl.DateTimeFormat('cs-CZ', { month: 'long' }).format(d)}${t}`;
}

/** České tvary: plural(3, ['den', 'dny', 'dní']) → „dny“. */
export function plural(n: number, [one, few, many]: [string, string, string]): string {
  return n === 1 ? one : n >= 2 && n <= 4 ? few : many;
}

/** Změna v procentech se znaménkem („+4 %“), nebo null. */
export function change(now: number | null | undefined, base: number | null | undefined): number | null {
  return now == null || !base ? null : ((now - base) / base) * 100;
}

/** Krátké datum z ISO: „22. 12.“ */
export function dm(iso: string): string {
  return `${Number(iso.slice(8, 10))}. ${Number(iso.slice(5, 7))}.`;
}

/** Měsíc z „YYYY-MM“: „pro 26“ */
export function monthShort(ym: string): string {
  const d = new Date(Number(ym.slice(0, 4)), Number(ym.slice(5, 7)) - 1, 1);
  return new Intl.DateTimeFormat('cs-CZ', { month: 'short' }).format(d).replace('.', '') + ' ' + ym.slice(2, 4);
}

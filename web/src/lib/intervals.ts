// Úseky intervalového tréninku z kol aktivity (#158) a jejich zápis ve tvaru, jakým se píše
// skutečnost do tabulky: „5:35 (TF 153) - 5:36 (TF 155) ~ 5:36“.
import type { Lap } from './types';
import { num, pace } from './format';

export type IntervalGroup = {
  /** Délka úseku slovně („1 km“, „400 m“); u jediné skupiny se do zápisu nepíše. */
  label: string;
  laps: Lap[];
  /** Průměrné tempo skupiny (celková vzdálenost / celkový čas) v m/s. */
  avgSpeed: number | null;
};

export type Intervals = {
  /** `watch` = úseky označily hodinky podle tréninku, `guess` = odhad podle tempa. */
  source: 'watch' | 'guess';
  groups: IntervalGroup[];
  /** Čísla kol, která jsou úseky. */
  work: Set<number>;
};

/** Typy kol, které jsou úsekem (hodinky: krok „interval“, u kroků bez typu „active“). */
const WORK = new Set(['INTERVAL', 'ACTIVE']);
/** O kolik musí být úsek při odhadu rychlejší než obě sousední kola. */
const GUESS_FASTER = 1.08;
/** Délky v jedné skupině se smí lišit nejvýš o tolik (GPS, úseky na čas). */
const GROUP_SPREAD = 1.15;

/** Najde úseky; `null`, když aktivita není intervalová (méně než dva úseky). */
export function findIntervals(laps: Lap[]): Intervals | null {
  const typed = laps.filter((l) => l.intensity);
  const structured = typed.some((l) => WORK.has(l.intensity!)) && typed.some((l) => !WORK.has(l.intensity!));
  let work: Lap[];
  let source: Intervals['source'];
  if (structured) {
    work = laps.filter((l) => l.intensity && WORK.has(l.intensity));
    source = 'watch';
  } else {
    // bez struktury: úsek je kolo výrazně rychlejší než obě sousední (rozklus a výklus nikdy)
    const sp = laps.map((l) => l.avg_speed ?? 0);
    work = laps.filter((_, i) => i > 0 && i < laps.length - 1 && sp[i] > 0 && sp[i] >= GUESS_FASTER * Math.max(sp[i - 1], sp[i + 1]));
    source = 'guess';
  }
  if (work.length < 2) return null;
  return { source, groups: groupByDistance(work), work: new Set(work.map((l) => l.lap)) };
}

/** Skupiny podle délky úseku v pořadí prvního výskytu (rovinky zvlášť od úseků po kilometru). */
function groupByDistance(work: Lap[]): IntervalGroup[] {
  const sorted = [...new Set(work.map((l) => l.distance_m ?? 0))].sort((a, b) => a - b);
  // hranice skupin: nová skupina, když je délka o víc než GROUP_SPREAD delší než nejkratší ve skupině
  const bucketOf = new Map<number, number>();
  let start = sorted[0] ?? 0;
  let bucket = 0;
  for (const d of sorted) {
    if (d > start * GROUP_SPREAD && d - start > 5) {
      bucket++;
      start = d;
    }
    bucketOf.set(d, bucket);
  }
  const groups = new Map<number, Lap[]>();
  for (const l of work) {
    const b = bucketOf.get(l.distance_m ?? 0)!;
    groups.set(b, [...(groups.get(b) ?? []), l]);
  }
  return [...groups.values()].map((ls) => {
    const dist = ls.reduce((s, l) => s + (l.distance_m ?? 0), 0);
    const time = ls.reduce((s, l) => s + (l.duration_s ?? 0), 0);
    const avgSpeed = dist > 0 && time > 0 ? dist / time : null;
    return { label: distLabel(median(ls.map((l) => l.distance_m ?? 0))), laps: ls, avgSpeed };
  });
}

function median(v: number[]): number {
  const s = [...v].sort((a, b) => a - b);
  return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
}

function distLabel(m: number): string {
  if (m <= 0) return '';
  if (m < 1000) return `${Math.round(m / 10) * 10} m`;
  const k = Math.round(m / 50) * 50;
  return `${num(k / 1000, k % 1000 === 0 ? 0 : k % 100 === 0 ? 1 : 2)} km`;
}

/** Jeden úsek: „5:35 (TF 153)“, bez tepu jen tempo. */
export function lapText(l: Lap): string {
  return l.avg_hr != null ? `${pace(l.avg_speed)} (TF ${Math.round(l.avg_hr)})` : pace(l.avg_speed);
}

/** Zápis do tabulky: řádek na skupinu, u více skupin s délkou úseku, u více úseků průměrné tempo. */
export function sheetText(iv: Intervals): string {
  const many = iv.groups.length > 1;
  return iv.groups
    .map((g) => {
      const line = g.laps.map(lapText).join(' - ');
      const avg = g.laps.length > 1 && g.avgSpeed ? ` ~ ${pace(g.avgSpeed)}` : '';
      return `${many && g.label ? `${g.label}: ` : ''}${line}${avg}`;
    })
    .join('\n');
}

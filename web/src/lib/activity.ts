// Typy a skupiny aktivit: popisky a ikony (SVG cesty, 24×24, tah).

export const typeLabel: Record<string, string> = {
  running: 'Běh',
  trail_running: 'Trailový běh',
  treadmill_running: 'Běh na pásu',
  track_running: 'Dráha',
  cycling: 'Kolo',
  road_biking: 'Silniční kolo',
  mountain_biking: 'Horské kolo',
  indoor_cycling: 'Kolo uvnitř',
  swimming: 'Plavání',
  lap_swimming: 'Bazén',
  open_water_swimming: 'Volná voda',
  strength_training: 'Posilování',
  walking: 'Chůze',
  hiking: 'Turistika',
  other: 'Jiné',
};

export const groups: { id: string; label: string }[] = [
  { id: 'beh', label: 'Běh' },
  { id: 'kolo', label: 'Kolo' },
  { id: 'plavani', label: 'Plavání' },
  { id: 'chuze', label: 'Chůze' },
  { id: 'posilovani', label: 'Posilování' },
  { id: 'jine', label: 'Jiné' },
];

export const icons: Record<string, string> = {
  beh: 'M13.5 3.5a1.5 1.5 0 1 0 3 0 1.5 1.5 0 0 0-3 0M8 21l3-6 3 3 2 5M6 12l3-4 4 1 3 3',
  kolo: 'M5.5 17.5m-3.5 0a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0-7 0M18.5 17.5m-3.5 0a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0-7 0M15 6a1 1 0 1 0 2 0a1 1 0 1 0-2 0M12 17.5V14l-3-3 4-3 2 3h2',
  plavani: 'M2 18c2 1.5 4 1.5 6 0s4-1.5 6 0 4 1.5 6 0M2 14c2 1.5 4 1.5 6 0s4-1.5 6 0 4 1.5 6 0M15 5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0M7 11l4-4 3 3',
  chuze: 'M13 4a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0M9 21l2-6 2 2v4M7 12l2-3 3 1 2 3 3 1',
  posilovani: 'M6 7v10M18 7v10M3 10v4M21 10v4M6 12h12',
  jine: 'M12 12m-8 0a8 8 0 1 0 16 0a8 8 0 1 0-16 0M12 8v4l3 2',
};

export function label(type: string): string {
  return typeLabel[type] ?? type.replace(/_/g, ' ');
}

export const isRun = (group: string) => group === 'beh';

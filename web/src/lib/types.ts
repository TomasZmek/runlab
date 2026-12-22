// Tvary odpovědí API (crates/runlab-core/src/overview.rs).

export type ActRef = { id: string; name: string; km: number | null };
export type PlanItem = { id: string; text: string; status: string; kind: string; activity: ActRef | null };
export type Day = { date: string; plans: PlanItem[]; extra: ActRef[] };
export type WeekVolume = { week: string; start: string; km: number; hours: number; runs: number };
export type Metric = { last: number | null; last_date: string | null; avg7: number | null; avg28: number | null };
export type Card = { module: string; title: string; value: string; unit: string; note: string; tone: '' | 'ok' | 'warn' | 'bad'; href: string };
export type Activity = {
  id: string;
  name: string;
  start: string;
  date: string;
  type: string;
  distance_m: number | null;
  duration_s: number | null;
  avg_speed: number | null;
  avg_hr: number | null;
  plan: string | null;
};

export type Overview = {
  today: string;
  week: { from: string; to: string; days: Day[]; km: number; moving_s: number; prev_moving_s: number; planned: number; done: number };
  volume: WeekVolume[];
  health: { hrv: Metric; rhr: Metric; sleep_s: Metric; body_battery: Metric };
  next_race: { name: string; date: string; days: number; distance_m: number | null; goal_time_s: number | null } | null;
  recent: Activity[];
  cards: Card[];
};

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
  /** Tréninky do hodinek od zítřka na 13 dní (#137). */
  watch: {
    from: string;
    to: string;
    runs: number;
    sent: number;
    pending: number;
    issues: { date: string; plan_id: string; text: string; kind: 'review' | 'failed'; reason: string | null }[];
  };
};

// ---------- aktivity ----------

export type ActivityItem = {
  id: string;
  name: string;
  start: string;
  date: string;
  type: string;
  group: string;
  source: string;
  distance_m: number | null;
  duration_s: number | null;
  avg_speed: number | null;
  avg_hr: number | null;
  elevation_m: number | null;
};

export type ActivityList = {
  items: ActivityItem[];
  page: number;
  pages: number;
  totals: { count: number; distance_m: number; duration_s: number; elevation_m: number };
  groups: string[];
  types: { id: string; label: string }[];
  can_write: boolean;
};

export type Lap = {
  lap: number;
  distance_m: number | null;
  duration_s: number | null;
  avg_speed: number | null;
  avg_hr: number | null;
  max_hr: number | null;
  elevation_m: number | null;
  /** Typ úseku z hodinek (`INTERVAL`, `RECOVERY`, `WARMUP`, …), u starších kol `null`. */
  intensity: string | null;
  /** Průměrná kadence (kroky/min). */
  cadence: number | null;
};

export type Streams = {
  t: number[];
  distance_m: (number | null)[] | null;
  hr: (number | null)[];
  pace: (number | null)[];
  elevation: (number | null)[];
  cadence: (number | null)[];
  lat: (number | null)[];
  lon: (number | null)[];
};

export type MapInfo = { tiles: string; attribution: string; max_zoom: number };

export type ActivityDetail = {
  activity: Record<string, string | number | null> & { id: string; name: string; type: string; group: string; start: string };
  plan: string | null;
  laps: Lap[];
  zones: (Zones & { seconds: number[] }) | null;
  streams: Streams | null;
  modules: { 'activity-map'?: MapInfo } & Record<string, unknown>;
};

// ---------- zóny ----------

/** Hranice zón platné pro den (horní u Z5 jen když je znám max. tep). */
export type Zones = { bounds: [number, number | null][]; source: string; kind: 'test' | 'garmin' | 'percent'; lt1: number | null; lt2: number | null };
export type LactateStep = { speed: number | null; hr: number | null; lactate: number | null };
export type ZoneSet = {
  from: number[];
  max: number | null;
  lt1: number | null;
  lt2: number | null;
  note: string;
  lt1_speed: number | null;
  lt2_speed: number | null;
  resting_lactate: number | null;
  steps: LactateStep[];
};

// ---------- kalendář ----------

export type CalPlan = {
  id: string;
  text: string;
  status: string;
  state: 'done' | 'missed' | 'skipped' | 'rest' | 'planned';
  kind: string;
  manual: boolean;
  activity: string | null;
  auto: boolean;
  rpe: number | null;
  feeling: string | null;
  /** Jen u tréninků v příštích dvou týdnech, když runlab zná kalendář Garminu. */
  in_watch: boolean | null;
  /** Trénink v hodinkách přiřazený k položce (není pak v `CalDay.watch`). */
  watch: CalWatch | null;
  /** Spárovaná aktivita (není pak v `CalDay.acts`). */
  act: CalAct | null;
  /** Trénink převedený z textu plánu (#29): kroky, nebo důvod, proč jde ke kontrole. */
  workout: CalWorkout | null;
};
export type CalWorkout = {
  name: string;
  status: 'ok' | 'review';
  reason: string | null;
  lines: string[];
  km: number | null;
  /** Odhad trvání v minutách (#33). */
  min: number | null;
  /** Odeslání do hodinek: pending = nasucho (co by runlab udělal), sent, failed. */
  push: { state: 'pending' | 'sent' | 'failed'; note: string | null; at: string | null } | null;
};
export type CalWatch = { name: string; sport: string | null };
export type CalAct = { id: string; name: string; type: string; group: string; km: number | null; paired: boolean };
export type CalDay = {
  date: string;
  in_month: boolean;
  block: { id: string; kind: string; label: string; note: string } | null;
  races: string[];
  plans: CalPlan[];
  acts: CalAct[];
  watch: CalWatch[];
};
export type CalWeek = { week: string; days: CalDay[]; km: number; plan_km: number; planned: number; done: number };
export type EasyPace = { sec_per_km: number; runs: number; source: string };
export type CalBlock = { id: string; start: string; end: string; kind: string; label: string; note: string; manual: boolean };
export type CalMonth = {
  month: string;
  prev: string;
  next: string;
  today: string;
  weeks: CalWeek[];
  blocks: CalBlock[];
  can_write: boolean;
  block_kinds: [string, string][];
  plan_status: [string, string][];
  easy_pace: EasyPace;
  km: number;
  planned: number;
  done: number;
  watch_synced: boolean;
};

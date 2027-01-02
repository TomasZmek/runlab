<div align="center">

<img src="docs/assets/logo.svg" width="72" height="72" alt="Peaka logo">

# Peaka

**A fast, self-hosted training hub for runners, built on your Garmin data.**

Activities, plan vs. reality, fitness trends and recovery in one place, running on your own NAS.
Garmin Connect is only the data source and the way to your watch.

[![Tests](https://github.com/tomaszmek/peaka/actions/workflows/test.yml/badge.svg?branch=develop)](https://github.com/tomaszmek/peaka/actions/workflows/test.yml)
[![Release](https://img.shields.io/github/v/release/tomaszmek/peaka?label=release)](https://github.com/tomaszmek/peaka/releases)
![Platforms](https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ED?logo=docker&logoColor=white)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

**English** · [Česky](docs/README.cs.md)

<img src="docs/screenshots/en/dashboard.png" alt="Peaka dashboard: today's plan, weekly distance, VO2max, training load and the week's plan vs. reality" width="900">

</div>

> [!NOTE]
> Peaka is a personal project. The user interface is in **English and Czech** (it follows the browser, or the choice
> in Settings → Account). It is not affiliated with Garmin.
> All screenshots show made-up demo data.

## Features

**Training**
- **Dashboard:** today's plan, HRV, resting heart rate and sleep, weekly distance, time on feet, VO2max,
  training load and a countdown to your next race.
- **Activities:** fast list with filters and search. The detail page has laps, intervals as your watch
  recorded them, heart-rate zones, charts and a route map.
- **Calendar:** your coach's plan next to what you actually did, with weekly totals and completion. Drag a workout to another day (long-press on a phone); the move goes straight to your watch and survives the next import of the coach's sheet.
  It flags workouts that are planned but not on your watch yet.
- **Races:** upcoming and past races from Garmin Connect, with race preparation: target pace, weekly volume
  and long runs against the race distance.

**Analysis**
- **Fitness:** Garmin race predictions, VO2max, pace at the same heart rate, and monthly volume.
- **Recovery:** acute vs. chronic training load (7/28 days, TRIMP), HRV, resting heart rate and sleep
  against your own baseline.
- **Energy:** daily calorie expenditure, Peaka's own estimate next to Garmin's (running from weight and distance,
  BMR from body composition, Garmin's active calories trimmed), and a 7-day forecast from your training plan.
- **Food log:** a few taps on the phone: your own food database with recent foods first, portions, saved meals,
  "same as yesterday"; with a goal you choose (maintain, lose weight, build muscle, or a target weight with a sensible pace, daily deficit and estimated date) the day shows how many kcal, protein, carbs and
  fat you have left and a recommendation for each meal; carbs follow the day's training (g per kg of body weight). Products from
  [Open Food Facts](https://openfoodfacts.org) by name or by scanning the barcode with the phone camera; a product
  that is not there can be read from a photo of its nutrition label by your AI model, with the values cross-checked.
  Basic foods (oats, eggs, rice…) with verified values can be imported from the Czech Food Composition Database
  ([NutriDatabáze](https://www.nutridatabaze.cz), CSV export for registered users). Ingredients and common dishes
  from [USDA FoodData Central](https://fdc.nal.usda.gov) (English names, free data.gov key) can be searched too.
  A catalog of typical Czech dishes (svíčková, goulash, schnitzel, pizza…) is built from the ingredients in your
  database, with variants (number of dumplings, side dish, size) and an estimated glycemic load from published
  glycemic index tables. A dish that is not in the catalog can be photographed or described; your AI model suggests the
  ingredients and grams (asking about hidden fats like oil or sauce, matching catalog dishes) with an estimate of each
  ingredient's values; Peaka uses your database where it has a matching food and the checked AI estimate (marked as
  such) where it does not, so nothing has to be looked up by hand.
- **Heart-rate zones** from a lactate test, with history: each activity uses the zones valid on its day.
  The lab's PDF report can be imported.
- **Body composition** and **training costs**.
- **AI training analysis** (optional): once a week a language model reads a summary of the last 6 weeks and
  writes how you are doing, the risks and how to adjust the next days to the coach's plan. Use your own OpenAI
  key, or a local model (Ollama) so the data never leaves your home network. Only numbers are sent, and you can
  see exactly what.
  On an activity page it can also analyse a single workout against similar ones from the last 12 weeks (pace,
  heart rate, reps, feel, sleep and HRV): what went well, what to watch and what to do next time. It also takes in
  what you enter under “How it went” (health issues, why you cut the workout short, a note), the RPE from your watch,
  your heart-rate zones, the course profile, the weather and the load of the previous days.

**Plan to watch**
- Imports the coach's Google Sheet directly via the Google Sheets API (a read-only service account), or via n8n:
  daily plan, training paces, races, trips and payments.
- Turns shorthand like `R2km, ABC 5min, 6x1km (@5:30) s p-2min, V2km` into structured workouts, without AI.
  Optional OpenAI fallback handles the rest, with each user's own key.
- Sends the next two weeks of workouts to your Garmin watch, with pace and heart-rate targets.
  Dry-run mode is on by default.

**People and access**
- Several athletes, each with their own data and Garmin account.
- **Coach ↔ athlete** collaboration after both sides approve it. A coach switches between athletes in the menu.
- Roles (admin, athlete, coach, read-only), two-factor login (TOTP), API tokens with scopes, and an audit log.

**Built to last**
- One small Rust binary and plain Parquet files. No SQL database to maintain.
- Modules can be switched on and off at runtime. The core does not know any module.
- Light and dark theme. On a phone it works like an app: bottom bar, install to the home screen (PWA), Dashboard and Calendar readable offline, and a small API for home screen widgets (today's workout, week, recovery, next race).

## Screenshots

| | |
|---|---|
| <img src="docs/screenshots/en/activities.png" alt="Activity list"> <br> **Activities**: list with filters and totals | <img src="docs/screenshots/en/activity.png" alt="Activity detail"> <br> **Activity detail**: route map, charts, laps and zones |
| <img src="docs/screenshots/en/calendar.png" alt="Calendar"> <br> **Calendar**: coach's plan vs. what you did, drag to move, watch status | <img src="docs/screenshots/en/progress.png" alt="Fitness"> <br> **Fitness**: predictions, VO2max, pace at the same HR |
| <img src="docs/screenshots/en/readiness.png" alt="Recovery"> <br> **Recovery**: training load, HRV, resting HR | <img src="docs/screenshots/en/race-prep.png" alt="Race preparation"> <br> **Race preparation**: target pace and volume |
| <img src="docs/screenshots/en/race.png" alt="Race detail"> <br> **Race detail**: time prediction from several sources, pacing, readiness | <img src="docs/screenshots/en/ai-analysis.png" alt="AI analysis"> <br> **AI analysis**: weekly review by your own language model |
| <img src="docs/screenshots/en/costs.png" alt="Costs"> <br> **Costs**: payments from the sheet and your own expenses, cost per km | <img src="docs/screenshots/en/body.png" alt="Body composition"> <br> **Body composition**: weight from Garmin, manual entries, scale protocols |
| <img src="docs/screenshots/en/sheet.png" alt="Coach's sheet"> <br> **Coach's sheet**: last import, direct reading from Google | <img src="docs/screenshots/en/dashboard.png" alt="Dashboard"> <br> **Dashboard**: today's plan, weekly km, load |
| <img src="docs/screenshots/en/dashboard-dark.png" alt="Dark theme"> <br> **Dark theme** | <img src="docs/screenshots/en/modules.png" alt="Modules"> <br> **Settings**: modules with their own settings |

<p align="center"><img src="docs/screenshots/en/mobile.png" alt="Peaka on a phone" width="280"></p>

## How it works

```
watch ⇄ Garmin Connect ⇄ garmin-connect (Python bridge) ⇄ Peaka core (Rust) ⇄ browser
                                   ⇅                            │
                                  n8n                  Parquet files (/data)
```

| Part | Stack | Role |
|---|---|---|
| `services/garmin-bridge/` | Python 3.12, [`garminconnect`](https://github.com/cyberjunky/python-garminconnect) | the only login to Garmin. A thin HTTP bridge used by Peaka and n8n |
| `crates/peaka-core/` | Rust, axum, Polars | core: storage, auth, jobs, JSON API. Knows no module |
| `crates/peaka-app/` | Rust, tokio | the binary: core + modules |
| `modules/*` | Rust | features: Garmin sync, map, sheet import, fitness, recovery, race prep, plan parser… |
| `web/` | Svelte 5, Vite, TypeScript | the web app under `/app`, on top of `/api/v1` |

Your Garmin password is never stored: you log in once in the bridge container and only the token is kept.
Fonts, map tiles and libraries are served by Peaka itself, so the browser talks to no third-party server.

## Quick start (Docker, NAS)

Prebuilt images for **amd64** and **arm64** are on GitHub Container Registry:
`ghcr.io/tomaszmek/peaka-core` and `ghcr.io/tomaszmek/peaka-garmin`.

1. Copy [`deploy/docker-compose.yml`](deploy/docker-compose.yml) and [`deploy/.env.example`](deploy/.env.example)
   (as `.env`) to your NAS.
2. In `.env`, set `GARMIN_API_KEY` to a random key of at least 32 characters (`openssl rand -hex 24`).
   Also set the folders for the Garmin token and Peaka data.
3. `docker network create garmin-bridge` (once), then `docker compose up -d`.
4. Log in to Garmin once, in the bridge container, then restart it:
   ```
   docker exec -it garmin-connect /runtime/venv/bin/python /app/login.py
   docker restart garmin-connect
   ```
5. Open `http://<nas>:8080`. Enter the one-time code from the `peaka` container log
   (line `první spuštění … jednorázový kód: …`) and create the admin account.

The first sync starts within a minute. Step-by-step guide (Synology, Dockhand, replacing an existing bridge,
a second athlete): [deploy/README.md](deploy/README.md) (Czech).

> [!IMPORTANT]
> Keep port 8080 on your home network or behind a VPN. Put a reverse proxy with HTTPS in front of it if you
> need remote access. Secrets belong only in `.env`, never in the compose file or in git.

### Main settings

| Variable | Default | Meaning |
|---|---|---|
| `PEAKA_VERSION` | latest release | image version. To update, change it and redeploy |
| `GARMIN_API_KEY` | (required) | shared key of the bridge, at least 32 characters |
| `SYNC_FROM` | a year ago | how far back the first sync goes |
| `GARMIN_PUSH` | `nasucho` | workouts to the watch: `vypnuto` (off), `nasucho` (dry run), `zapisovat` (write) |
| `MAP_PROVIDER` | `osm` | route maps: `osm`, or `seznam` (Mapy.com, needs `MAPY_API_KEY`) |
| `COSTS_CURRENCY` | `CZK` | currency of the Costs module (ISO 4217 code, e.g. `EUR`); the setting on the Modules page takes precedence |
| `TZ` | `Europe/Prague` | time zone |

Most module settings can also be changed in the web app (Settings → Modules). Full list:
[docs/TECHNICAL.md](docs/TECHNICAL.md#konfigurace-proměnné-prostředí).

## Development

```
# fake Garmin bridge with made-up data (MOCK_DEMO=1 for realistic demo data)
pip install fastapi uvicorn
(cd dev && uvicorn mock_garmin:app --port 8000) &

# web app, then the server
(cd web && npm ci && npm run build)
PEAKA_DATA=/tmp/Peaka GARMIN_URL=http://127.0.0.1:8000 GARMIN_API_KEY=$(printf 'k%.0s' {1..40}) \
  BIND=127.0.0.1:8080 cargo run -p peaka-app
```

Use `npm run dev` in `web/` for hot reload against a running Peaka.

Checks run in CI on every push:

```
cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings
cd web && npm run check && npm run build
cd services/garmin-bridge && python -m unittest -v
scripts/check-modules.sh        # the core and modules never depend on another module
```

To refresh the screenshots from demo data, run `dev/screenshots.sh` (English into `docs/screenshots/en`, Czech into
`docs/screenshots/cs`). It needs Playwright for Node.

### Adding a language

Interface texts live in gettext files `web/locale/<lang>.po`; the source language is Czech (the msgid is the Czech text).

1. Add the language to `LANGS` in `web/src/lib/i18n.svelte.ts` and `web/scripts/i18n.mjs` (with its plural rule),
   to `auth::LANGS` and to `CATALOGS` in `crates/peaka-core/src/i18n.rs` (sign-in pages).
2. Run `npm run i18n` in `web/` to create `locale/<lang>.po` with every text, then translate it
   (Poedit, Weblate or by hand). Keep the `{placeholders}` as they are.
3. `npm run check` fails until every text is translated. Mark the language `complete: true` to let browsers pick it
   automatically.

The coach's training plan is parsed from Czech notation; that is content, not interface.

## Documentation

| | |
|---|---|
| [docs/TECHNICAL.md](docs/TECHNICAL.md) | technical reference: bridge endpoints, storage, modules, HTTP API, access, configuration |
| [docs/BLUEPRINT.md](docs/BLUEPRINT.md) | target architecture: core and modules |
| [docs/DESIGN.md](docs/DESIGN.md) | design system: tokens, components, rules (live in Settings → Appearance) |
| [docs/ROADMAP.md](docs/ROADMAP.md) | what is next |
| [docs/sheet-format.md](docs/sheet-format.md) | the coach's Google Sheet format |
| [docs/releases/](docs/releases) | release notes |

Detailed documentation is in Czech. A Czech version of this README is in [docs/README.cs.md](docs/README.cs.md).

## Acknowledgements

- [python-garminconnect](https://github.com/cyberjunky/python-garminconnect) for access to Garmin Connect.
- [Lucide](https://lucide.dev) icons (ISC), [Leaflet](https://leafletjs.com) maps with
  [OpenStreetMap](https://www.openstreetmap.org/copyright) data, the Inter and Space Grotesk fonts.

## License

[MIT](LICENSE). Bundled third-party code keeps its own license (Leaflet: BSD-2-Clause, Lucide icons: ISC,
Inter and Space Grotesk fonts: SIL Open Font License).

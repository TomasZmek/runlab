# runlab

Rychlý osobní web nad daty z Garminu. Garmin Connect slouží jen jako zdroj dat a cesta k hodinkám,
analýza a plánování běží u mě.

## Architektura

```
hodinky ⇄ Garmin Connect ⇄ garmin-connect (Python most) ⇄ core (Rust) ⇄ prohlížeč
                                     ⇅                        │
                                    n8n               Parquet soubory (/data)
```

| Část | Jazyk a knihovny | Úkol |
|---|---|---|
| `services/garmin-bridge/` | Python 3.12, standardní knihovna, `garminconnect` 0.3.22 | jediný přístup ke Garminu pro runlab i n8n: čtení, zápis běžeckých tréninků a kalendáře |
| `crates/runlab-core/` | Rust 2021, axum 0.8, Polars 0.50 | jádro: úložiště, web shell (nezná žádný modul) |
| `crates/runlab-app/` | Rust 2021, tokio | spustitelná aplikace: jádro + moduly, stránky |
| `modules/garmin-bridge/` | Rust, reqwest (rustls) | modul: aktivity a zdraví z Garmin mostu |

Most nemá žádnou logiku ani úložiště, jen hlídá vstupy a nepouští ven chyby Garminu (mohou obsahovat
tokeny nebo URL). Veškerá data a rozhodování jsou v Rustu, integrace (Google, OpenAI, Gmail) v n8n.

## Garmin most (`services/garmin-bridge/server.py`)

Všechno kromě `/health` vyžaduje hlavičku `Authorization: Bearer <GARMIN_API_KEY>`.
Odpověď je `{"data": …}`, chyba `{"error": "KÓD: popis"}` (`GARMIN_LOGIN_REQUIRED`, `GARMIN_RATE_LIMIT`, …).

| Cesta | Kdo | Garmin metoda |
|---|---|---|
| `GET /activities?start&limit`, `GET /workouts?start&limit` | n8n | `get_activities`, `get_workouts` |
| `GET /activities/{id}[/laps\|steps\|details\|hr-zones\|splits]` | n8n, runlab | detail aktivity |
| `GET /workouts/{id}`, `GET /devices` | n8n | |
| `GET /calendar?start&end` (max 90 dní) | n8n | `get_scheduled_workouts_by_period` |
| `POST /workouts`, `PUT /workouts/{id}` (jen běh) | n8n | `upload_workout`, `update_workout` |
| `POST /workouts/{id}/schedule`, `POST /workouts/{id}/push` | n8n | naplánování, odeslání do hodinek |
| `PUT /calendar/{id}`, `DELETE /calendar/{id}` | n8n | přesun, zrušení naplánování |
| `GET /activities/by-date?start&end` (max 366 dní) | runlab | `get_activities_by_date` |
| `GET /wellness/{hrv\|rhr\|sleep\|readiness\|training-status\|max-metrics}?day` | runlab | denní zdraví |
| `GET /wellness/body-battery?start&end` (max 31 dní), `GET /race-predictions` | runlab | |

Mazání tréninků most záměrně nenabízí. Endpointy, které volá n8n, se nesmí měnit (hlídají je testy).

## Úložiště

Žádná SQL databáze. Každá kanonická tabulka je jeden Parquet soubor, zápis je atomický
(zapíše se `.tmp` a přejmenuje se) a sloučení jde podle klíče, novější řádek vyhrává.
Schémata jsou v `crates/runlab-core/src/schema.rs` (popis v docs/BLUEPRINT.md kap. 5):
`activities`, `activity_laps`, `health_daily`, `plan_entries`, `workouts`, `workout_status`, `races`,
`calendar_blocks`, `profile`, `expenses`, `job_runs`.

- Každý záznam má `athlete_id` a `source` (modul nebo `manual`); `id` = `{source}:{external_id}`,
  takže dva zdroje se nepřepisují. Zápis s neznámým sloupcem nebo prázdným klíčem se odmítne.
- Stejný běh z více zdrojů se při zobrazení spáruje (start do 2 min, délka ±10 %) a ukáže se ze zdroje
  s nejvyšší důvěrou; u zdraví se bere jeden zdroj na den.
- Verze schémat jsou v `_meta.json`. Při startu se spustí migrace; data z doby před kanonickým modelem
  (`activities.parquet` s číselným id, `wellness.parquet`) se převedou a původní soubory zůstanou jako
  `*.v0.parquet`. Data z novější verze runlabu starší verze odmítne otevřít.

Analytika (týdenní a měsíční objem) jsou lazy dotazy v Polars (`group_by`, `agg`, `sort`).

## Moduly

Modul implementuje trait `runlab_core::module::Module` (manifest, kontrola konfigurace, routy, widgety,
joby, reakce na události)
a zaregistruje se ve funkci `modules()` v `crates/runlab-app/src/main.rs`. Zapíná a vypíná se za běhu
na stránce `/moduly`; stav a netajná nastavení se ukládají do `data/settings.json`. Tajné hodnoty
(klíče) se čtou jen z env, web u nich ukáže jen „nastaveno / chybí“. Vypnutý modul nemá menu, widgety
ani routy, jeho data zůstanou. Podrobně docs/BLUEPRINT.md kap. 4.

| Modul | Co dělá |
|---|---|
| `garmin-bridge` | joby „aktivity“ a „zdravi“ přes Garmin most; ve výchozím stavu zapnutý |

Moduly se do binárky kompilují jako cargo features aplikace (`mod-garmin-bridge`, výchozí).
`cargo build -p runlab-app --no-default-features` sestaví samotné jádro. Modul závisí jen na
`runlab-core`, nikdy na jiném modulu; hlídá to `scripts/check-modules.sh` v CI.

## Synchronizace (joby)

- Moduly deklarují joby, jádro je spouští v jejich intervalu jen u zapnutého modulu, nikdy dvakrát
  souběžně. Každý běh se zapíše do tabulky `job_runs` (stránka `/joby`).
- Tlačítko Synchronizovat (`POST /sync`) spustí hned všechny joby zapnutých modulů.
- `garmin-bridge`: po startu a pak každých 30 minut. První běh stáhne aktivity od `SYNC_FROM`
  (po 60denních oknech) a 30 dní zdravotních dat, další běhy posledních 14 dní aktivit a 3 dny zdraví.

## HTTP rozhraní

| Cesta | Popis |
|---|---|
| `GET /` | přehled: týdenní objem (SVG sloupce), měsíce, zdraví a regenerace, poslední aktivity |
| `GET /activities` | posledních 300 aktivit |
| `GET /api/volume?period=week\|month` | JSON: období, km, hodiny, počet běhů |
| `POST /sync` | spustí hned všechny joby zapnutých modulů |
| `GET /joby` | joby modulů, ruční spuštění (`POST /joby/<modul>/<job>/spustit`), historie běhů |
| `GET /moduly` | moduly: stav, zapnutí/vypnutí, netajná nastavení, pořadí důvěry zdrojů |
| `/m/<modul>/…` | stránky modulů (u vypnutého modulu 404) |
| `GET /health` | `ok` |

Stránky se renderují na serveru, bez JavaScriptu. Texty z Garminu se escapují.

## Konfigurace (proměnné prostředí)

| Proměnná | Výchozí | Význam |
|---|---|---|
| `RUNLAB_DATA` | `./data` (v kontejneru `/data`) | složka s Parquet soubory |
| `GARMIN_URL` | `http://garmin-connect:8000` | adresa Garmin mostu (lze změnit i na stránce Moduly) |
| `GARMIN_API_KEY` | (povinné) | sdílený klíč mostu, aspoň 32 znaků, v `.env` |
| `BIND` | `0.0.0.0:8080` | kde web poslouchá |
| `SYNC_FROM` | před rokem | odkud stáhnout historii při prvním běhu (lze změnit i na stránce Moduly) |
| `GARMINTOKENS` | `/data/tokens` | složka s Garmin tokenem (most) |

## Přihlášení a bezpečnost

- Heslo ani MFA kód nejsou v kódu, v proměnných ani v obrazech. Jednorázově je zadáváš ručně
  příkazem `login.py`, uloží se jen token do `data/tokens`.
- Most nemá publikovaný port, dosáhne na něj jen `core` a n8n přes síť `garmin-bridge`, a jen s klíčem.
- Web nemá přihlášení. Patří jen do domácí sítě nebo za VPN, nevystavuj ho do internetu.

## Spuštění

```
cp .env.example .env                                     # a nastav GARMIN_API_KEY
mkdir -p data/tokens data/parquet
docker network create garmin-bridge                      # jen pokud ještě neexistuje
docker compose run --rm -it garmin-connect /runtime/venv/bin/python /app/login.py   # jednorázově
docker compose up -d --build
```

Web: `http://nas:8080`. Hotové obrazy z Docker Hubu (amd64 i arm64): `<uživatel>/runlab-core` a
`<uživatel>/runlab-garmin`, v `docker-compose.yml` stačí nahradit `build:` za `image:`.

### Náhrada stávajícího kontejneru garmin-connect

Na NASu dnes běží kontejner `garmin-connect` s ručně vloženým `server.py`. runlab ho nahrazuje
stejnou službou (stejné jméno, port, cesty `/runtime/venv` a `/app`, stejný klíč), n8n se nemění.

1. Do `.env` dej stejný `GARMIN_API_KEY`, jaký má starý kontejner (a credential „Garmin NAS“ v n8n).
2. Do `data/tokens` zkopíruj obsah jeho svazku s tokenem (`garmin_tokens.json`), ať se nemusíš znovu přihlašovat.
3. Starý kontejner zastav a odeber (jméno `garmin-connect` musí být volné), `docker compose up -d`, a v n8n spusť ručně workflow „plan do Garmin hodinek“
   s `dryRun: true` v uzlu Nastaveni jako kontrolu (čte Garmin, nic nezapíše).
4. Nefunguje-li to, nový zastav a starý znovu vytvoř ze stejného nastavení.

## CI

`.github/workflows/test.yml` pouští na každý push testy mostu (`python -m unittest` v `services/garmin-bridge/`)
a `cargo test` + `cargo clippy` celého workspace. `.github/workflows/docker.yml` staví oba obrazy nativně na amd64 i arm64 runneru a spojí je do jednoho
tagu (`latest`, krátký hash, `v*`) při pushi do `main` (vydání) nebo tagu `v*`. Potřebuje tajné hodnoty repozitáře `DOCKERHUB_USERNAME`
a `DOCKERHUB_TOKEN` (přístupový token, ne heslo).

## Stav

Hotovo: Garmin most sdílený s n8n, sync aktivit a zdraví, přehled týdnů a měsíců, seznam aktivit, `/api/volume`.
Převod plánu z tabulky do hodinek dělá zatím n8n. Další kroky jsou v docs/ROADMAP.md.
Parsování zdravotních dat je psané podle dokumentace a neověřené na skutečných odpovědích Garminu.

# runlab

Rychlý osobní web nad daty z Garminu. Garmin Connect slouží jen jako zdroj dat a cesta k hodinkám,
analýza a plánování běží u mě.

## Architektura

```
hodinky ⇄ Garmin Connect ⇄ sidecar (Python, garminconnect) ⇄ core (Rust) ⇄ prohlížeč
                                                               │
                                                     Parquet soubory (/data)
```

| Část | Jazyk a knihovny | Úkol |
|---|---|---|
| `sidecar/` | Python 3.13, FastAPI, `garminconnect` | tenká vrstva, jen předává JSON z Garminu a zapisuje workouty |
| `core/` | Rust 2021, axum 0.8, tokio, reqwest (rustls), Polars 0.50 | sync, úložiště, analytika, web |

Sidecar nemá žádnou logiku ani úložiště. Veškerá data a rozhodování jsou v Rustu.

## Úložiště

Žádná SQL databáze. Každá tabulka je jeden Parquet soubor, zápis je atomický
(zapíše se `.tmp` a přejmenuje se) a sloučení jde podle klíče, novější řádek vyhrává.

- `activities.parquet`: klíč `id`; sloupce `start`, `date`, `week`, `month`, `name`, `type`,
  `distance_m`, `duration_s`, `avg_hr`, `max_hr`, `elevation_m`, `kcal`, `avg_speed`, `aerobic_te`
- `wellness.parquet`: klíč `date`; sloupce `hrv_avg`, `rhr`, `sleep_s`, `sleep_score`, `readiness`, `bb_max`, `bb_min`

Analytika (týdenní a měsíční objem) jsou lazy dotazy v Polars (`group_by`, `agg`, `sort`).
Týden (`2026-W52`) a měsíc se počítají už při načtení, takže agregace jsou jen nad textovými klíči.

## Synchronizace

- při startu a pak každých 30 minut, nebo ručně tlačítkem (`POST /sync`)
- první běh stáhne aktivity od `SYNC_FROM` (po 60denních oknech) a 30 dní zdravotních dat
- další běhy stáhnou posledních 14 dní aktivit a 3 dny zdraví
- souběžné synchronizace brání mutex

## HTTP rozhraní

| Cesta | Popis |
|---|---|
| `GET /` | přehled: týdenní objem (SVG sloupce), měsíce, zdraví a regenerace, poslední aktivity |
| `GET /activities` | posledních 300 aktivit |
| `GET /api/volume?period=week\|month` | JSON: období, km, hodiny, počet běhů |
| `POST /sync` | spustí synchronizaci |
| `GET /health` | `ok` |

Stránky se renderují na serveru, bez JavaScriptu. Texty z Garminu se escapují.

## Konfigurace (proměnné prostředí)

| Proměnná | Výchozí | Význam |
|---|---|---|
| `RUNLAB_DATA` | `./data` (v kontejneru `/data`) | složka s Parquet soubory |
| `SIDECAR_URL` | `http://sidecar:8001` | adresa sidecaru |
| `BIND` | `0.0.0.0:8080` | kde web poslouchá |
| `SYNC_FROM` | před rokem | odkud stáhnout historii při prvním běhu |
| `GARMIN_TOKENSTORE` | `/data/tokens` | složka s Garmin tokeny (sidecar) |

## Přihlášení a bezpečnost

- Heslo ani MFA kód nejsou v kódu, v proměnných ani v obrazech. Jednorázově je zadáváš ručně
  příkazem `python login.py`, uloží se jen token do `data/tokens`.
- Sidecar nemá publikovaný port, dosáhne na něj jen `core` v compose síti.
- Web nemá přihlášení. Patří jen do domácí sítě nebo za VPN, nevystavuj ho do internetu.

## Spuštění

```
mkdir -p data/tokens data/parquet
docker compose run --rm -it sidecar python login.py     # jednorázově, zadáváš sám
docker compose up -d --build
```

Web: `http://nas:8080`. Hotové obrazy z Docker Hubu (amd64 i arm64): `<uživatel>/runlab-core` a
`<uživatel>/runlab-sidecar`, v `docker-compose.yml` stačí nahradit `build:` za `image:`.

## CI

`.github/workflows/docker.yml` staví oba obrazy nativně na amd64 i arm64 runneru a spojí je do jednoho
tagu (`latest`, krátký hash, `v*`). Potřebuje tajné hodnoty repozitáře `DOCKERHUB_USERNAME`
a `DOCKERHUB_TOKEN` (přístupový token, ne heslo).

## Stav

Hotovo: sync aktivit a zdraví, přehled týdnů a měsíců, seznam aktivit, `/api/volume`.
Chybí: detail aktivity (splity, tep, zóny, mapa), převod plánu z tabulky do hodinek, odhad délky volného běhu.
Parsování zdravotních dat je psané podle dokumentace a neověřené na skutečných odpovědích Garminu.

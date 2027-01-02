<div align="center">

<img src="assets/logo.svg" width="72" height="72" alt="logo Peaka">

# Peaka

**Rychlé osobní tréninkové centrum pro běžce nad daty z Garminu, na vlastním serveru.**

Aktivity, plán proti skutečnosti, vývoj výkonnosti a regenerace na jednom místě, na tvém NASu.
Garmin Connect slouží jen jako zdroj dat a cesta k hodinkám.

[![Testy](https://github.com/tomaszmek/peaka/actions/workflows/test.yml/badge.svg?branch=develop)](https://github.com/tomaszmek/peaka/actions/workflows/test.yml)
[![Vydání](https://img.shields.io/github/v/release/tomaszmek/peaka?label=vydání)](https://github.com/tomaszmek/peaka/releases)
![Platformy](https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ED?logo=docker&logoColor=white)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-green)](../LICENSE)

[English](../README.md) · **Česky**

<img src="screenshots/cs/dashboard.png" alt="Přehled Peaky: dnešní plán, km za týden, VO2max, zátěž a plán týdne proti skutečnosti" width="900">

</div>

> [!NOTE]
> Peaka je osobní projekt, rozhraní je česky a anglicky (podle prohlížeče nebo volby v Nastavení → Účet).
> Nijak nesouvisí se společností Garmin.
> Všechny snímky ukazují vymyšlená ukázková data.

## Co umí

**Trénink**
- **Přehled:** dnešní plán, HRV, klidový tep a spánek, km za týden, čas v pohybu, VO2max, poměr zátěže
  a odpočet do nejbližšího závodu.
- **Aktivity:** rychlý seznam s filtry a hledáním. Detail má kola, intervaly podle hodinek, tepové zóny,
  grafy a mapu trasy.
- **Kalendář:** plán od trenérky vedle toho, co jsi opravdu odběhl, s týdenními součty a splněním. Trénink jde přetáhnout na jiný den (na mobilu podržením); přesun jde hned do hodinek a další import tabulky ho nevrátí.
  Upozorní na tréninky, které jsou v plánu, ale ještě nejsou v hodinkách.
- **Závody:** nadcházející a proběhlé závody z Garmin Connect a příprava na ně: cílové tempo, objem po týdnech
  a dlouhé běhy proti délce závodu.

**Analýza**
- **Výkonnost:** predikce časů z Garminu, VO2max, tempo při stejném tepu a objem po měsících.
- **Regenerace:** akutní a chronická zátěž (7/28 dní, TRIMP), HRV, klidový tep a spánek proti vlastnímu základu.
- **Energie:** denní výdej kalorií, vlastní odhad Peaky vedle Garminu (běh podle váhy a vzdálenosti, BMR ze složení
  těla, sražené aktivní kalorie Garminu) a předpověď na 7 dní podle tréninkového plánu.
- **Jídelníček:** zápis na telefonu na pár klepnutí: vlastní databáze potravin s naposledy zapsanými nahoře, porce,
  uložená jídla, „jako včera“; podle zvoleného cíle (udržet, hubnout, nabírat svaly, nebo cílová váha s rozumným tempem, denním deficitem a odhadem data) den ukazuje, kolik
  kcal, bílkovin, sacharidů a tuků zbývá, a doporučení u každého jídla; sacharidy podle tréninku dne (g na kg váhy). Výrobky z
  [Open Food Facts](https://openfoodfacts.org) podle názvu nebo načtením čárového kódu fotoaparátem telefonu; výrobek,
  který tam není, přečte z fotky nutriční tabulky tvůj AI model a hodnoty se navzájem zkontrolují. Základní potraviny
  (vločky, vejce, rýže…) s ověřenými hodnotami jde naimportovat z Databáze složení potravin ČR
  ([NutriDatabáze](https://www.nutridatabaze.cz), export CSV pro registrované uživatele). Hledat jde i suroviny
  a běžná jídla z [USDA FoodData Central](https://fdc.nal.usda.gov) (názvy anglicky, bezplatný klíč z data.gov).
  Katalog typických českých jídel (svíčková, guláš, řízek, pizza…) se sestaví ze surovin ve tvé databázi,
  s variantami (počet knedlíků, příloha, velikost) a odhadem glykemické nálože z tabulek glykemického indexu.
  Jídlo, které v katalogu není, stačí vyfotit nebo popsat: suroviny a gramy navrhne tvůj AI model (zeptá se
  na skryté tuky jako olej nebo omáčku, pozná jídlo z katalogu) i s odhadem hodnot každé suroviny; Peaka vezme
  potravinu ze tvé databáze, když sedí, jinak zkontrolovaný odhad AI (označený), takže nic nedohledáváš ručně.
- **Tepové zóny** z laktátového testu s historií: každá aktivita se počítá podle zón platných v její den.
  Jde nahrát i PDF protokol z laboratoře.
- **Složení těla** a **náklady na trénink**.
- **AI rozbor tréninku** (volitelně): jednou týdně jazykový model přečte souhrn posledních 6 týdnů a napíše,
  jak na tom jsi, jaká jsou rizika a jak upravit další dny vůči plánu od trenérky. S vlastním klíčem k OpenAI, nebo
  s lokálním modelem (Ollama), kdy data neopustí domácí síť. Posílají se jen čísla a jde přesně vidět, jaká.
  V detailu aktivity umí rozebrat i jeden trénink proti podobným z posledních 12 týdnů (tempo, tep, úseky,
  pocit, spánek a HRV): co se povedlo, na co si dát pozor a co příště. Bere v potaz i to, co zapíšeš
  v „Jak to šlo“ (zdravotní potíže, proč jsi trénink zkrátil, poznámka), RPE zadané v hodinkách, tepové zóny,
  profil trati, počasí a zátěž z předchozích dní.

**Plán do hodinek**
- Import Google tabulky od trenérky přímo přes Google Sheets API (servisní účet jen pro čtení), nebo přes n8n:
  plán po dnech, tréninková tempa, závody, cesty a platby.
- Zápisy jako `R2km, ABC 5min, 6x1km (@5:30) s p-2min, V2km` převede bez AI na strukturované tréninky.
  Co nejde převést jednoznačně, může volitelně převést OpenAI, každý uživatel s vlastním klíčem.
- Tréninky na příští dva týdny pošle do hodinek Garmin, s cíli tempa a tepu.
  Ve výchozím stavu jen nanečisto (nasucho).

**Lidé a přístup**
- Víc sportovců, každý s vlastními daty a účtem Garmin.
- **Trenér a sportovec** spolupracují po vzájemném schválení, trenér mezi sportovci přepíná v menu.
- Role (správce, sportovec, trenér, jen čtení), druhý faktor (TOTP), API tokeny s oprávněními a audit.

**Na dlouho**
- Jedna malá binárka v Rustu a obyčejné soubory Parquet. Žádná SQL databáze na údržbu.
- Moduly se zapínají a vypínají za běhu, jádro žádný modul nezná.
- Světlý i tmavý vzhled. Na telefonu se chová jako aplikace: spodní lišta, instalace na plochu (PWA), Přehled a Kalendář i bez signálu a malé API pro widgety na ploše (dnešní trénink, týden, regenerace, nejbližší závod).

## Snímky obrazovky

| | |
|---|---|
| <img src="screenshots/cs/activities.png" alt="Seznam aktivit"> <br> **Aktivity**: seznam s filtry a součty | <img src="screenshots/cs/activity.png" alt="Detail aktivity"> <br> **Detail aktivity**: mapa trasy, grafy, kola a zóny |
| <img src="screenshots/cs/calendar.png" alt="Kalendář"> <br> **Kalendář**: plán od trenérky proti skutečnosti, přesun přetažením, stav hodinek | <img src="screenshots/cs/progress.png" alt="Výkonnost"> <br> **Výkonnost**: predikce, VO2max, tempo při stejném tepu |
| <img src="screenshots/cs/readiness.png" alt="Regenerace"> <br> **Regenerace**: zátěž, HRV, klidový tep | <img src="screenshots/cs/race-prep.png" alt="Příprava na závod"> <br> **Příprava na závod**: cílové tempo a objem |
| <img src="screenshots/cs/race.png" alt="Detail závodu"> <br> **Detail závodu**: předpověď času z více zdrojů, tempo, připravenost | <img src="screenshots/cs/ai-analysis.png" alt="AI rozbor"> <br> **AI rozbor**: týdenní rozbor vlastním jazykovým modelem |
| <img src="screenshots/cs/costs.png" alt="Náklady"> <br> **Náklady**: platby z tabulky i vlastní výdaje, cena za kilometr | <img src="screenshots/cs/body.png" alt="Složení těla"> <br> **Složení těla**: váha z Garminu, ruční zápis, protokoly z vah |
| <img src="screenshots/cs/sheet.png" alt="Tabulka trenérky"> <br> **Tabulka trenérky**: poslední import, přímé čtení z Googlu | <img src="screenshots/cs/dashboard.png" alt="Přehled"> <br> **Přehled**: dnešní plán, km za týden, zátěž |
| <img src="screenshots/cs/dashboard-dark.png" alt="Tmavý vzhled"> <br> **Tmavý vzhled** | <img src="screenshots/cs/modules.png" alt="Moduly"> <br> **Nastavení**: moduly s vlastním nastavením |

<p align="center"><img src="screenshots/cs/mobile.png" alt="Peaka na telefonu" width="280"></p>

## Jak to funguje

```
hodinky ⇄ Garmin Connect ⇄ garmin-connect (Python most) ⇄ jádro Peaky (Rust) ⇄ prohlížeč
                                     ⇅                          │
                                    n8n                Parquet soubory (/data)
```

| Část | Technologie | Úkol |
|---|---|---|
| `services/garmin-bridge/` | Python 3.12, [`garminconnect`](https://github.com/cyberjunky/python-garminconnect) | jediné přihlášení ke Garminu, tenký HTTP most pro Peaku i n8n |
| `crates/peaka-core/` | Rust, axum, Polars | jádro: úložiště, přihlášení, joby, JSON API; žádný modul nezná |
| `crates/peaka-app/` | Rust, tokio | spustitelná aplikace: jádro + moduly |
| `modules/*` | Rust | funkce: synchronizace s Garminem, mapa, import tabulky, výkonnost, regenerace, příprava na závod, převod plánu… |
| `web/` | Svelte 5, Vite, TypeScript | webová aplikace pod `/app` nad `/api/v1` |

Heslo ke Garminu se nikde neukládá: přihlásíš se jednou v kontejneru mostu a zůstane jen token.
Písma, mapové dlaždice i knihovny servíruje sama Peaka, prohlížeč s cizími servery nemluví.

## Rychlé spuštění (Docker, NAS)

Hotové obrazy pro **amd64** i **arm64** jsou na GitHub Container Registry:
`ghcr.io/tomaszmek/peaka-core` a `ghcr.io/tomaszmek/peaka-garmin`.

1. Zkopíruj na NAS [`deploy/docker-compose.yml`](../deploy/docker-compose.yml) a [`deploy/.env.example`](../deploy/.env.example)
   (jako `.env`).
2. V `.env` nastav `GARMIN_API_KEY` na náhodný klíč o délce aspoň 32 znaků (`openssl rand -hex 24`)
   a složky pro token Garminu a data Peaky.
3. Jednou `docker network create garmin-bridge`, pak `docker compose up -d`.
4. Jednou se přihlas ke Garminu v kontejneru mostu a restartuj ho:
   ```
   docker exec -it garmin-connect /runtime/venv/bin/python /app/login.py
   docker restart garmin-connect
   ```
5. Otevři `http://<nas>:8080`, zadej jednorázový kód z logu kontejneru `peaka`
   (řádek `první spuštění … jednorázový kód: …`) a vytvoř správce.

První synchronizace proběhne do minuty. Podrobný návod (Synology, Dockhand, náhrada stávajícího mostu,
další sportovec): [deploy/README.md](../deploy/README.md).

> [!IMPORTANT]
> Port 8080 nech jen v domácí síti nebo za VPN. Pro přístup zvenku dej před Peaku reverzní proxy s HTTPS.
> Tajné hodnoty patří jen do `.env`, nikdy do compose souboru ani do gitu.

### Hlavní nastavení

| Proměnná | Výchozí | Význam |
|---|---|---|
| `PEAKA_VERSION` | poslední vydání | verze obrazů; aktualizace = změnit a znovu nasadit |
| `GARMIN_API_KEY` | (povinné) | sdílený klíč mostu, aspoň 32 znaků |
| `SYNC_FROM` | před rokem | odkud stáhnout historii při první synchronizaci |
| `GARMIN_PUSH` | `nasucho` | tréninky do hodinek: `vypnuto`, `nasucho` (jen ukáže, co by poslal), `zapisovat` |
| `MAP_PROVIDER` | `osm` | mapy trasy: `osm`, nebo `seznam` (Mapy.com, potřebuje `MAPY_API_KEY`) |
| `COSTS_CURRENCY` | `CZK` | měna modulu Náklady (kód ISO 4217, např. `EUR`); nastavení na stránce Moduly má přednost |
| `TZ` | `Europe/Prague` | časové pásmo |

Většinu nastavení modulů jde měnit i ve webu (Nastavení → Moduly). Úplný seznam:
[TECHNICAL.md](TECHNICAL.md#konfigurace-proměnné-prostředí).

## Vývoj

```
# falešný Garmin most s vymyšlenými daty (MOCK_DEMO=1 = realistická ukázková data)
pip install fastapi uvicorn
(cd dev && uvicorn mock_garmin:app --port 8000) &

# webová aplikace, pak server
(cd web && npm ci && npm run build)
PEAKA_DATA=/tmp/Peaka GARMIN_URL=http://127.0.0.1:8000 GARMIN_API_KEY=$(printf 'k%.0s' {1..40}) \
  BIND=127.0.0.1:8080 cargo run -p peaka-app
```

Pro okamžité překreslení při úpravách spusť `npm run dev` ve `web/` proti běžící aplikaci Peaka.

Kontroly, které CI pouští na každý push:

```
cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings
cd web && npm run check && npm run build
cd services/garmin-bridge && python -m unittest -v
scripts/check-modules.sh        # jádro ani modul nezávisí na jiném modulu
```

Snímky obrazovky z ukázkových dat obnoví `dev/screenshots.sh` (anglické do `docs/screenshots/en`, české do
`docs/screenshots/cs`; potřebuje Playwright pro Node).

### Přidání jazyka

Texty rozhraní jsou v souborech gettext `web/locale/<jazyk>.po`, zdrojovým jazykem je čeština (msgid = český text).

1. Přidej jazyk do `LANGS` ve `web/src/lib/i18n.svelte.ts` a `web/scripts/i18n.mjs` (s pravidlem pro množné číslo),
   do `auth::LANGS` a do `CATALOGS` v `crates/peaka-core/src/i18n.rs` (přihlašovací stránky).
2. `npm run i18n` ve `web/` založí `locale/<jazyk>.po` se všemi texty, pak je přelož (Poedit, Weblate nebo ručně).
   Zástupné hodnoty `{…}` nech beze změny.
3. `npm run check` selže, dokud nejsou přeložené všechny texty. `complete: true` dovolí jazyk volit automaticky
   podle prohlížeče.

Tréninkový plán od trenérky se čte z českých zápisů; to je obsah, ne rozhraní.

## Dokumentace

| | |
|---|---|
| [TECHNICAL.md](TECHNICAL.md) | technický popis: endpointy mostu, úložiště, moduly, HTTP API, přístup, konfigurace |
| [BLUEPRINT.md](BLUEPRINT.md) | cílová architektura: jádro a moduly |
| [DESIGN.md](DESIGN.md) | systém vzhledu: tokeny, komponenty, pravidla (živě v Nastavení → Vzhled) |
| [ROADMAP.md](ROADMAP.md) | co je na řadě |
| [sheet-format.md](sheet-format.md) | formát Google tabulky od trenérky |
| [releases/](releases) | poznámky k vydáním |

## Poděkování

- [python-garminconnect](https://github.com/cyberjunky/python-garminconnect) za přístup ke Garmin Connect.
- Ikony [Lucide](https://lucide.dev) (ISC), mapy [Leaflet](https://leafletjs.com) s daty
  [OpenStreetMap](https://www.openstreetmap.org/copyright), písma Inter a Space Grotesk.

## Licence

[MIT](../LICENSE). Přibalený cizí kód má vlastní licenci (Leaflet: BSD-2-Clause, ikony Lucide: ISC,
písma Inter a Space Grotesk: SIL Open Font License).

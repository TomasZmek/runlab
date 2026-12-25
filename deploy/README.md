# Nasazení na NAS

Dva kontejnery z hotových obrazů na ghcr.io (amd64 i arm64):

| Kontejner | Obraz | Co dělá |
|---|---|---|
| `garmin-connect` | `ghcr.io/tomaszmek/runlab-garmin` | Garmin most: jediné přihlášení ke Garminu, používá ho runlab i n8n |
| `runlab` | `ghcr.io/tomaszmek/runlab-core` | web, úložiště a moduly, port 8080 |

Soubory: `docker-compose.yml` (neměnit) a `.env.example` (vzor nastavení).

## Předpoklady

- Docker s Compose v2 (Synology Container Manager, Dockhand, Portainer…).
- Síť `garmin-bridge` sdílená s n8n. Když neexistuje: `docker network create garmin-bridge`
  (v Dockhandu Networks → Create) a připoj do ní i kontejner n8n.
- Složky na NASu pro token Garminu a pro data runlabu.

## Nastavení (.env / proměnné stacku)

| Proměnná | Příklad | Význam |
|---|---|---|
| `RUNLAB_VERSION` | `v0.12.1` | verze obrazů; aktualizace = změnit a znovu nasadit |
| `GARMIN_API_KEY` | (tajné) | klíč mostu, aspoň 32 znaků, **stejný jako v n8n** |
| `GARMIN_TOKENS_DIR` | `/volume1/docker/garmin-connect/tokens` | složka s Garmin tokenem |
| `GARMINTOKENS` | `/data/tokens` | cesta k tokenu v kontejneru, měň jen podle starého kontejneru |
| `RUNLAB_DATA_DIR` | `/volume1/docker/runlab/data` | data runlabu (Parquet, settings.json) |
| `RUNLAB_PORT` | `8080` | port webu |
| `SYNC_FROM` | `2025-01-01` | odkud stáhnout historii při první synchronizaci |
| `TZ` | `Europe/Prague` | časové pásmo |
| `GARMIN_PUSH` | `nasucho` | tréninky z plánu do hodinek: `vypnuto`, `nasucho` (jen ukáže, co by poslal), `zapisovat` |
| `GARMIN_DEVICE_ID` | (prázdné) | hodinky pro odeslání; prázdné = jediné nebo hlavní zařízení v Garminu |
| `SHEET_RACES` | `ne` | `ano` = závody i z listu Poznámky v tabulce; jinak jen z Garmin Connect |

### Přechod z n8n na odesílání z runlabu (#106)
1. Nech `GARMIN_PUSH=nasucho` a v Moduly → joby spusť „Tréninky z plánu do hodinek“. Zpráva jobu i detail
   plánu v Kalendáři ukážou, co by runlab vytvořil nebo přepsal. Tréninky, které tam dřív poslalo n8n
   (stejný den a značka `#r` nebo text plánu), runlab převezme, nové nevytváří.
2. Když to sedí, vypni v n8n workflow „Treninky - plan do Garmin hodinek“ (čtení tabulky zůstává).
3. Nastav `GARMIN_PUSH=zapisovat` (proměnná nebo stránka Moduly) a nasaď znovu.

Klíč nikdy nepiš do `docker-compose.yml` ani do gitu.

## Náhrada stávajícího garmin-connect (#27)

Starý kontejner nemažeme, jen odstavíme, ať jde kdykoli vrátit.

1. **Opiš nastavení starého kontejneru** (Dockhand → garmin-connect → detail):
   - proměnnou `GARMIN_API_KEY` → do `GARMIN_API_KEY`,
   - svazek s tokenem: cestu na NASu → `GARMIN_TOKENS_DIR`;
     má-li proměnnou `GARMINTOKENS`, převezmi ji tak, aby ležela pod `/data/tokens`
     (např. starý svazek `…/tokens:/root/.garminconnect` a `GARMINTOKENS=/root/.garminconnect`
     → `GARMIN_TOKENS_DIR=…/tokens`, `GARMINTOKENS=/data/tokens`),
   - sítě, ve kterých je (musí v nich být i nový; `garmin-bridge` už compose řeší).
2. **Starý kontejner zastav a přejmenuj** na `garmin-connect-old` (jméno `garmin-connect` se uvolní).
3. **Nový stack**: v Dockhandu Stacks → Create, vlož obsah `docker-compose.yml`, proměnné
   z `.env.example` vyplň v nastavení stacku, Deploy. Z příkazové řádky:
   `cp .env.example .env`, upravit, `docker compose up -d`.
4. **Kontrola mostu**: v logu `garmin-connect` je `Garmin bridge pripraven na portu 8000`,
   stav kontejneru `healthy`.
5. **Kontrola n8n**: workflow „plan do Garmin hodinek“ spusť ručně s `dryRun: true`
   v uzlu Nastaveni (čte Garmin, nic nezapíše).
6. **Kontrola runlabu**: `http://<nas>:8080`, stránka Joby: první synchronizace aktivit a zdraví
   proběhne do minuty po startu. Od verze v0.2.0 web nejdřív chce vytvořit správce (viz Přihlášení).

**Návrat zpět**: stack zastav, `garmin-connect-old` přejmenuj zpět na `garmin-connect` a spusť.
Až nový most pár dní běží bez problémů, starý kontejner smaž.

## Úplně nová instalace (bez starého mostu)

Po prvním spuštění se jednorázově přihlas ke Garminu (uloží se jen token, heslo ne):
terminál do kontejneru `garmin-connect` (v Dockhandu Containers → garmin-connect → Terminal) a

```
/runtime/venv/bin/python /app/login.py
```

pak kontejner restartuj.

## Aktualizace

V `.env` (proměnných stacku) změň `RUNLAB_VERSION` na nové vydání a stack znovu nasaď
(`docker compose pull && docker compose up -d`). Data zůstávají ve svazcích, případné migrace
formátu proběhnou při startu a nechají zálohu `*.v0.parquet`.

## Přihlášení (od v0.2.0)

Při prvním startu runlab vypíše do logu kontejneru `runlab` řádek
`první spuštění: … jednorázový kód: XXXXXXXXXXXX`. Otevři `http://<nas>:8080`, zadej kód a vytvoř
správce. Další účty (třeba trenérku jen pro čtení) přidáš na stránce Uživatelé.

Doporučený druhý faktor zapneš na stránce Účet (QR kód pro aplikaci v telefonu, záložní kódy si ulož).

Zapomenuté heslo: terminál do kontejneru `runlab` a `runlab admin reset-password <jméno>`.
Ztracený telefon (a žádný záložní kód): `runlab admin disable-2fa <jméno>`.

## Zabezpečení

- Do v0.2.0 runlab nemá přihlášení. I s ním patří port 8080 jen do domácí sítě nebo VPN; HTTPS dělá
  reverzní proxy na NASu (pak se cookie posílá jen přes HTTPS).
- Most nemá publikovaný port, je dostupný jen v sítích `runlab` a `garmin-bridge`.
- Tajné hodnoty jen v `.env` / proměnných stacku.

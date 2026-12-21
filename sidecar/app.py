"""Tenký sidecar nad garminconnect. Jen předává JSON, o ukládání a analýzu se stará Rust.

Přihlášení: žádná hesla v kódu ani v env. Tokeny se vytvoří jednorázově ručně
(`python login.py`) a leží v GARMIN_TOKENSTORE (volume).
"""
import os
import threading
from datetime import date
from typing import Any

from fastapi import FastAPI, HTTPException
from garminconnect import Garmin

TOKENSTORE = os.environ.get("GARMIN_TOKENSTORE", "/data/tokens")

app = FastAPI(title="runlab-sidecar")
_lock = threading.Lock()
_client: Garmin | None = None


def client() -> Garmin:
    global _client
    with _lock:
        if _client is None:
            g = Garmin()
            try:
                g.login(TOKENSTORE)
            except Exception as e:  # tokeny chybí nebo vypršely
                raise HTTPException(503, f"Garmin login selhal, spusť login.py: {e}")
            _client = g
        return _client


def call(fn, *a, **kw) -> Any:
    try:
        return fn(*a, **kw)
    except HTTPException:
        raise
    except Exception as e:
        raise HTTPException(502, f"{type(e).__name__}: {e}")


def d(v: str | None) -> str:
    return v or date.today().isoformat()


@app.get("/health")
def health():
    return {"ok": True, "tokens": os.path.isdir(TOKENSTORE)}


# --- aktivity ---------------------------------------------------------------
@app.get("/activities")
def activities(start: str, end: str):
    return call(client().get_activities_by_date, start, end)


@app.get("/activities/{aid}/splits")
def splits(aid: str):
    return call(client().get_activity_splits, aid)


@app.get("/activities/{aid}/hr-zones")
def hr_zones(aid: str):
    return call(client().get_activity_hr_in_timezones, aid)


@app.get("/activities/{aid}/details")
def details(aid: str):
    # časová řada (tep, tempo, výška, GPS) pro grafy a mapu
    return call(client().get_activity_details, aid)


# --- zdraví a regenerace ------------------------------------------------------
@app.get("/wellness/hrv")
def hrv(day: str | None = None):
    return call(client().get_hrv_data, d(day))


@app.get("/wellness/rhr")
def rhr(day: str | None = None):
    return call(client().get_rhr_day, d(day))


@app.get("/wellness/body-battery")
def body_battery(start: str, end: str | None = None):
    return call(client().get_body_battery, start, end)


@app.get("/wellness/sleep")
def sleep(day: str | None = None):
    return call(client().get_sleep_data, d(day))


@app.get("/wellness/readiness")
def readiness(day: str | None = None):
    return call(client().get_training_readiness, d(day))


@app.get("/wellness/training-status")
def training_status(day: str | None = None):
    return call(client().get_training_status, d(day))


@app.get("/wellness/max-metrics")
def max_metrics(day: str | None = None):
    return call(client().get_max_metrics, d(day))


@app.get("/wellness/race-predictions")
def race_predictions():
    return call(client().get_race_predictions)


# --- workouty (zápis do hodinek) -------------------------------------------------
@app.get("/workouts")
def workouts(start: int = 0, limit: int = 100):
    return call(client().get_workouts, start, limit)


@app.post("/workouts")
def upload_workout(body: dict):
    # upload_running_workout chce typovaný RunningWorkout, my posíláme hotový Garmin JSON
    return call(client().upload_workout, body)


@app.post("/workouts/{wid}/schedule")
def schedule(wid: str, body: dict):
    return call(client().schedule_workout, wid, body["date"])


@app.post("/workouts/{wid}/push")
def push(wid: str, body: dict | None = None):
    return call(client().push_workout_to_device, wid, (body or {}).get("device_id"))


@app.delete("/workouts/{wid}")
def delete(wid: str):
    return call(client().delete_workout, wid)

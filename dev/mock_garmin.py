"""Falešný Garmin most s vymyšlenými daty, jen pro lokální test Rust jádra.

Napodobuje services/garmin-bridge/server.py: Bearer klíč a odpovědi zabalené do {"data": …}.
"""
import math
import random
from datetime import date, timedelta
from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse

app = FastAPI()
random.seed(1)


@app.middleware("http")
async def wrap(request: Request, call_next):
    if not request.headers.get("authorization", "").startswith("Bearer "):
        return JSONResponse({"error": "UNAUTHORIZED"}, status_code=401)
    resp = await call_next(request)
    if resp.status_code != 200:
        return resp
    body = b"".join([c async for c in resp.body_iterator])
    import json
    return JSONResponse({"data": json.loads(body)})


@app.get("/activities/by-date")
def acts(start: str, end: str):
    s, e = date.fromisoformat(start), date.fromisoformat(end)
    out, d, i = [], s, 0
    while d <= e:
        if d.weekday() in (0, 2, 4, 6):
            km = random.choice([6, 8, 10, 12, 16])
            sp = random.uniform(2.9, 3.4)
            out.append({"activityId": 9000000 + (d - date(2025, 1, 1)).days, "activityName": f"Test běh <{km}> & co",
                "startTimeLocal": f"{d} 07:30:00", "activityType": {"typeKey": "running"},
                "distance": km * 1000.0, "duration": km * 1000 / sp, "averageHR": random.randint(135, 158),
                "maxHR": 175, "elevationGain": random.randint(20, 120), "calories": km * 70,
                "averageSpeed": sp, "aerobicTrainingEffect": 3.1,
                "vO2MaxValue": round(48 + (d - date(2025, 1, 1)).days / 120, 1)})
        d += timedelta(days=1)
    return out

@app.get("/race-predictions")
def race_predictions():
    # vymyšlené predikce, mírně se zlepšují s časem
    k = 1 - (date.today() - date(2025, 1, 1)).days / 20000
    return {"userId": 1, "calendarDate": str(date.today()), "time5K": round(1500 * k),
            "time10K": round(3120 * k), "timeHalfMarathon": round(6900 * k), "timeMarathon": round(14600 * k)}


@app.get("/hr-zones")
def hr_zones():
    # vymyšlené nastavení zón v Garmin Connect (tvar jako biometric-service/heartRateZones)
    base = {"trainingMethod": "LACTATE_THRESHOLD", "maxHeartRateUsed": 185, "restingHeartRateUsed": 50,
            "lactateThresholdHeartRateUsed": 165}
    return [{**base, "sport": "DEFAULT", "zone1Floor": 105, "zone2Floor": 125, "zone3Floor": 140, "zone4Floor": 152, "zone5Floor": 162},
            {**base, "sport": "RUNNING", "zone1Floor": 110, "zone2Floor": 130, "zone3Floor": 145, "zone4Floor": 155, "zone5Floor": 165}]


# tréninky zapsané přes POST /workouts a naplánované přes /schedule (jen v paměti)
WORKOUTS: dict[int, dict] = {}
SCHEDULED: list[dict] = []


@app.get("/calendar")
def calendar(start: str, end: str):
    # vymyšlené tréninky v kalendáři Garminu: každý druhý den od zítřka, týden dopředu
    names = ["Rozklus 8 km", "Intervaly 6×800 m", "Tempo 5 km", "Dlouhý běh 16 km"]
    today = date.today()
    fake = [{"workoutScheduleId": 9000 + i, "workoutId": 800 + i, "date": str(today + timedelta(days=1 + 2 * i)),
             "workoutName": names[i % len(names)], "sportTypeKey": "running"} for i in range(4)]
    own = [{"workoutScheduleId": s["id"], "calendarDate": s["date"], "date": s["date"], "workoutId": s["workoutId"],
            "workoutName": WORKOUTS[s["workoutId"]].get("workoutName"), "sportTypeKey": "running",
            "workout": {"workoutId": s["workoutId"], "workoutName": WORKOUTS[s["workoutId"]].get("workoutName"),
                        "description": WORKOUTS[s["workoutId"]].get("description")}}
           for s in SCHEDULED if start <= s["date"] <= end]
    return fake + own


@app.get("/events")
def events(start: str, end: str):
    # vymyšlené závody v kalendáři Garminu (tvar podle /calendar-service/events)
    today = date.today()
    out = [
        {"id": 31001, "eventName": "Vymyšlený půlmaraton", "date": str(today + timedelta(days=60)), "eventType": "running",
         "race": True, "location": "Praha",
         "completionTarget": {"value": 21.0975, "unit": "kilometer", "unitType": "distance"},
         "eventCustomization": {"customGoal": {"value": 6300.0, "unit": "second", "unitType": "time"}, "isPrimaryEvent": True}},
        {"id": 31002, "eventName": "Vymyšlená desítka", "date": str(today + timedelta(days=20)), "eventType": "running",
         "race": True, "completionTarget": {"value": 10000, "unit": "meter", "unitType": "distance"}},
    ]
    return [e for e in out if start <= e["date"] <= end]


@app.get("/devices")
def devices():
    return [{"deviceId": 4242, "productDisplayName": "Vymyšlené hodinky", "primaryActivityTrackerIndicator": True}]


@app.post("/workouts")
async def create_workout(request: Request):
    body = await request.json()
    wid = 7000 + len(WORKOUTS)
    WORKOUTS[wid] = body
    return {"workoutId": wid, "workoutName": body.get("workoutName")}


@app.put("/workouts/{wid}")
async def update_workout(wid: int, request: Request):
    WORKOUTS[wid] = await request.json()
    return {}


@app.post("/workouts/{wid}/schedule")
async def schedule_workout(wid: int, request: Request):
    body = await request.json()
    sid = 8000 + len(SCHEDULED)
    SCHEDULED.append({"id": sid, "workoutId": wid, "date": body["date"]})
    return {"workoutScheduleId": sid}


@app.put("/calendar/{sid}")
async def reschedule(sid: int, request: Request):
    body = await request.json()
    for s in SCHEDULED:
        if s["id"] == sid:
            s["date"] = body["date"]
    return {}


@app.post("/workouts/{wid}/push")
def push_workout(wid: int):
    return {}
@app.get("/wellness/hrv")
def hrv(day: str): return {"hrvSummary": {"calendarDate": day, "lastNightAvg": random.randint(45, 75), "status": "BALANCED"}}
@app.get("/wellness/rhr")
def rhr(day: str): return {"allMetrics": {"metricsMap": {"WELLNESS_RESTING_HEART_RATE": [{"calendarDate": day, "value": random.randint(46, 54)}]}}}
@app.get("/wellness/sleep")
def sleep(day: str): return {"dailySleepDTO": {"sleepTimeSeconds": random.randint(22000, 30000), "sleepScores": {"overall": {"value": random.randint(60, 90)}}}}
@app.get("/wellness/readiness")
def ready(day: str):
    # Garmin vrací víc záznamů za den; runlab bere ranní (AFTER_WAKEUP_RESET)
    return [{"calendarDate": day, "timestamp": f"{day}T14:00:00.0", "score": random.randint(30, 95),
             "level": "MODERATE", "inputContext": "UPDATE_REALTIME_VARIABLES"},
            {"calendarDate": day, "timestamp": f"{day}T05:45:00.0", "score": random.randint(30, 95),
             "level": "HIGH", "inputContext": "AFTER_WAKEUP_RESET"}]
@app.get("/wellness/body-battery")
def bb(start: str, end: str | None = None):
    return [{"date": start, "bodyBatteryValuesArray": [[1, random.randint(5, 25)], [2, random.randint(70, 100)]],
             "bodyBatteryValueDescriptorDTOList": [
                 {"bodyBatteryValueDescriptorIndex": 0, "bodyBatteryValueDescriptorKey": "timestamp"},
                 {"bodyBatteryValueDescriptorIndex": 1, "bodyBatteryValueDescriptorKey": "bodyBatteryLevel"}]}]


@app.get("/activities/{aid}/splits")
def splits(aid: int):
    rnd = random.Random(aid)
    kind = aid % 3
    if kind == 0:  # volný běh: kola po kilometru bez struktury
        return {"lapDTOs": [lap(rnd, i, 1000.0, rnd.uniform(2.9, 3.5), "ACTIVE") for i in range(rnd.choice([6, 8, 10]))]}
    # intervaly 6x1 km s pauzou, před nimi 2 rovinky; u kind 2 bez typu úseku (starší kola, odhad podle tempa)
    laps = [lap(rnd, 0, 2000.0, rnd.uniform(2.4, 2.6), "WARMUP")]
    for _ in range(2):
        laps += [lap(rnd, len(laps), 100.0, rnd.uniform(4.3, 4.7), "INTERVAL"), lap(rnd, len(laps) + 1, 60.0, 1.3, "RECOVERY")]
    for r in range(6):
        laps.append(lap(rnd, len(laps), 1000.0, rnd.uniform(2.9, 3.05), "INTERVAL"))
        if r < 5:
            laps.append(lap(rnd, len(laps), 200.0, rnd.uniform(1.4, 1.8), "RECOVERY"))
    laps.append(lap(rnd, len(laps), 2000.0, rnd.uniform(2.3, 2.5), "COOLDOWN"))
    if kind == 2:
        for x in laps:
            del x["intensityType"]
    return {"lapDTOs": laps}


def lap(rnd, i, dist, sp, intensity):
    fast = intensity == "INTERVAL"
    return {"lapIndex": i + 1, "distance": dist, "duration": dist / sp, "averageSpeed": sp,
            "averageHR": rnd.randint(145, 158) if fast else rnd.randint(118, 140), "maxHR": rnd.randint(158, 172),
            "averageRunCadence": rnd.uniform(160, 172) if fast else rnd.uniform(148, 156),
            "elevationGain": rnd.randint(0, 15), "intensityType": intensity}


@app.get("/activities/{aid}/details")
def details(aid: int):
    rnd = random.Random(aid)
    rows, dist, ele, hr = [], 0.0, 250.0, 110.0
    lat0, lon0 = 50.08 + rnd.uniform(-0.02, 0.02), 14.42 + rnd.uniform(-0.03, 0.03)  # vymyšlený okruh
    for t in range(0, 3000, 5):
        sp = max(2.0, min(4.2, 3.2 + rnd.uniform(-0.4, 0.4)))
        dist += sp * 5
        ele += rnd.uniform(-1.5, 1.5)
        hr = max(100.0, min(185.0, hr + rnd.uniform(-2, 2.6) if t < 2400 else hr + rnd.uniform(-1, 3)))
        a = t / 3000 * 2 * math.pi
        lat, lon = lat0 + 0.012 * math.sin(a), lon0 + 0.02 * (1 - math.cos(a)) + 0.004 * math.sin(3 * a)
        rows.append({"metrics": [float(t), round(hr), round(sp, 2), round(ele, 1), dist, rnd.randint(165, 180), lat, lon]})
    return {"metricDescriptors": [{"metricsIndex": 0, "key": "sumDuration"}, {"metricsIndex": 1, "key": "directHeartRate"},
                                  {"metricsIndex": 2, "key": "directSpeed"}, {"metricsIndex": 3, "key": "directElevation"},
                                  {"metricsIndex": 4, "key": "sumDistance"}, {"metricsIndex": 5, "key": "directRunCadence"},
                                  {"metricsIndex": 6, "key": "directLatitude"}, {"metricsIndex": 7, "key": "directLongitude"}],
            "activityDetailMetrics": rows}

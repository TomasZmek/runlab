"""Falešný sidecar s vymyšlenými daty, jen pro lokální test Rust jádra."""
import random
from datetime import date, timedelta
from fastapi import FastAPI
app = FastAPI()
random.seed(1)

@app.get("/activities")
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
                "averageSpeed": sp, "aerobicTrainingEffect": 3.1})
        d += timedelta(days=1)
    return out

@app.get("/wellness/hrv")
def hrv(day: str): return {"hrvSummary": {"lastNightAvg": random.randint(45, 75)}}
@app.get("/wellness/rhr")
def rhr(day: str): return {"allMetrics": {"metricsMap": {"WELLNESS_RESTING_HEART_RATE": [{"value": random.randint(46, 54)}]}}}
@app.get("/wellness/sleep")
def sleep(day: str): return {"dailySleepDTO": {"sleepTimeSeconds": random.randint(22000, 30000), "sleepScores": {"overall": {"value": random.randint(60, 90)}}}}
@app.get("/wellness/readiness")
def ready(day: str): return [{"score": random.randint(30, 95)}]
@app.get("/wellness/body-battery")
def bb(start: str, end: str | None = None): return [{"bodyBatteryValuesArray": [[1, random.randint(5, 25)], [2, random.randint(70, 100)]]}]

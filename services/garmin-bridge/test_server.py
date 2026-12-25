"""Testy mostu s falesnym Garmin klientem: python -m unittest -v (ve slozce services/garmin-bridge/)."""
import json
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer

import server

KEY = 'k' * 40


class TooManyRequestsError(Exception):
    pass


class FakeGarmin:
    def __init__(self):
        self.calls = []

    def login(self, tokenstore):
        self.calls.append(('login', tokenstore))

    def __getattr__(self, name):
        if name.startswith('get_') or name in ('upload_workout', 'update_workout', 'schedule_workout',
                                               'push_workout_to_device', 'reschedule_workout',
                                               'unschedule_workout'):
            def method(*args, **kwargs):
                self.calls.append((name, args, kwargs))
                if args and args[0] == 'rate-limit':
                    raise TooManyRequestsError('upstream secret url')
                return {'method': name}
            return method
        raise AttributeError(name)


class BridgeTest(unittest.TestCase):
    def setUp(self):
        self.fake = FakeGarmin()
        bridge = server.Bridge('/tmp/tokens', factory=lambda: self.fake)
        self.httpd = ThreadingHTTPServer(('127.0.0.1', 0), server.handler_for(bridge, KEY))
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.base = 'http://127.0.0.1:%d' % self.httpd.server_address[1]

    def tearDown(self):
        self.httpd.shutdown()
        self.httpd.server_close()

    def req(self, method, path, body=None, auth=True):
        data = json.dumps(body).encode() if body is not None else None
        r = urllib.request.Request(self.base + path, data=data, method=method)
        if auth:
            r.add_header('Authorization', 'Bearer ' + KEY)
        if data is not None:
            r.add_header('Content-Type', 'application/json')
        try:
            with urllib.request.urlopen(r) as resp:
                return resp.status, json.loads(resp.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read())

    def last(self):
        return self.fake.calls[-1]

    # --- endpointy, na kterych zavisi n8n ---------------------------------
    def test_health_without_auth(self):
        status, body = self.req('GET', '/health', auth=False)
        self.assertEqual(status, 200)
        self.assertEqual(body['service'], 'garmin-connect')

    def test_requires_key(self):
        self.assertEqual(self.req('GET', '/activities', auth=False)[0], 401)
        self.assertEqual(self.req('POST', '/workouts', {}, auth=False)[0], 401)

    def test_activities_paged(self):
        status, body = self.req('GET', '/activities?start=0&limit=20')
        self.assertEqual((status, body['data']['method']), (200, 'get_activities'))
        self.assertEqual(self.last()[2], {'start': 0, 'limit': 20})
        self.assertEqual(self.req('GET', '/activities?limit=51')[0], 400)

    def test_hr_zones(self):
        self.req('GET', '/activities/123/hr-zones')
        self.assertEqual(self.last()[:2], ('get_activity_hr_in_timezones', (123,)))

    def test_calendar(self):
        self.req('GET', '/calendar?start=2026-12-21&end=2027-01-17')
        self.assertEqual(self.last()[:2], ('get_scheduled_workouts_by_period', ('2026-12-21', '2027-01-17')))
        self.assertEqual(self.req('GET', '/calendar?start=2026-01-01&end=2026-12-31')[0], 400)

    def test_workout_writes(self):
        w = {'workoutName': 'x', 'sportType': {'sportTypeKey': 'running'}, 'workoutSegments': [{}]}
        self.assertEqual(self.req('POST', '/workouts', w)[0], 200)
        self.assertEqual(self.last()[0], 'upload_workout')
        self.req('PUT', '/workouts/5', w)
        self.assertEqual(self.last()[:2], ('update_workout', (5, w)))
        self.req('POST', '/workouts/5/schedule', {'date': '2026-12-28'})
        self.assertEqual(self.last()[:2], ('schedule_workout', (5, '2026-12-28')))
        self.req('POST', '/workouts/5/push', {'deviceId': 42})
        self.assertEqual(self.last()[:2], ('push_workout_to_device', (5, 42)))
        self.req('PUT', '/calendar/9', {'date': '2026-12-29'})
        self.assertEqual(self.last()[:2], ('reschedule_workout', (9, '2026-12-29')))

    def test_only_running_workouts(self):
        w = {'workoutName': 'x', 'sportType': {'sportTypeKey': 'cycling'}, 'workoutSegments': [{}]}
        self.assertEqual(self.req('POST', '/workouts', w)[0], 400)

    def test_deleting_workouts_not_exposed(self):
        self.assertEqual(self.req('DELETE', '/workouts/5')[0], 405)

    def test_upstream_errors_are_not_leaked(self):
        status, body = self.req('GET', '/wellness/hrv?day=2026-12-21')
        self.assertEqual(status, 200)
        bridge = server.Bridge('/tmp/tokens', factory=lambda: self.fake)
        with self.assertRaises(server.RequestError) as ctx:
            bridge.call('get_hrv_data', 'rate-limit')
        self.assertEqual(ctx.exception.status, 429)
        self.assertNotIn('secret', ctx.exception.message)

    # --- nove endpointy pro runlab -----------------------------------------
    def test_activities_by_date(self):
        self.req('GET', '/activities/by-date?start=2026-01-01&end=2026-02-28')
        self.assertEqual(self.last()[:2], ('get_activities_by_date', ('2026-01-01', '2026-02-28')))
        self.assertEqual(self.req('GET', '/activities/by-date?start=2024-01-01&end=2026-01-01')[0], 400)

    def test_events(self):
        self.req('GET', '/events?start=2026-12-25&end=2027-12-25')
        self.assertEqual(self.last()[:2], ('get_calendar_events', ('2026-12-25', '2027-12-25')))
        self.assertEqual(self.req('GET', '/events?start=2026-01-01&end=2027-06-01')[0], 400)
        self.assertEqual(self.req('GET', '/events')[0], 400)

    def test_splits(self):
        self.req('GET', '/activities/7/splits')
        self.assertEqual(self.last()[:2], ('get_activity_splits', (7,)))

    def test_wellness_day(self):
        for name, method in server.WELLNESS_DAY.items():
            status, _ = self.req('GET', '/wellness/%s?day=2026-12-20' % name)
            self.assertEqual(status, 200)
            self.assertEqual(self.last()[:2], (method, ('2026-12-20',)))
        self.assertEqual(self.req('GET', '/wellness/hrv')[0], 400)
        self.assertEqual(self.req('GET', '/wellness/hrv?day=zitra')[0], 400)
        self.assertEqual(self.req('GET', '/wellness/nic?day=2026-12-20')[0], 404)

    def test_body_battery_and_predictions(self):
        self.req('GET', '/wellness/body-battery?start=2026-12-20&end=2026-12-21')
        self.assertEqual(self.last()[:2], ('get_body_battery', ('2026-12-20', '2026-12-21')))
        self.assertEqual(self.req('GET', '/race-predictions')[1]['data']['method'], 'get_race_predictions')
        self.assertEqual(self.req('GET', '/hr-zones')[1]['data']['method'], 'get_heart_rate_zones')
        self.assertEqual(self.req('GET', '/hr-zones?x=1')[0], 400)


if __name__ == '__main__':
    unittest.main()

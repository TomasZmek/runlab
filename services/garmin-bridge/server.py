"""Small Garmin bridge. Reads, plus writes limited to running workouts and their schedule.

Jediny pristup ke Garminu pro n8n i runlab. Endpointy, ktere pouziva n8n, se nesmi menit.
"""
import hmac
import json
import logging
import os
import re
import threading
from datetime import date
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

logging.disable(logging.CRITICAL)


class RequestError(Exception):
    def __init__(self, status, message):
        self.status, self.message = status, message


class Bridge:
    def __init__(self, tokenstore, factory=None):
        self.tokenstore = tokenstore
        self.factory = factory
        self.client = None
        self.lock = threading.Lock()

    def get_client(self):
        if self.client is None:
            if self.factory is None:
                if not (Path(self.tokenstore) / 'garmin_tokens.json').is_file():
                    raise RequestError(503, 'GARMIN_LOGIN_REQUIRED: Spust login.py v terminalu kontejneru.')
                from garminconnect import Garmin
                client = Garmin()
            else:
                client = self.factory()
            client.login(self.tokenstore)
            self.client = client
        return self.client

    def call(self, method, *args, **kwargs):
        with self.lock:
            try:
                return getattr(self.get_client(), method)(*args, **kwargs)
            except RequestError:
                raise
            except Exception as exc:
                name = type(exc).__name__
                if 'Authentication' in name:
                    self.client = None
                    raise RequestError(503, 'GARMIN_LOGIN_REQUIRED: Obnov prihlaseni v terminalu.') from None
                if 'TooManyRequests' in name:
                    raise RequestError(429, 'GARMIN_RATE_LIMIT: Pockej pred dalsim pozadavkem.') from None
                if 'NotFound' in name:
                    raise RequestError(404, 'GARMIN_NOT_FOUND') from None
                # Do not return upstream errors: they may contain credentials or URLs.
                raise RequestError(502, 'GARMIN_REQUEST_FAILED (' + name + ')') from None


def integer(query, name, default, maximum):
    value = query.get(name, [str(default)])
    if len(value) != 1 or not re.fullmatch(r'\d{1,8}', value[0]):
        raise RequestError(400, 'Neplatny parametr: ' + name)
    result = int(value[0])
    if result < (1 if name == 'limit' else 0) or result > maximum:
        raise RequestError(400, 'Parametr mimo rozsah: ' + name)
    return result


MAX_BODY_BYTES = 256 * 1024
ID = r'[1-9]\d{0,19}'


def date_range(query, max_days, label):
    if set(query) != {'start', 'end'} or any(len(v) != 1 for v in query.values()):
        raise RequestError(400, 'Pouzij start a end ve formatu YYYY-MM-DD.')
    try:
        start, end = date.fromisoformat(query['start'][0]), date.fromisoformat(query['end'][0])
    except ValueError:
        raise RequestError(400, 'Neplatne datum.') from None
    if not 0 <= (end - start).days <= max_days:
        raise RequestError(400, 'Rozsah ' + label + ' musi byt 0 az ' + str(max_days) + ' dni.')
    return start.isoformat(), end.isoformat()


def single_day(query):
    if set(query) != {'day'} or len(query['day']) != 1:
        raise RequestError(400, 'Pouzij day ve formatu YYYY-MM-DD.')
    try:
        return date.fromisoformat(query['day'][0]).isoformat()
    except ValueError:
        raise RequestError(400, 'Neplatne datum.') from None


# Denni zdravotni metriky pro runlab: /wellness/<nazev>?day=YYYY-MM-DD
WELLNESS_DAY = {
    'hrv': 'get_hrv_data',
    'rhr': 'get_rhr_day',
    'sleep': 'get_sleep_data',
    'readiness': 'get_training_readiness',
    'training-status': 'get_training_status',
    'max-metrics': 'get_max_metrics',
}


def checked_workout(body):
    if body.get('sportType', {}).get('sportTypeKey') != 'running':
        raise RequestError(400, 'Povolene jsou jen bezecke treninky.')
    if not body.get('workoutName') or not body.get('workoutSegments'):
        raise RequestError(400, 'Chybi workoutName nebo workoutSegments.')
    return body


def checked_date(body):
    value = body.get('date')
    try:
        if not isinstance(value, str) or date.fromisoformat(value).isoformat() != value:
            raise ValueError
    except ValueError:
        raise RequestError(400, 'Pouzij date ve formatu YYYY-MM-DD.') from None
    return value


def checked_device(body):
    value = body.get('deviceId')
    if not isinstance(value, int) or isinstance(value, bool) or value <= 0:
        raise RequestError(400, 'Chybi platne deviceId.')
    return value


def handler_for(bridge, key):
    class Handler(BaseHTTPRequestHandler):
        server_version = 'GarminBridge/1.0'
        sys_version = ''

        def log_message(self, *args):
            pass  # Never log headers, URLs, activity data or tokens.

        def reply(self, status, payload):
            raw = json.dumps(payload, ensure_ascii=False, allow_nan=False).encode('utf-8')
            self.send_response(status)
            self.send_header('Content-Type', 'application/json; charset=utf-8')
            self.send_header('Content-Length', str(len(raw)))
            self.send_header('Cache-Control', 'no-store')
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self):
            try:
                parsed = urlsplit(self.path)
                path = parsed.path
                if path == '/health':
                    self.reply(200, {'service': 'garmin-connect', 'status': 'running',
                                     'mode': 'workout-write', 'garminLoginVerified': False})
                    return
                self.authorize()
                query = parse_qs(parsed.query, keep_blank_values=True)
                if path == '/devices':
                    result = bridge.call('get_devices')
                elif path in ('/activities', '/workouts'):
                    if set(query) - {'start', 'limit'}:
                        raise RequestError(400, 'Povoleno pouze start a limit.')
                    result = bridge.call('get_activities' if path == '/activities' else 'get_workouts',
                                         start=integer(query, 'start', 0, 100000),
                                         limit=integer(query, 'limit', 20, 50))
                elif path == '/activities/by-date':
                    result = bridge.call('get_activities_by_date', *date_range(query, 366, 'aktivit'))
                elif re.fullmatch(r'/activities/[1-9]\d{0,19}(?:/(?:laps|steps|details|hr-zones|splits))?', path):
                    parts = path.strip('/').split('/')
                    methods = {'laps': 'get_activity_laps', 'steps': 'get_activity_step_details',
                               'details': 'get_activity_details', 'hr-zones': 'get_activity_hr_in_timezones',
                               'splits': 'get_activity_splits'}
                    result = bridge.call(methods[parts[2]] if len(parts) == 3 else 'get_activity', int(parts[1]))
                elif re.fullmatch(r'/workouts/[1-9]\d{0,19}', path):
                    result = bridge.call('get_workout_by_id', int(path.rsplit('/', 1)[1]))
                elif path == '/calendar':
                    result = bridge.call('get_scheduled_workouts_by_period', *date_range(query, 90, 'kalendare'))
                elif path == '/events':
                    # zavody a cile z kalendare Garminu (runlab, #144)
                    result = bridge.call('get_calendar_events', *date_range(query, 366, 'udalosti'))
                elif path.startswith('/wellness/') and path[10:] in WELLNESS_DAY:
                    result = bridge.call(WELLNESS_DAY[path[10:]], single_day(query))
                elif path == '/wellness/body-battery':
                    result = bridge.call('get_body_battery', *date_range(query, 31, 'body battery'))
                elif path == '/race-predictions':
                    if query:
                        raise RequestError(400, 'Bez parametru.')
                    result = bridge.call('get_race_predictions')
                elif path == '/hr-zones':
                    if query:
                        raise RequestError(400, 'Bez parametru.')
                    result = bridge.call('get_heart_rate_zones')
                else:
                    raise RequestError(404, 'NOT_FOUND')
                self.reply(200, {'data': result})
            except RequestError as exc:
                self.reply(exc.status, {'error': exc.message})
            except Exception:
                self.reply(500, {'error': 'BRIDGE_INTERNAL_ERROR'})

        def authorize(self):
            supplied = self.headers.get('Authorization', '')
            if not hmac.compare_digest(supplied.encode(), ('Bearer ' + key).encode()):
                raise RequestError(401, 'UNAUTHORIZED')

        def read_json(self):
            try:
                length = int(self.headers.get('Content-Length', ''))
            except ValueError:
                raise RequestError(400, 'Chybi Content-Length.') from None
            if not 0 < length <= MAX_BODY_BYTES:
                raise RequestError(400, 'Neplatna velikost pozadavku.')
            try:
                body = json.loads(self.rfile.read(length))
            except ValueError:
                raise RequestError(400, 'Telo neni platny JSON.') from None
            if not isinstance(body, dict):
                raise RequestError(400, 'Telo musi byt JSON objekt.')
            return body

        def reject_write(self):
            self.reply(405, {'error': 'READ_ONLY: Tato zapisova operace neni povolena.'})

        def write(self):
            # Only these writes exist. Deleting workouts is deliberately not exposed.
            routes = {
                ('POST', r'/workouts'): lambda b, _: bridge.call('upload_workout', checked_workout(b)),
                ('PUT', rf'/workouts/({ID})'): lambda b, i: bridge.call('update_workout', i, checked_workout(b)),
                ('POST', rf'/workouts/({ID})/schedule'): lambda b, i: bridge.call('schedule_workout', i, checked_date(b)),
                ('POST', rf'/workouts/({ID})/push'): lambda b, i: bridge.call('push_workout_to_device', i, checked_device(b)),
                ('PUT', rf'/calendar/({ID})'): lambda b, i: bridge.call('reschedule_workout', i, checked_date(b)),
                ('DELETE', rf'/calendar/({ID})'): lambda _, i: bridge.call('unschedule_workout', i),
            }
            try:
                path = urlsplit(self.path).path
                for (method, pattern), action in routes.items():
                    match = re.fullmatch(pattern, path)
                    if method == self.command and match:
                        self.authorize()
                        body = None if method == 'DELETE' else self.read_json()
                        item = int(match[1]) if match.groups() else None
                        self.reply(200, {'data': action(body, item)})
                        return
                self.reject_write()
            except RequestError as exc:
                self.reply(exc.status, {'error': exc.message})
            except Exception:
                self.reply(500, {'error': 'BRIDGE_INTERNAL_ERROR'})

        do_POST = write
        do_PUT = write
        do_DELETE = write
        do_PATCH = reject_write

    return Handler


def main():
    os.umask(0o077)
    key = os.environ.get('GARMIN_API_KEY', '')
    if len(key) < 32 or key.startswith('NAHRAD_'):
        raise SystemExit('Nastav vlastni GARMIN_API_KEY o delce alespon 32 znaku.')
    bridge = Bridge(os.environ.get('GARMINTOKENS', '/data/tokens'))
    server = ThreadingHTTPServer(('0.0.0.0', 8000), handler_for(bridge, key))
    server.daemon_threads = True
    print('Garmin bridge pripraven na portu 8000; cteni a zapis treninku.', flush=True)
    server.serve_forever()


if __name__ == '__main__':
    main()

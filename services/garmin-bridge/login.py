"""Jednorazove rucni prihlaseni ke Garminu. Spust v terminalu kontejneru:

    /runtime/venv/bin/python /app/login.py

Email, heslo a MFA kod zadavas interaktivne, nikam se neukladaji.
Ulozi se jen token do GARMINTOKENS (svazek). Pak kontejner restartuj.
"""
import getpass
import os

from garminconnect import Garmin

store = os.environ.get('GARMINTOKENS', '/data/tokens')
os.umask(0o077)
os.makedirs(store, exist_ok=True)

email = input('Garmin email: ').strip()
password = getpass.getpass('Garmin heslo: ')
client = Garmin(email, password, prompt_mfa=lambda: input('MFA kod: ').strip())
client.login(store)
print('Hotovo, token ulozen do', store, '- restartuj kontejner.')

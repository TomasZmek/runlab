"""Jednorázové ruční přihlášení. Spusť si ho sám v terminálu kontejneru:

    docker compose run --rm -it sidecar python login.py

Email, heslo (a MFA kód) zadáváš interaktivně ty, nikam se neukládají.
Uloží se jen token do GARMIN_TOKENSTORE.
"""
import getpass
import os

from garminconnect import Garmin

store = os.environ.get("GARMIN_TOKENSTORE", "/data/tokens")
os.makedirs(store, exist_ok=True)

email = input("Garmin email: ").strip()
password = getpass.getpass("Garmin heslo: ")
g = Garmin(email, password, prompt_mfa=lambda: input("MFA kód: ").strip())
g.login(store)
print("Hotovo, token uložen do", store)

#!/usr/bin/env python3
"""Signs a test Mac in to the development server, as the app would with a
browser, and prints the account the way the app keeps it.

    scripts/sign-in.py "ann berg" [http://localhost:8443]
"""
import base64, hashlib, http.cookiejar, json, secrets, sys, urllib.error, urllib.parse, urllib.request

SERVER = sys.argv[2] if len(sys.argv) > 2 else "http://localhost:8443"


class StayHere(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_):
        return None


def base64url(data):
    return base64.urlsafe_b64encode(data).decode().rstrip("=")


browser = urllib.request.build_opener(StayHere, urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))


def follow(url):
    try:
        return browser.open(url).headers["Location"]
    except urllib.error.HTTPError as answer:
        return answer.headers["Location"]


verifier = secrets.token_urlsafe(32)
question = {"name": "Test Mac", "state": "test", "challenge": base64url(hashlib.sha256(verifier.encode()).digest())}
provider = follow(f"{SERVER}/auth/device?{urllib.parse.urlencode(question)}")
app = follow(follow(f"{provider}&as={urllib.parse.quote(sys.argv[1])}"))
code = urllib.parse.parse_qs(urllib.parse.urlparse(app).query)["code"][0]
body = json.dumps({"code": code, "verifier": verifier}).encode()
request = urllib.request.Request(f"{SERVER}/auth/device/token", body, {"Content-Type": "application/json"})
session = json.load(urllib.request.urlopen(request))
user = {key: session["user"][key] for key in ("id", "name", "email")}
print(json.dumps({"address": SERVER, "token": session["token"], "user": user}))

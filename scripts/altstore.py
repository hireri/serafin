#!/usr/bin/env python3
"""Add one release's ipa to the AltStore Classic source at --out, which is made if missing.

The source lives on the `altstore` branch, so its address never changes:
https://raw.githubusercontent.com/hireri/serafin/altstore/altstore.json
"""
import argparse, datetime, json, os, plistlib, sys, zipfile

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("ipa")
p.add_argument("--tag", required=True)
p.add_argument("--out", required=True)
a = p.parse_args()

with zipfile.ZipFile(a.ipa) as z:
    # only the app's own plist, not those of nested bundles
    found = [n for n in z.namelist()
             if n.startswith("Payload/") and n.endswith(".app/Info.plist") and n.count("/") == 2]
    if not found:
        sys.exit(f"{a.ipa}: no Payload/*.app/Info.plist")
    info = plistlib.loads(z.read(found[0]))

def need(key):
    if key not in info:
        sys.exit(f"{a.ipa}: Info.plist has no {key}")
    return str(info[key])

repo = os.environ.get("GITHUB_REPOSITORY") or "hireri/serafin"
web = f"https://github.com/{repo}"
name = need("CFBundleDisplayName")
about = "A music player for YouTube Music, Spotify, SoundCloud and local files. Alpha software, expect bugs."
icon = f"https://raw.githubusercontent.com/{repo}/{a.tag}/client/egui-app/assets/logo/serafin-app-icon-glass-256.png"
tint = "A24BFF"
app = {
    "name": name,
    "bundleIdentifier": need("CFBundleIdentifier"),
    "developerName": repo.split("/")[0],
    "localizedDescription": about,
    "iconURL": icon,
    "tintColor": tint,
    "category": "entertainment",
    # AltStore refuses to install if these differ from the ipa; it is unsigned, so no entitlements
    "appPermissions": {
        "entitlements": [],
        "privacy": {k: v for k, v in info.items() if k.endswith("UsageDescription")},
    },
    "versions": [{
        "version": need("CFBundleShortVersionString"),
        "buildVersion": need("CFBundleVersion"),
        "date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "downloadURL": f"{web}/releases/download/{a.tag}/{os.path.basename(a.ipa)}",
        "size": os.path.getsize(a.ipa),
        "minOSVersion": need("MinimumOSVersion"),
        "localizedDescription": f"Release notes: {web}/releases/tag/{a.tag}",
    }],
}
# Earlier releases stay listed, newest first; running a release again replaces its own entry.
if os.path.exists(a.out):
    with open(a.out) as f:
        old = json.load(f)["apps"][0]["versions"]
    app["versions"] += [v for v in old if v["downloadURL"] != app["versions"][0]["downloadURL"]]
source = {"name": name, "iconURL": icon, "website": web, "tintColor": tint, "apps": [app]}
with open(a.out, "w") as f:
    json.dump(source, f, indent=2)
    f.write("\n")

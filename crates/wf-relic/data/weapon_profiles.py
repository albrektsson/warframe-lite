"""Regenerate with python3 weapon_profiles.py DIR using local WFCD JSON and DE usage.json."""
import json
import sys
from pathlib import Path

source = Path(sys.argv[1])
usage = json.loads((source / "usage.json").read_text())["ALL"]
profiles = {}
for kind in ["Primary", "Secondary", "Melee", "Arch-Gun", "Arch-Melee"]:
    share = {k.casefold(): v["ALL"] for k, v in usage.get(kind, {}).items()}
    weapons = json.loads((source / f"{kind}.json").read_text())
    names = {w["name"] for w in weapons if w.get("disposition")}
    for w in weapons:
        name = w["name"]
        if name not in names or not w.get("omegaAttenuation"):
            continue
        family = name
        for prefix in ["Mk1-", "Kuva ", "Tenet ", "Prisma ", "Dex ", "Synoid ", "Vaykor ",
                       "Telos ", "Rakta ", "Secura ", "Sancti ", "Coda "]:
            if name.startswith(prefix) and name[len(prefix):] in names:
                family = name[len(prefix):]
        for suffix in [" Prime", " Wraith", " Vandal"]:
            if name.endswith(suffix) and name[:-len(suffix)] in names:
                family = name[:-len(suffix)]
        for i, a in enumerate(w.get("attacks", [])):
            mode = a.get("name", "")
            if i and mode != "Charged Shot" and not mode.startswith("Incarnon Form"):
                continue
            values = [a.get(k) for k in ("crit_chance", "crit_mult", "status_chance")]
            if not all(isinstance(v, (int, float)) for v in values):
                continue
            pct = share.get(name.casefold())
            row = [
                name, mode, *values,
                round(pct * 100, 5) if pct is not None else None,
            ]
            if kind in {"Primary", "Secondary", "Arch-Gun"}:
                trigger = w.get("trigger", "") if not mode.startswith("Incarnon") else ""
                row.append([trigger, a.get("shot_type") == "Projectile",
                            w.get("magazineSize") == 1, (w.get("reloadTime") or 0) >= 2.5])
            variants = profiles.setdefault(family.lower(), [])
            if row not in variants:
                variants.append(row)
            if mode.startswith("Incarnon Form"):
                break
# Component stat offsets from the Warframe Tracker Kitgun and Zaw builders.
for key, attacks in list(profiles.items()):
    name, mode, crit, mult, status, pct = attacks[0][:6]
    if mode == name + " Strike":
        profiles[key] = [
            [name, link, crit + cc, mult, status + sc, pct]
            for link, cc, sc in [
                ("Jai / Ruhang", 0, 0), ("Vargeet Jai", 7, -4),
                ("Vargeet II Jai", 14, -8), ("Ekwana Jai", -4, 7),
                ("Ekwana II Jai", -8, 14),
            ]
        ]

for name, base in {"Catchmoon": 21, "Gaze": 25, "Rattleguts": 19, "Sporelacer": 21,
                   "Tombfinger": 24, "Vermisplicer": 25}.items():
    setups = []
    for slot in ["Primary", "Secondary"]:
        multiplier = 3 if name == "Sporelacer" and slot == "Secondary" else 2
        for loader, cc, cd, sc in [
            ("Neutral", 0, 0, 0), ("Arcroid", 3, 0, 3), ("Bashrack", 7, 0.1, -4),
            ("Splat / Killstream", 14, 0.3, -8), ("Sparkfire", -4, -0.1, 7),
            ("Ramflare / Flutterfire", -8, -0.3, 14),
        ]:
            setups.append([name, f"{slot} · {loader}", base + cc, multiplier + cd, base + sc, None])
    profiles[name.lower()] = setups

output = Path(__file__).with_suffix(".json")
with output.open("w") as out:
    out.write("{\n")
    out.write(",\n".join(json.dumps(k) + ":" + json.dumps(v, separators=(",", ":"))
                          for k, v in sorted(profiles.items())))
    out.write("\n}\n")

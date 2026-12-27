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
            if i and not mode.startswith("Incarnon Form"):
                continue
            values = [a.get(k) for k in ("crit_chance", "crit_mult", "status_chance")]
            if not all(isinstance(v, (int, float)) for v in values):
                continue
            pct = share.get(name.casefold())
            profiles.setdefault(family.lower(), []).append([
                name, mode, *values,
                round(pct * 100, 5) if pct is not None else None,
            ])
            if mode.startswith("Incarnon Form"):
                break
output = Path(__file__).with_suffix(".json")
with output.open("w") as out:
    out.write("{\n")
    out.write(",\n".join(json.dumps(k) + ":" + json.dumps(v, separators=(",", ":"))
                          for k, v in sorted(profiles.items())))
    out.write("\n}\n")

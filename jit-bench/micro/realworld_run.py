import subprocess, statistics, os, collections
from pathlib import Path
_HERE=Path(__file__).resolve().parent
BS=os.environ.get("BS", str(_HERE.parent.parent / "target" / "release" / "bs"))
RW=str(_HERE.parent / "realworld.js")
res=collections.defaultdict(lambda: collections.defaultdict(list))
checks={}
for r in range(3):
  for variant,args in [("interp",[]),("jit",["--jit"])]:
    out=subprocess.run([BS]+args+[RW],capture_output=True,text=True)
    assert out.returncode==0, out.stderr
    for line in out.stdout.strip().splitlines():
      parts=line.split()
      name,ms=parts[0],int(parts[1])
      res[name][variant].append(ms)
      if len(parts)>2:
        checks.setdefault(name,set()).add(parts[2])
for name in res:
  i=statistics.median(res[name]["interp"]); j=statistics.median(res[name]["jit"])
  print(f"{name:22s} interp {i:6.0f} jit {j:6.0f} ratio {i/max(j,1):5.2f}x checksum {checks.get(name)}")

import subprocess, statistics, os, re
from pathlib import Path
_HERE=Path(__file__).resolve().parent
BS=os.environ.get("BS", str(_HERE.parent.parent / "target" / "release" / "bs"))
files=["strkey_get","strkey_get_prekey","strkey_set_exist","closure_handlers"]
res={(f,v):[] for f in files for v in ["interp","jit"]}
for r in range(3):
  for f in files:
    for v,args in [("interp",[]),("jit",["--jit"])]:
      out=subprocess.run([BS]+args+[str(_HERE / f"{f}.js")],capture_output=True,text=True)
      assert out.returncode==0,out.stderr
      nums=out.stdout.split()
      if len(nums)>1: res[(f,v)].append(float(nums[1]))
for f in files:
  if res[(f,"jit")]: print(f,{"interp":round(statistics.median(res[(f,"interp")]),1),"jit":round(statistics.median(res[(f,"jit")]),1)})

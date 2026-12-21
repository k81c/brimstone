import subprocess, time, statistics, os
from pathlib import Path
_HERE=Path(__file__).resolve().parent
BS=os.environ.get("BS", str(_HERE.parent.parent / "target" / "release" / "bs"))
files=["distinctloop","distinctloop2"]
ths=[0,1,4,16,64,100000]
res={(f,t):[] for f in files for t in ths}
for r in range(7):
  for f in files:
    for t in ths:
      env=dict(os.environ,BRIMSTONE_JIT_FUNCTION_THRESHOLD=str(t))
      s=time.perf_counter()
      out=subprocess.run([BS,"--jit",str(_HERE / f"{f}.js")],capture_output=True,text=True,env=env)
      res[(f,t)].append((time.perf_counter()-s)*1000)
      assert out.returncode==0,out.stderr
for f in files:
  print(f, {t:round(statistics.median(res[(f,t)]),1) for t in ths})

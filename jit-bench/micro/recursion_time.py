import subprocess,os,statistics,sys
from pathlib import Path
_HERE=Path(__file__).resolve().parent
BS=os.environ.get("BS", str(_HERE.parent.parent / "target" / "release" / "bs"))
scripts=sys.argv[1:]
variants=[("interp",[],{}),("jit",["--jit"],{}),("link",["--jit"],{"BRIMSTONE_JIT_DIRECT_LINK":"1"}),("wide",["--jit"],{"BRIMSTONE_JIT_DIRECT_LINK":"wide"}),("auto",["--jit"],{"BRIMSTONE_JIT_DIRECT_LINK":"auto"})]
import time
for s in scripts:
  print("==",s)
  data={v[0]:[] for v in variants}; outs={}
  for r in range(5):
    for name,args,env in variants:
      e=dict(os.environ); e.update(env)
      t=time.perf_counter(); p=subprocess.run([BS,*args,s],capture_output=True,text=True,env=e); dt=(time.perf_counter()-t)*1000
      data[name].append(dt); outs[name]=p.stdout.strip()
  for name,_,_ in variants: print(f"{name:7s} {statistics.median(data[name]):8.1f}ms out={outs[name][:40]}")

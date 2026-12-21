import subprocess, statistics, os, re
BS=os.path.expanduser("~/workspace/brimstone-jit/target/release/bs")
RW=os.path.expanduser("~/workspace/jit-bench/realworld.js")
data={}
for r in range(3):
  for variant,args in [("interp",[]),("jit",["--jit"])]:
    out=subprocess.run([BS,*args,RW],capture_output=True,text=True).stdout
    for line in out.splitlines():
      m=re.match(r"(\w+) (\d+)(?: (\S+))?$",line.strip())
      if m: data.setdefault(m.group(1),{}).setdefault(variant,[]).append(int(m.group(2)))
for k,v in data.items():
  i=statistics.median(v["interp"]); j=statistics.median(v["jit"])
  print(f"{k:24s} interp {i:6.0f} jit {j:6.0f} ratio {i/j:.2f}x")

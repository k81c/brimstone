"""Run real JavaScript libraries with and without the JIT.

    python3 jit-bench/apps.py              # wall time, interpreter vs JIT
    python3 jit-bench/apps.py --instr      # instruction counts (needs valgrind)
    python3 jit-bench/apps.py acorn marked # a subset

The libraries are fetched from npm at pinned versions into target/jit-bench-apps
on first use, without running any install script. BS selects the binary.

"first" is a process that does the work once. "later" is the cost of one more
pass in the same process, without startup and initial compilation.
"""
import argparse, concurrent.futures, json, os, re, statistics, subprocess, tarfile, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BS = os.environ.get("BS", str(ROOT / "target/release/bs"))
WORK = ROOT / "target/jit-bench-apps"
PACKAGES = {
    "acorn": "8.19.2", "esprima": "4.0.1", "lodash": "4.18.1", "marked": "15.0.12",
    "prettier": "3.10.3", "source-map-js": "1.3.0", "terser": "5.51.4",
    "typescript": "5.9.3", "uglify-js": "3.19.3",
}


def fetch():
    for name, version in PACKAGES.items():
        target = WORK / "npm" / name
        if (target / "package/package.json").exists():
            continue
        target.mkdir(parents=True, exist_ok=True)
        out = subprocess.run(
            ["npm", "pack", "--silent", "--ignore-scripts", f"{name}@{version}"],
            cwd=target, check=True, capture_output=True, text=True).stdout
        with tarfile.open(target / out.split()[-1]) as tar:
            tar.extractall(target, filter="data")


def read(name, path):
    return (WORK / "npm" / name / "package" / path).read_text(encoding="utf8")


def module(name, source):
    return (f"var {name}=(function(){{var module={{exports:{{}}}},exports=module.exports;"
            "var process={env:{},platform:'linux',argv:[],cwd:function(){return '/'},versions:{}};\n"
            f"{source}\n;return module.exports}})();\n")


def programs():
    """name -> (setup, body of a function that returns a checkable value)."""
    acorn = read("acorn", "dist/acorn.js")
    esprima = read("esprima", "dist/esprima.js")
    lodash = read("lodash", "lodash.js")
    small = read("source-map-js", "lib/source-map-generator.js")
    source = lambda text: f"var src={json.dumps(text)};\n"
    uglify = "\n".join(read("uglify-js", f"lib/{part}.js") for part in (
        "utils ast transform parse scope compress output sourcemap mozilla-ast "
        "propmangle minify").split())
    prettier = "".join(module(name, read("prettier", path)) for name, path in (
        ("P", "standalone.js"), ("PB", "plugins/babel.js"), ("PE", "plugins/estree.js")))
    return {
        "acorn": (module("A", acorn) + source(lodash),
                  "return A.parse(src,{ecmaVersion:2022}).body.length"),
        "esprima": (module("E", esprima) + source(acorn),
                    "return E.parseScript(src).body.length"),
        "typescript": (module("ts", read("typescript", "lib/typescript.js"))
                       + source("\n".join(acorn[:120000].split("\n")[:900]) + "\n"),
                       "return ts.transpileModule(src,{compilerOptions:{target:1}}).outputText.length"),
        "uglify": ("var exports={},process={env:{}},atob=function(){},btoa=atob;\n" + uglify
                   + source(small),
                   "var r=minify(src,{sourceMap:false});if(r.error)throw r.error;return r.code.length"),
        "prettier": (prettier + source(small),
                     "return P.format(src,{parser:'babel',plugins:[PB,PE]}).then(r=>r.length)"),
        "marked": (module("M", read("marked", "lib/marked.umd.js"))
                   + source(read("terser", "README.md")), "return (M.marked||M).parse(src).length"),
    }


def write_scripts(names, passes):
    scripts = {}
    for name, (setup, body) in programs().items():
        if names and name not in names:
            continue
        for count in passes:
            path = WORK / f"{name}.{count}.js"
            path.write_text(
                f"{setup}(async function(){{var out;for(var pass=0;pass<{count};pass++)"
                f"out=await (function(){{{body}}})();console.log('result',out)}})()"
                ".catch(e=>console.log('error',e&&e.stack||e));\n", encoding="utf8")
            scripts[name, count] = path
    return scripts


def checked(command):
    start = time.perf_counter()
    done = subprocess.run(command, capture_output=True, text=True)
    elapsed = (time.perf_counter() - start) * 1000
    result = re.search(r"^result (.*)$", done.stdout, re.M)
    if done.returncode or not result:
        raise SystemExit(f"{command} failed:\n{done.stdout[-500:]}{done.stderr[-500:]}")
    return elapsed, result[1], done.stderr


def instructions(command):
    _, result, err = checked(["valgrind", "--smc-check=all", "--tool=callgrind",
                              "--callgrind-out-file=/dev/null", *command])
    return int(re.search(r"Collected : (\d+)", err)[1]) / 1e6, result


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("names", nargs="*")
    parser.add_argument("--instr", action="store_true")
    parser.add_argument("--rounds", type=int, default=5)
    args = parser.parse_args()
    fetch()
    # Wall time needs more passes to rise above the noise of a process.
    last = 3 if args.instr else 6
    scripts = write_scripts(args.names, (1, last))
    modes = {"interp": [], "jit": ["--jit"]}
    jobs = {(n, c, m): [BS, *flag, str(p)]
            for (n, c), p in scripts.items() for m, flag in modes.items()}
    values = {}
    if args.instr:
        with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
            for key, value in zip(jobs, pool.map(instructions, jobs.values())):
                values[key] = value
    else:
        samples = {key: [] for key in jobs}
        for _ in range(args.rounds):
            for key, command in jobs.items():
                elapsed, result, _ = checked(command)
                samples[key].append(elapsed)
                values[key] = (0, result)
        values = {k: (statistics.median(v), values[k][1]) for k, v in samples.items()}
    unit = "M instructions" if args.instr else "ms"
    print(f"{unit:15}{'first interp':>13}{'jit':>8}{'':8}{'later interp':>13}{'jit':>8}")
    for name in dict.fromkeys(name for name, _ in scripts):
        if len({values[name, c, m][1] for c in (1, last) for m in modes}) != 1:
            raise SystemExit(f"{name}: the interpreter and the JIT disagree")
        first = {m: values[name, 1, m][0] for m in modes}
        later = {m: (values[name, last, m][0] - first[m]) / (last - 1) for m in modes}
        change = lambda v: f"{100 * (v['jit'] / v['interp'] - 1):+7.0f}%"
        print(f"{name:15}{first['interp']:13.0f}{first['jit']:8.0f}{change(first)}"
              f"{later['interp']:13.0f}{later['jit']:8.0f}{change(later)}")


if __name__ == "__main__":
    main()
